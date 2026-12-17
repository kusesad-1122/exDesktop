//! Independent MTProto client and TLS WebSocket endpoint for local protocol and RSS gates.
use aes::cipher::{KeyIvInit, StreamCipher};
use exd_core::ProxyConfig;
use exd_tgws::{Gateway, Proxy, Secret};
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{self, ClientConfig, ServerConfig, pki_types::PrivatePkcs8KeyDer},
};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{Request, Response},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Ctr = ctr::Ctr128BE<aes::Aes256>;
const DOMAIN: &str = "example.test";
const FRAMES: usize = 32;
const SIZE: usize = 65536;
const WAIT: Duration = Duration::from_secs(15);

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}
fn sign(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut h =
        <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC supports variable length keys");
    h.update(data);
    h.finalize().into_bytes().into()
}
fn hello(key: &[u8], age: u32) -> Result<Vec<u8>> {
    let cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    let mut connection = rustls::ClientConnection::new(Arc::new(cfg), DOMAIN.try_into()?)?;
    let mut data = Vec::new();
    connection.write_tls(&mut data)?;
    assert_eq!(data[43], 32);
    data[11..43].fill(0);
    let mut mac = sign(key, &data);
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as u32 - age;
    for (b, t) in mac[28..].iter_mut().zip(timestamp.to_le_bytes()) {
        *b ^= t;
    }
    data[11..43].copy_from_slice(&mac);
    Ok(data)
}
async fn record(s: &mut TcpStream, kind: u8) -> Result<Vec<u8>> {
    let mut header = [0; 5];
    s.read_exact(&mut header).await?;
    assert_eq!(&header[..3], &[kind, 3, 3]);
    let len = usize::from(u16::from_be_bytes([header[3], header[4]]));
    assert!(len <= 16384);
    let mut data = vec![0; len + 5];
    data[..5].copy_from_slice(&header);
    s.read_exact(&mut data[5..]).await?;
    Ok(data)
}
async fn authenticate(s: &mut TcpStream, key: &[u8], hello: &[u8]) -> Result {
    s.write_all(hello).await?;
    let mut response = record(s, 22).await?;
    assert_eq!(response[5], 2);
    assert_eq!(response[43..76], hello[43..76]);
    let ccs = record(s, 20).await?;
    assert_eq!(ccs, [20, 3, 3, 0, 1, 1]);
    response.extend(ccs);
    response.extend(record(s, 23).await?);
    let mac = response[11..43].to_vec();
    response[11..43].fill(0);
    assert_eq!(mac, sign(key, &[&hello[11..43], &response].concat()));
    s.write_all(&[20, 3, 3, 0, 1, 1]).await?;
    Ok(())
}
fn stream(seed: &[u8], secret: &[u8]) -> Ctr {
    let k = if secret.is_empty() {
        seed[..32].to_vec()
    } else {
        Sha256::digest([&seed[..32], secret].concat()).to_vec()
    };
    Ctr::new_from_slices(&k, &seed[32..]).expect("fixed AES nonce size")
}
fn streams(init: &[u8], key: &[u8]) -> (Ctr, Ctr) {
    let seed = &init[8..56];
    (
        stream(seed, key),
        stream(&seed.iter().rev().copied().collect::<Vec<_>>(), key),
    )
}
fn client_init(key: &[u8], tag: u8, dc: i16) -> ([u8; 64], Ctr, Ctr) {
    let mut data = [0; 64];
    getrandom::fill(&mut data).expect("OS entropy");
    data[..4].copy_from_slice(&[33, 22, 44, 55]);
    data[56..60].fill(tag);
    data[60..62].copy_from_slice(&dc.to_le_bytes());
    let (mut up, down) = streams(&data, key);
    let original = data;
    up.apply_keystream(&mut data);
    data[..56].copy_from_slice(&original[..56]);
    (data, up, down)
}
fn packet(tag: u8, index: usize, reply: bool) -> Vec<u8> {
    let n = if index == 0 { 64 } else { SIZE };
    let mut data = if tag == 0xef {
        if n < 127 * 4 {
            vec![(n / 4) as u8]
        } else {
            (((n as u32 / 4) << 8) | 0x7f).to_le_bytes().to_vec()
        }
    } else {
        (n as u32).to_le_bytes().to_vec()
    };
    data.extend((0..n).map(|i| ((i * 13 + index * 29 + usize::from(reply) * 47) % 251) as u8));
    data
}
async fn send(s: &mut TcpStream, tls: bool, data: &[u8]) -> Result {
    if tls {
        for chunk in data.chunks(8191) {
            let [a, b] = (chunk.len() as u16).to_be_bytes();
            s.write_all(&[23, 3, 3, a, b]).await?;
            s.write_all(chunk).await?;
        }
    } else {
        s.write_all(data).await?;
    }
    Ok(())
}

async fn client(addr: SocketAddr, key: &[u8], tag: u8, dc: i16, tls: Option<&[u8]>) -> Result {
    let mut socket = TcpStream::connect(addr).await?;
    socket.set_nodelay(true)?;
    if let Some(input) = tls {
        authenticate(&mut socket, key, input).await?;
    }
    let (init, mut up, mut down) = client_init(key, tag, dc);
    send(&mut socket, tls.is_some(), &init[..19]).await?;
    send(&mut socket, tls.is_some(), &init[19..]).await?;
    let mut count = 0;
    for index in 0..FRAMES {
        let mut data = packet(tag, index, false);
        count += data.len();
        up.apply_keystream(&mut data);
        send(&mut socket, tls.is_some(), &data).await?;
        let mut got = Vec::new();
        if tls.is_some() {
            while got.len() < data.len() {
                got.extend(&record(&mut socket, 23).await?[5..]);
            }
        } else {
            got.resize(data.len(), 0);
            socket.read_exact(&mut got).await?;
        }
        down.apply_keystream(&mut got);
        assert!(
            got == packet(tag, index, true),
            "bad download frame {index}"
        );
    }
    println!(
        "mode={} tag={tag:02x} dc={dc} frames={FRAMES} upload={count} download={count} byte_equal=true",
        if tls.is_some() { "ee" } else { "dd" }
    );
    socket.shutdown().await?;
    Ok(())
}

#[derive(Clone, Debug)]
struct Target {
    host: String,
    path: String,
    tag: u8,
    dc: i16,
}
impl Target {
    fn direct(dc: i16, tag: u8) -> Self {
        let suffix = if dc < 0 { "-1" } else { "" };
        let plain = dc % 10000;
        let host = format!("kws{}{suffix}.web.telegram.org", plain.abs());
        Self {
            host,
            path: if dc.abs() > 10000 {
                "/apiws_test"
            } else {
                "/apiws"
            }
            .into(),
            tag,
            dc: plain,
        }
    }
}

async fn peer(
    tcp: TcpStream,
    tls: TlsAcceptor,
    target: Target,
    ready: mpsc::UnboundedSender<()>,
) -> Result<bool> {
    tcp.set_nodelay(true)?;
    let Ok(stream) = tls.accept(tcp).await else {
        return Ok(false);
    };
    assert_eq!(stream.get_ref().1.server_name(), Some(target.host.as_str()));
    let mut request_path = String::new();
    let ws = tokio_tungstenite::accept_hdr_async(stream, |req: &Request, mut res: Response| {
        request_path = req.uri().to_string();
        assert_eq!(req.headers()["host"], target.host);
        assert_eq!(req.headers()["sec-websocket-protocol"], "binary");
        res.headers_mut()
            .insert("sec-websocket-protocol", "binary".parse().expect("header"));
        Ok(res)
    })
    .await;
    let Ok(mut ws) = ws else { return Ok(false) };
    let _ = ready.send(());
    let Some(Ok(Message::Binary(init))) = ws.next().await else {
        return Ok(false);
    };
    // Normal prewarm and test traffic can share a host. Only an init claims a route.
    assert_eq!(request_path, target.path);
    assert_eq!(init.len(), 64);
    let (mut decrypt, mut encrypt) = streams(&init, &[]);
    let mut head = init.to_vec();
    decrypt.apply_keystream(&mut head);
    assert_eq!(&head[56..60], &[target.tag; 4]);
    assert_eq!(i16::from_le_bytes([head[60], head[61]]), target.dc);
    for index in 0..FRAMES {
        let mut plain = ws
            .next()
            .await
            .ok_or("missing upload")??
            .into_data()
            .to_vec();
        decrypt.apply_keystream(&mut plain);
        assert!(
            plain == packet(target.tag, index, false),
            "bad upload frame {index}"
        );
        let mut data = packet(target.tag, index, true);
        encrypt.apply_keystream(&mut data);
        ws.send(Message::binary(data)).await?;
    }
    println!(
        "verified TLS SNI={} path={} relay_dc={} subprotocol=binary",
        target.host, target.path, target.dc
    );
    ws.close(None).await?;
    Ok(true)
}

struct Server {
    port: u16,
    cert: Vec<u8>,
    ready: mpsc::UnboundedReceiver<()>,
    stop: oneshot::Sender<()>,
    worker: tokio::task::JoinHandle<Result<usize>>,
}
impl Server {
    async fn start(target: Target) -> Result<Self> {
        Self::with_failures(target, 0).await
    }
    async fn with_failures(target: Target, mut failures: usize) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let certified = rcgen::generate_simple_self_signed(vec![target.host.clone()])?;
        let cert = certified.cert.der().to_vec();
        let key = PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der());
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone().into()], key.into())?;
        let tls = TlsAcceptor::from(Arc::new(config));
        let (stop, mut recv) = oneshot::channel();
        let (tx, ready) = mpsc::unbounded_channel();
        let worker = tokio::spawn(async move {
            let mut peers = JoinSet::new();
            loop {
                tokio::select! {
                    _=&mut recv=>break,
                    socket=listener.accept()=>{
                        let (tcp,_)=socket?;
                        if failures>0{
                            failures-=1;
                            drop(tcp);
                            continue;
                        }
                        peers.spawn(peer(tcp,tls.clone(),target.clone(),tx.clone()));
                    }
                }
            }
            let mut completed = 0;
            while let Some(result) = peers.join_next().await {
                completed += usize::from(result??);
            }
            Ok(completed)
        });
        Ok(Self {
            port,
            cert,
            ready,
            stop,
            worker,
        })
    }
    fn gateway(&self) -> Gateway {
        Gateway {
            port: Some(self.port),
            root: Some(self.cert.clone()),
            address: Some(Ipv4Addr::LOCALHOST.into()),
        }
    }
    async fn finish(self, n: usize) -> Result {
        let _ = self.stop.send(());
        assert_eq!(
            timeout(Duration::from_secs(3), self.worker).await???,
            n,
            "unaccounted upstream sessions"
        );
        Ok(())
    }
}
async fn rejected(addr: SocketAddr, bytes: &[u8]) -> Result {
    let mut socket = TcpStream::connect(addr).await?;
    socket.write_all(bytes).await?;
    let mut buf = [0];
    match timeout(Duration::from_secs(2), socket.read(&mut buf)).await? {
        Ok(0) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(()),
        _ => Err("invalid handshake was not rejected".into()),
    }
}

fn direct() -> ProxyConfig {
    ProxyConfig {
        port: 0,
        pool_size: 1,
        dc_ip: [(2, Ipv4Addr::LOCALHOST.into())].into(),
        ..Default::default()
    }
}
#[tokio::test]
async fn dd_prewarm_refill_and_reject() -> Result {
    timeout(WAIT, async {
        let mut server = Server::start(Target::direct(2, 0xdd)).await?;
        let secret = Secret::generate()?;
        let bytes = hex::decode(&secret.password(None)[2..])?;
        let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = busy.local_addr()?.port();
        let proxy = Proxy::bind(ProxyConfig { port, ..direct() }, secret, server.gateway()).await?;
        let addr = proxy.address()?;
        assert!(addr.port() > port && addr.port() - port < 20);
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(proxy.run(async {
            let _ = rx.await;
        }));
        server.ready.recv().await.ok_or("prewarm failed")?;
        rejected(addr, b"GET / HTTP/1.1\r\n\r\n").await?;
        rejected(addr, &client_init(&[0; 16], 0xdd, 2).0).await?;
        client(addr, &bytes, 0xdd, 2, None).await?;
        server.ready.recv().await.ok_or("refill failed")?;
        client(addr, &bytes, 0xdd, 2, None).await?;
        let pending = TcpStream::connect(addr).await?;
        tokio::time::sleep(Duration::from_millis(30)).await;
        tx.send(()).expect("running server");
        let stats = task.await??;
        println!("{stats:?}");
        assert_eq!(stats.pool_hits, 2);
        assert_eq!(stats.rejected, 2);
        assert_eq!(stats.failed, 0);
        assert_eq!(stats.accepted, stats.finished);
        drop(pending);
        TcpListener::bind(addr).await?;
        server.finish(2).await
    })
    .await?
}

#[tokio::test]
async fn ee_media_test_dc_and_replay() -> Result {
    timeout(WAIT, async {
        let dc = -10002;
        let server = Server::start(Target::direct(dc, 0xee)).await?;
        let secret = Secret::generate()?;
        let password = secret.password(Some(DOMAIN));
        assert!(password.starts_with("ee") && password.ends_with(&hex::encode(DOMAIN)));
        let key = hex::decode(&password[2..34])?;
        let cfg = ProxyConfig {
            fake_tls_domain: Some(DOMAIN.into()),
            ..direct()
        };
        let proxy = Proxy::bind(cfg, secret, server.gateway()).await?;
        let addr = proxy.address()?;
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(proxy.run(async {
            let _ = rx.await;
        }));
        let hello_ok = hello(&key, 0)?;
        let mut forged = hello_ok.clone();
        forged[50] ^= 1;
        rejected(addr, &forged).await?;
        rejected(addr, &hello(&[0; 16], 0)?).await?;
        rejected(addr, &hello(&key, 180)?).await?;
        client(addr, &key, 0xee, dc, Some(&hello_ok)).await?;
        rejected(addr, &hello_ok).await?;
        tx.send(()).expect("running server");
        let stats = task.await??;
        println!("tamper, wrong key, expiry, replay {stats:?}");
        assert_eq!(stats.rejected, 4);
        assert_eq!(stats.failed, 0);
        assert_eq!(stats.accepted, stats.finished);
        server.finish(1).await
    })
    .await?
}

#[tokio::test]
async fn cloudflare_worker_and_relay() -> Result {
    for (worker, host, path) in [
        (true, "worker.test", "/apiws?dst=149.154.167.51&dc=2"),
        (false, "kws2.relay.test", "/apiws"),
    ] {
        timeout(WAIT, async {
            let server = Server::start(Target {
                dc: 2,
                tag: 0xef,
                host: host.into(),
                path: path.into(),
            })
            .await?;
            let config = ProxyConfig {
                pool_size: 0,
                cfproxy_domain: Some("relay.test".into()),
                cfproxy_worker_domain: worker.then(|| "worker.test".into()),
                ..direct()
            };
            let key = Secret::generate()?;
            let bytes = hex::decode(key.expose_hex())?;
            let proxy = Proxy::bind(config, key, server.gateway()).await?;
            let addr = proxy.address()?;
            let task = tokio::spawn(proxy.run_once());
            client(addr, &bytes, 0xef, 2, None).await?;
            let stats = task.await??;
            assert_eq!((stats.finished, stats.failed, stats.rejected), (1, 0, 0));
            server.finish(1).await
        })
        .await??;
    }
    Ok(())
}

/// Only the independent CLI is measured, excluding the test clients and TLS peer.
#[cfg(all(target_os = "macos", not(debug_assertions)))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn release_rss() -> Result {
    use std::{
        fs,
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    for mode in ["dd", "ee"] {
        let mut peaks = Vec::new();
        for round in 1..=3 {
            let server = Server::start(Target::direct(2, 0xdd)).await?;
            let dir = tempfile::tempdir()?;
            let cert = dir.path().join("root.der");
            fs::write(&cert, &server.cert)?;
            let mut command = Command::new("/usr/bin/time");
            command
                .arg("-l")
                .arg(env!("CARGO_BIN_EXE_exd-tgws"))
                .args([
                    "--once",
                    "--port",
                    "0",
                    "--dc-ip",
                    "2:127.0.0.1",
                    "--upstream-port",
                    &server.port.to_string(),
                    "--ca-der",
                ])
                .arg(&cert);
            if mode == "ee" {
                command.args(["--fake-tls-domain", DOMAIN]);
            }
            command
                .env("EXD_DATA_DIR", dir.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            println!("command {command:?}");
            let mut process = command.spawn()?;
            let mut out = BufReader::new(process.stdout.take().ok_or("missing proxy stdout")?);
            let mut line = String::new();
            out.read_line(&mut line)?;
            println!("round {round} {line}");
            let addr = line
                .trim()
                .strip_prefix("listening ")
                .ok_or("startup failed")?
                .parse()?;
            let app = exd_core::AppConfig::load(dir.path())?;
            let secret = hex::decode(app.credentials.proxy_secret.ok_or("missing secret")?)?;
            let handshake = if mode == "ee" {
                Some(hello(&secret, 0)?)
            } else {
                None
            };
            timeout(WAIT, client(addr, &secret, 0xdd, 2, handshake.as_deref())).await??;
            let result = process.wait_with_output()?;
            let mut stats = String::new();
            out.read_line(&mut stats)?;
            print!("{stats}");
            let report = String::from_utf8(result.stderr)?;
            println!("exit={:?}\n{report}", result.status.code());
            assert!(result.status.success());
            let peak = report
                .lines()
                .find(|s| s.contains("maximum resident set size"))
                .ok_or("no RSS")?
                .split_whitespace()
                .next()
                .ok_or("no bytes")?
                .parse::<usize>()?;
            peaks.push(peak);
            server.finish(1).await?;
        }
        println!("mode={mode} RSS bytes {peaks:?}, limit 5242880");
        assert!(
            peaks.iter().all(|&n| n <= 5 * 1024 * 1024),
            "RSS limit exceeded"
        );
    }
    Ok(())
}

#[tokio::test]
async fn failed_refill_backs_off_then_rotates_idle_connection() -> Result {
    // Drop the initial primary and alternate TLS sockets before the handshake.
    let mut server = Server::with_failures(Target::direct(2, 0xdd), 2).await?;
    let proxy = Proxy::bind(direct(), Secret::generate()?, server.gateway()).await?;
    let (stop, done) = oneshot::channel();
    let running = tokio::spawn(proxy.run(async {
        let _ = done.await;
    }));
    let start = tokio::time::Instant::now();
    timeout(Duration::from_secs(5), server.ready.recv())
        .await?
        .ok_or("no reconnect")?;
    let delay = start.elapsed();
    assert!(delay >= Duration::from_secs(1), "backoff was skipped");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(server.ready.try_recv().is_err(), "pool exceeded its bound");
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(121)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(5), server.ready.recv())
        .await?
        .ok_or("no rotation")?;
    println!("refill backoff {delay:?}, idle rotation after 121s virtual time");
    stop.send(()).expect("proxy running");
    let stats = running.await??;
    assert_eq!(stats.accepted, 0);
    server.finish(0).await
}
