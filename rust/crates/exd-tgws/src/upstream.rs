//! TLS-verified direct and Cloudflare WebSocket transports.
use super::{
    invalid, tune_tcp,
    wire::{Client, MAX_FRAME, Route},
};
use aes::cipher::StreamCipher;
use exd_core::ProxyConfig;
use futures_util::{SinkExt, StreamExt};
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName},
    },
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

pub(crate) type Socket = WebSocketStream<TlsStream<TcpStream>>;
const CONNECT: Duration = Duration::from_secs(8);
const IDLE: Duration = Duration::from_secs(300);

/// Transports take ownership of the authenticated local stream. An HTTP/2
/// transport can consume plaintext packets here instead of the WS nonce.
pub(crate) trait UpstreamTransport: Send + Sync {
    fn forward(&self, client: Client) -> impl Future<Output = io::Result<()>> + Send;
}

#[derive(Debug)]
struct Endpoint {
    host: String,
    path: String,
    address: Option<IpAddr>,
}

fn destination(r: Route) -> Option<&'static str> {
    match (r.test, r.dc) {
        (true, 1) => Some("149.154.175.10"),
        (true, 2) => Some("149.154.167.40"),
        (true, 3) => Some("149.154.175.117"),
        (false, 1) => Some("149.154.175.50"),
        (false, 2) => Some("149.154.167.51"),
        (false, 3) => Some("149.154.175.100"),
        (false, 4) => Some("149.154.167.91"),
        (false, 5) => Some("149.154.171.5"),
        (false, 203) => Some("91.105.192.100"),
        _ => None,
    }
}
fn hosts(input: &Option<String>) -> impl Iterator<Item = &str> {
    input
        .iter()
        .flat_map(|s| s.split([',', ';', ' ', '\n', '\t']))
        .filter(|s| !s.is_empty())
        .take(16)
}
fn endpoints(config: &ProxyConfig, r: Route) -> Vec<Endpoint> {
    let mut list = Vec::new();
    let dc = if r.dc == 203 { 2 } else { r.dc };
    if config.pool_size > 0 {
        let address = config.dc_ip.get(&r.dc).copied().or_else(|| {
            (config.dc_ip.is_empty() && matches!(r.dc, 2 | 4))
                .then_some(IpAddr::V4(Ipv4Addr::new(149, 154, 167, 220)))
        });
        for suffix in if r.media { ["-1", ""] } else { ["", "-1"] } {
            list.push(Endpoint {
                host: format!("kws{dc}{suffix}.web.telegram.org"),
                path: if r.test { "/apiws_test" } else { "/apiws" }.into(),
                address,
            });
        }
    }
    if let Some(ip) = destination(r) {
        for host in hosts(&config.cfproxy_worker_domain) {
            list.push(Endpoint {
                host: host.into(),
                path: format!("/apiws?dst={ip}&dc={}", r.dc),
                address: None,
            });
        }
    }
    if config.cf && !r.test {
        for base in hosts(&config.cfproxy_domain) {
            list.push(Endpoint {
                host: format!("kws{}.{base}", r.dc),
                path: "/apiws".into(),
                address: None,
            });
        }
    }
    list
}
pub(crate) struct Dialer {
    pub config: ProxyConfig,
    connector: TlsConnector,
    port: u16,
    // Explicit private endpoint for a local TLS gateway. Never disables verification.
    local: Option<IpAddr>,
}
impl Dialer {
    pub fn new(
        config: ProxyConfig,
        port: u16,
        cert: Option<Vec<u8>>,
        local: Option<IpAddr>,
    ) -> io::Result<Self> {
        let mut roots = RootCertStore::empty();
        if let Some(cert) = cert {
            roots
                .add(CertificateDer::from(cert))
                .map_err(io::Error::other)?;
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let tls = ClientConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            config,
            port,
            connector: TlsConnector::from(Arc::new(tls)),
            local,
        })
    }
    pub async fn connect(&self, r: Route) -> io::Result<Socket> {
        let mut error = io::Error::new(io::ErrorKind::NotConnected, "no WS endpoint");
        for endpoint in endpoints(&self.config, r) {
            match timeout(CONNECT, self.open(endpoint)).await {
                Ok(Ok(ws)) => return Ok(ws),
                Ok(Err(e)) => error = e,
                Err(e) => error = e.into(),
            }
        }
        Err(error)
    }
    async fn open(&self, e: Endpoint) -> io::Result<Socket> {
        let name = ServerName::try_from(e.host.clone()).map_err(|_| invalid())?;
        let tcp = match e.address.or(self.local) {
            Some(ip) => TcpStream::connect((ip, self.port)).await?,
            None => TcpStream::connect((e.host.as_str(), self.port)).await?,
        };
        tune_tcp(&tcp, self.config.buffer_kib);
        let tls = self.connector.connect(name, tcp).await?;
        let mut request = format!("wss://{}{}", e.host, e.path)
            .into_client_request()
            .map_err(io::Error::other)?;
        request.headers_mut().insert(
            "sec-websocket-protocol",
            "binary".parse().map_err(io::Error::other)?,
        );
        let options = WebSocketConfig::default()
            .read_buffer_size(8192)
            .write_buffer_size(0)
            .max_frame_size(Some(MAX_FRAME))
            .max_message_size(Some(MAX_FRAME))
            .max_write_buffer_size(MAX_FRAME + 1024);
        let (ws, _) = client_async_with_config(request, tls, Some(options))
            .await
            .map_err(io::Error::other)?;
        Ok(ws)
    }
}

pub(crate) async fn bridge(mut client: Client, mut ws: Socket) -> io::Result<()> {
    let (init, mut enc, mut dec) = client.relay()?;
    timeout(CONNECT, ws.send(Message::binary(init.to_vec())))
        .await?
        .map_err(io::Error::other)?;
    let (mut sink, mut stream) = ws.split();
    let upload = async {
        loop {
            let mut packet = timeout(IDLE, client.reader.packet()).await??;
            enc.apply_keystream(&mut packet);
            timeout(CONNECT, sink.send(Message::binary(packet)))
                .await?
                .map_err(io::Error::other)?;
        }
    };
    let download = async {
        while let Some(message) = timeout(IDLE, stream.next()).await? {
            match message.map_err(io::Error::other)? {
                Message::Binary(data) => {
                    let mut bytes = Vec::from(data);
                    dec.apply_keystream(&mut bytes);
                    timeout(CONNECT, client.writer.send(&mut bytes)).await??;
                }
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => continue,
                _ => return Err(invalid()),
            }
        }
        Ok(())
    };
    let result = tokio::select! {v=upload=>v,v=download=>v};
    let _ = timeout(Duration::from_secs(2), sink.close()).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordering_and_worker_query() {
        let config = ProxyConfig {
            cfproxy_domain: Some("relay.test".into()),
            cfproxy_worker_domain: Some("worker.test".into()),
            ..Default::default()
        };
        let route = Route {
            dc: 2,
            media: true,
            test: false,
        };
        let list = endpoints(&config, route);
        assert_eq!(list[0].host, "kws2-1.web.telegram.org");
        assert_eq!(list[1].host, "kws2.web.telegram.org");
        assert_eq!(list[2].path, "/apiws?dst=149.154.167.51&dc=2");
        assert_eq!(list[3].host, "kws2.relay.test");
        let test = endpoints(
            &config,
            Route {
                test: true,
                ..route
            },
        );
        assert_eq!(test[0].path, "/apiws_test");
        assert_eq!(test.len(), 3);
    }
}
