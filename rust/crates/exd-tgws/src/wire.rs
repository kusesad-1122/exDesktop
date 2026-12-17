//! obfuscated2 is terminated at the local proxy. Upstream uses a new unsalted nonce.
use super::{fake_tls, invalid, random};
use aes::cipher::{KeyIvInit, StreamCipher};
use sha2::{Digest, Sha256};
use std::io;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
};

pub(crate) type Cipher = ctr::Ctr128BE<aes::Aes256>;
pub(crate) const MAX_FRAME: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Route {
    pub dc: i16,
    pub media: bool,
    pub test: bool,
}
impl Route {
    fn parse(raw: i16) -> io::Result<Self> {
        let id = raw.checked_abs().ok_or_else(invalid)?;
        let test = id >= 10000;
        let dc = if test { id - 10000 } else { id };
        match (test, dc) {
            (true, 1..=3) | (false, 1..=5 | 203) => Ok(Self {
                dc,
                media: raw < 0,
                test,
            }),
            _ => Err(invalid()),
        }
    }
}

fn reserved(init: &[u8]) -> bool {
    init[0] == 0xef
        || matches!(
            &init[..4],
            b"HEAD"
                | b"POST"
                | b"GET "
                | b"OPTI"
                | b"\xee\xee\xee\xee"
                | b"\xdd\xdd\xdd\xdd"
                | b"\x16\x03\x01\x02"
        )
        || init[4..8] == [0; 4]
}
fn cipher(seed: &[u8], secret: Option<&[u8; 16]>) -> io::Result<Cipher> {
    let (key, iv) = seed.split_at(32);
    let salted;
    let key = if let Some(secret) = secret {
        salted = Sha256::new()
            .chain_update(key)
            .chain_update(secret)
            .finalize();
        &salted[..]
    } else {
        key
    };
    Cipher::new_from_slices(key, iv).map_err(|_| invalid())
}
fn keys(init: &[u8; 64], secret: Option<&[u8; 16]>) -> io::Result<(Cipher, Cipher)> {
    let mut seed = [0; 48];
    seed.copy_from_slice(&init[8..56]);
    let forward = cipher(&seed, secret)?;
    seed.reverse();
    Ok((forward, cipher(&seed, secret)?))
}

pub(crate) struct Reader {
    socket: OwnedReadHalf,
    remaining: Option<usize>,
    decrypt: Cipher,
    tag: u8,
}
pub(crate) struct Writer {
    socket: OwnedWriteHalf,
    tls: bool,
    encrypt: Cipher,
}

async fn read_exact(
    socket: &mut OwnedReadHalf,
    remaining: &mut Option<usize>,
    mut out: &mut [u8],
) -> io::Result<()> {
    let Some(left) = remaining else {
        return socket.read_exact(out).await.map(|_| ());
    };
    while !out.is_empty() {
        if *left == 0 {
            let mut h = [0; 5];
            socket.read_exact(&mut h).await?;
            let n = u16::from_be_bytes([h[3], h[4]]) as usize;
            if h[..3] == [20, 3, 3] && n == 1 && socket.read_u8().await? == 1 {
                continue;
            }
            if h[..3] != [23, 3, 3] || !(1..=16384).contains(&n) {
                return Err(invalid());
            }
            *left = n;
        }
        let n = out.len().min(*left);
        socket.read_exact(&mut out[..n]).await?;
        *left -= n;
        out = &mut out[n..];
    }
    Ok(())
}
impl Reader {
    async fn plain(&mut self, data: &mut [u8]) -> io::Result<()> {
        read_exact(&mut self.socket, &mut self.remaining, data).await?;
        self.decrypt.apply_keystream(data);
        Ok(())
    }
    pub async fn packet(&mut self) -> io::Result<Vec<u8>> {
        let mut head = [0; 4];
        self.plain(&mut head[..1]).await?;
        let (header, n) = if self.tag == 0xef {
            let words = head[0] & 0x7f;
            if words == 0x7f {
                self.plain(&mut head[1..]).await?;
                (4, (u32::from_le_bytes(head) >> 8) as usize * 4)
            } else {
                (1, usize::from(words) * 4)
            }
        } else {
            self.plain(&mut head[1..]).await?;
            (4, (u32::from_le_bytes(head) & 0x7fff_ffff) as usize)
        };
        if n == 0 || n > MAX_FRAME - header {
            return Err(invalid());
        }
        let mut packet = vec![0; n + header];
        packet[..header].copy_from_slice(&head[..header]);
        self.plain(&mut packet[header..]).await?;
        Ok(packet)
    }
}
impl Writer {
    pub async fn send(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        self.encrypt.apply_keystream(bytes);
        for chunk in bytes.chunks(16384) {
            if self.tls {
                let [hi, lo] = (chunk.len() as u16).to_be_bytes();
                self.socket.write_all(&[23, 3, 3, hi, lo]).await?;
            }
            self.socket.write_all(chunk).await?;
        }
        Ok(())
    }
}

pub(crate) struct Client {
    pub route: Route,
    pub reader: Reader,
    pub writer: Writer,
}
impl Client {
    pub async fn accept(
        mut socket: TcpStream,
        secret: &[u8; 16],
        domain: Option<&str>,
    ) -> io::Result<Self> {
        if let Some(domain) = domain {
            fake_tls::accept(&mut socket, secret, domain).await?;
        }
        let (mut input, output) = socket.into_split();
        let mut remaining = domain.map(|_| 0);
        let mut init = [0; 64];
        read_exact(&mut input, &mut remaining, &mut init[..8]).await?;
        if reserved(&init) {
            return Err(invalid());
        }
        read_exact(&mut input, &mut remaining, &mut init[8..]).await?;
        let (mut decrypt, encrypt) = keys(&init, Some(secret))?;
        decrypt.apply_keystream(&mut init);
        let tag = init[56];
        if !matches!(tag, 0xef | 0xee | 0xdd) || init[56..60] != [tag; 4] {
            return Err(invalid());
        }
        let route = Route::parse(i16::from_le_bytes([init[60], init[61]]))?;
        Ok(Self {
            route,
            reader: Reader {
                socket: input,
                remaining,
                decrypt,
                tag,
            },
            writer: Writer {
                socket: output,
                tls: domain.is_some(),
                encrypt,
            },
        })
    }

    pub fn relay(&self) -> io::Result<([u8; 64], Cipher, Cipher)> {
        let mut init = random::<64>()?;
        while reserved(&init) {
            init = random()?;
        }
        let (mut up, down) = keys(&init, None)?;
        let mut encrypted = init;
        let dc = if self.route.media {
            -self.route.dc
        } else {
            self.route.dc
        };
        encrypted[56..60].fill(self.reader.tag);
        encrypted[60..62].copy_from_slice(&dc.to_le_bytes());
        up.apply_keystream(&mut encrypted);
        init[56..].copy_from_slice(&encrypted[56..]);
        Ok((init, up, down))
    }
}
