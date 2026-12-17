//! Telegram ee record layer. Authentication is in ClientHello.random, not the session ID.
use super::{invalid, random};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{
    collections::{HashSet, VecDeque},
    io,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

type Signature = Hmac<Sha256>;
const WINDOW: u64 = 120;
#[derive(Default)]
struct Replays {
    order: VecDeque<(Instant, [u8; 32])>,
    seen: HashSet<[u8; 32]>,
}
static REPLAYS: LazyLock<Mutex<Replays>> = LazyLock::new(Mutex::default);

impl Replays {
    fn record(&mut self, nonce: [u8; 32]) -> io::Result<()> {
        let now = Instant::now();
        while let Some(&(at, old)) = self.order.front() {
            if now.duration_since(at) < Duration::from_secs(2 * WINDOW + 1) {
                break;
            }
            self.seen.remove(&old);
            self.order.pop_front();
        }
        if self.seen.len() >= 65536 || !self.seen.insert(nonce) {
            return Err(invalid());
        }
        self.order.push_back((now, nonce));
        Ok(())
    }
}
fn take<'a>(data: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let (value, rest) = data.split_at_checked(n).ok_or_else(invalid)?;
    *data = rest;
    Ok(value)
}
fn word(data: &mut &[u8]) -> io::Result<u16> {
    let b = take(data, 2)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}
fn vector<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let n = word(data)?;
    take(data, usize::from(n))
}
fn negotiate(mut data: &[u8], domain: &str) -> io::Result<(u16, bool)> {
    let suites = vector(&mut data)?;
    if !suites.len().is_multiple_of(2) {
        return Err(invalid());
    }
    let suite = [0x1301u16, 0x1303, 0x1302]
        .into_iter()
        .find(|v| suites.as_chunks::<2>().0.contains(&v.to_be_bytes()))
        .ok_or_else(invalid)?;
    if take(&mut data, 2)? != [1, 0] {
        return Err(invalid());
    }
    let mut extensions = vector(&mut data)?;
    if !data.is_empty() {
        return Err(invalid());
    }
    let mut hybrid = false;
    let mut x25519 = false;
    let mut matched = false;
    while !extensions.is_empty() {
        let kind = word(&mut extensions)?;
        let mut payload = vector(&mut extensions)?;
        match kind {
            0 => {
                let mut names = vector(&mut payload)?;
                while !names.is_empty() {
                    let kind = take(&mut names, 1)?[0];
                    let host = vector(&mut names)?;
                    if kind == 0 {
                        matched = host.eq_ignore_ascii_case(domain.as_bytes())
                    }
                }
            }
            51 => {
                let mut shares = vector(&mut payload)?;
                while !shares.is_empty() {
                    let group = word(&mut shares)?;
                    let key = vector(&mut shares)?;
                    hybrid |= group == 0x11ec && key.len() == 1216;
                    x25519 |= group == 29 && key.len() == 32;
                }
            }
            _ => {}
        }
    }
    if !matched || !(hybrid || x25519) {
        return Err(invalid());
    }
    Ok((suite, hybrid))
}
fn put(out: &mut Vec<u8>, v: u16) {
    out.extend(v.to_be_bytes())
}

fn response(mut hello: Vec<u8>, secret: &[u8; 16], domain: &str) -> io::Result<Vec<u8>> {
    if hello.len() < 76
        || hello[5..7] != [1, 0]
        || usize::from(u16::from_be_bytes([hello[7], hello[8]])) + 9 != hello.len()
        || hello[9..11] != [3, 3]
        || hello[43] != 32
    {
        return Err(invalid());
    }
    let mut nonce = [0; 32];
    nonce.copy_from_slice(&hello[11..43]);
    hello[11..43].fill(0);
    let mut mac = Signature::new_from_slice(secret).map_err(|_| invalid())?;
    mac.update(&hello);
    let expected = mac.clone().finalize().into_bytes();
    mac.verify_truncated_left(&nonce[..28])
        .map_err(|_| invalid())?;
    let ts = u32::from_le_bytes(std::array::from_fn(|i| expected[28 + i] ^ nonce[28 + i]));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    if now.abs_diff(u64::from(ts)) > WINDOW {
        return Err(invalid());
    }
    let (suite, hybrid) = negotiate(&hello[76..], domain)?;
    REPLAYS.lock().map_err(|_| invalid())?.record(nonce)?;
    let mut out = vec![22, 3, 3, 0, 0, 2, 0, 0, 0, 3, 3];
    out.resize(43, 0);
    out.extend(&hello[43..76]);
    put(&mut out, suite);
    out.push(0);
    let key_len = if hybrid { 1120 } else { 32 };
    put(&mut out, key_len + 14);
    out.extend([0, 43, 0, 2, 3, 4, 0, 51]);
    put(&mut out, key_len + 4);
    put(&mut out, if hybrid { 0x11ec } else { 29 });
    put(&mut out, key_len);
    if hybrid {
        out.extend(random::<1088>()?);
    }
    // Fake-TLS authenticates the flight with HMAC, never a TLS Finished.
    let exchange = tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::X25519
        .start()
        .map_err(io::Error::other)?;
    out.extend(exchange.pub_key());
    let n = out.len() as u16;
    out[3..5].copy_from_slice(&(n - 5).to_be_bytes());
    out[7..9].copy_from_slice(&(n - 9).to_be_bytes());
    out.extend([20, 3, 3, 0, 1, 1, 23, 3, 3]);
    let padding = random::<161>()?;
    let len = 64 + usize::from(padding[160] % 97);
    put(&mut out, len as u16);
    out.extend(&padding[..len]);
    let mut mac = Signature::new_from_slice(secret).map_err(|_| invalid())?;
    mac.update(&nonce);
    mac.update(&out);
    out[11..43].copy_from_slice(&mac.finalize().into_bytes());
    Ok(out)
}

pub(crate) async fn accept(
    socket: &mut TcpStream,
    secret: &[u8; 16],
    domain: &str,
) -> io::Result<()> {
    let mut h = [0; 5];
    socket.read_exact(&mut h).await?;
    let n = usize::from(u16::from_be_bytes([h[3], h[4]]));
    if !matches!(h[..3], [22, 3, 1 | 3]) || n > 16384 {
        return Err(invalid());
    }
    let mut input = vec![0; n + 5];
    input[..5].copy_from_slice(&h);
    socket.read_exact(&mut input[5..]).await?;
    let reply = response(input, secret, domain)?;
    socket.write_all(&reply).await
}
