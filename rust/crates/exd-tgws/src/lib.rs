//! Loopback-only Telegram obfuscated2 to TLS WebSocket relay.
mod fake_tls;
mod pool;
mod upstream;
mod wire;

use exd_core::ProxyConfig;
use pool::Pool;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
    time::timeout,
};
use upstream::{Dialer, UpstreamTransport};

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Telegram transport")
}
fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("OS entropy unavailable"))?;
    Ok(bytes)
}

fn tune_tcp(socket: &TcpStream, buffer_kib: u32) {
    let _ = socket.set_nodelay(true);
    let socket = socket2::SockRef::from(socket);
    // The OS can clamp or reject the buffer hint.
    let bytes = buffer_kib.clamp(4, 4096) as usize * 1024;
    let _ = socket.set_recv_buffer_size(bytes);
    let _ = socket.set_send_buffer_size(bytes);
}

/// Local authentication key. Debug output never contains its bytes.
#[derive(Clone)]
pub struct Secret([u8; 16]);
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([redacted])")
    }
}
impl Secret {
    /// Generate a key using the OS entropy source.
    pub fn generate() -> io::Result<Self> {
        Ok(Self(random()?))
    }
    /// Decode exactly 16 bytes from the private configuration.
    pub fn parse(value: &str) -> io::Result<Self> {
        let mut key = [0; 16];
        hex::decode_to_slice(value, &mut key).map_err(|_| invalid())?;
        Ok(Self(key))
    }
    /// Local configuration representation. Do not log this value.
    pub fn expose_hex(&self) -> String {
        hex::encode(self.0)
    }
    /// Telegram client password for the configured listener mode.
    pub fn password(&self, domain: Option<&str>) -> String {
        let key = self.expose_hex();
        match domain {
            Some(host) => format!("ee{key}{}", hex::encode(host)),
            None => format!("dd{key}"),
        }
    }
}

/// Optional private gateway. Its certificate is verified against the supplied
/// trust anchor and the original endpoint name.
#[derive(Default, Debug)]
pub struct Gateway {
    /// Override the default upstream port.
    pub port: Option<u16>,
    /// Private root certificate in DER format.
    pub root: Option<Vec<u8>>,
    /// Resolve hosts without a DC override to this address.
    pub address: Option<IpAddr>,
}

/// A bound listener. Use the actual address after port probing.
pub struct Proxy {
    listener: TcpListener,
    key: Secret,
    domain: Option<String>,
    buffer_kib: u32,
    pool: Arc<Pool>,
}
/// Counters returned after draining connection tasks.
#[derive(Default, Debug)]
pub struct Summary {
    /// Local sockets accepted.
    pub accepted: usize,
    /// Failed client handshakes.
    pub rejected: usize,
    /// Authenticated clients whose relay failed.
    pub failed: usize,
    /// Handshakes served by a preconnected upstream.
    pub pool_hits: usize,
    /// Finished tasks, including cancellations during shutdown.
    pub finished: usize,
}

enum Outcome {
    Rejected,
    Failed,
    Closed,
}
impl Summary {
    fn record(&mut self, outcome: Outcome) {
        self.finished += 1;
        match outcome {
            Outcome::Rejected => self.rejected += 1,
            Outcome::Failed => self.failed += 1,
            Outcome::Closed => {}
        }
    }
}

async fn session(
    socket: TcpStream,
    secret: Secret,
    domain: Option<String>,
    pool: Arc<Pool>,
) -> Outcome {
    let init = wire::Client::accept(socket, &secret.0, domain.as_deref());
    let Ok(Ok(client)) = timeout(Duration::from_secs(10), init).await else {
        return Outcome::Rejected;
    };
    match pool.forward(client).await {
        Ok(()) => Outcome::Closed,
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Outcome::Closed,
        Err(_) => Outcome::Failed,
    }
}

impl Proxy {
    /// Bind the first available loopback port among 20 candidates.
    pub async fn bind(config: ProxyConfig, key: Secret, gateway: Gateway) -> io::Result<Self> {
        if config.pool_size > 64
            || config.dc_ip.keys().any(|dc| !matches!(dc, 1..=5 | 203))
            || !config.enabled
            || config
                .fake_tls_domain
                .as_ref()
                .is_some_and(|s| s.is_empty() || !s.is_ascii() || s.len() > 253)
        {
            return Err(invalid());
        }
        let start = config.port;
        let domain = config.fake_tls_domain.clone();
        let buffer_kib = config.buffer_kib;
        let pool = Arc::new(Pool::new(Dialer::new(
            config,
            gateway.port.unwrap_or(443),
            gateway.root,
            gateway.address,
        )?));
        for port in start..=start.saturating_add(19) {
            match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                Ok(listener) => {
                    return Ok(Self {
                        listener,
                        key,
                        domain,
                        buffer_kib,
                        pool,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AddrInUse.into())
    }
    /// Actual loopback endpoint.
    pub fn address(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    /// Serve until shutdown. No client task outlives a completed shutdown.
    pub async fn run(self, shutdown: impl Future<Output = ()> + Send) -> io::Result<Summary> {
        self.serve(shutdown, None).await
    }
    /// Serve one completed client and drain the pool. Useful for diagnostics.
    pub async fn run_once(self) -> io::Result<Summary> {
        self.serve(std::future::pending(), Some(1)).await
    }
    async fn serve(
        self,
        shutdown: impl Future<Output = ()> + Send,
        limit: Option<usize>,
    ) -> io::Result<Summary> {
        let mut tasks = JoinSet::new();
        let (stop, _) = watch::channel(());
        let mut stats = Summary::default();
        self.pool.warm().await;
        tokio::pin!(shutdown);
        let outcome = loop {
            if limit == Some(stats.finished) {
                break Ok(());
            }
            tokio::select! {
                _ = &mut shutdown => break Ok(()),
                Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                    match result {
                        Ok(outcome) => stats.record(outcome),
                        Err(error) => break Err(io::Error::other(error)),
                    }
                }
                incoming = self.listener.accept(), if tasks.len() < 64 && limit != Some(stats.accepted) => {
                    let (socket, _) = match incoming {
                        Ok(pair) => pair,
                        Err(error) => break Err(error),
                    };
                    stats.accepted += 1;
                    tune_tcp(&socket, self.buffer_kib);
                    let serve = session(socket, self.key.clone(), self.domain.clone(), self.pool.clone());
                    let mut done = stop.subscribe();
                    tasks.spawn(async move {
                        tokio::select! {
                            result = serve => result,
                            _ = done.changed() => Outcome::Closed,
                        }
                    });
                }
            }
        };
        drop(self.listener);
        let _ = stop.send(());
        let mut outcome = outcome;
        while let Some(result) = tasks.join_next().await {
            match result {
                Ok(result) => stats.record(result),
                Err(error) => outcome = Err(io::Error::other(error)),
            }
        }
        self.pool.close().await;
        stats.pool_hits = self.pool.hits.load(Ordering::Relaxed);
        outcome.map(|()| stats)
    }
}
