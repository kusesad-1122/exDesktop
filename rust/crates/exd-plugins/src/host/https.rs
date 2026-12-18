//! Bounded HTTPS/1.1 with TLS verification and direct dialing of validated IPs.
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        crypto::aws_lc_rs,
        pki_types::{CertificateDer, ServerName},
    },
};
use url::Url;

use super::{HOST_BODY_LIMIT, HostContext, HostFailure, HostOutcome};

const TIME_LIMIT: Duration = Duration::from_secs(9);
const HEAD_LIMIT: usize = 8 * 1024;
const FRAMING_LIMIT: usize = 16 * 1024;

/// HTTPS transport using WebPKI roots and a DNS-pinned public destination.
pub struct PluginHttps {
    tls: TlsConnector,
    // Only the internal diagnostic constructor can provide a replacement.
    diagnostic: Option<(String, SocketAddr)>,
}

impl PluginHttps {
    /// Build the production HTTPS client with the bundled public trust roots.
    pub fn new() -> Result<Self, HostFailure> {
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        Self::with_roots(roots, None)
    }

    pub(crate) fn diagnostic(
        name: String,
        address: SocketAddr,
        ca: Vec<u8>,
    ) -> Result<Self, HostFailure> {
        if !address.ip().is_loopback() {
            return Err(HostFailure::NetworkDestination);
        }
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(ca))
            .map_err(|_| HostFailure::Failed)?;
        Self::with_roots(roots, Some((name, address)))
    }

    fn with_roots(
        roots: RootCertStore,
        diagnostic: Option<(String, SocketAddr)>,
    ) -> Result<Self, HostFailure> {
        let mut config =
            ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| HostFailure::Failed)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            tls: TlsConnector::from(Arc::new(config)),
            diagnostic,
        })
    }

    /// Connect and return the bounded UTF-8 response body, without following redirects.
    pub async fn request(
        &self,
        context: &HostContext,
        url: &Url,
        post: Option<&str>,
        headers: &[(String, String)],
    ) -> HostOutcome {
        timeout(TIME_LIMIT, self.exchange(context, url, post, headers))
            .await
            .map_err(|_| HostFailure::Limit)?
    }

    async fn addresses(&self, domain: &str, port: u16) -> Result<Vec<SocketAddr>, HostFailure> {
        if let Some((name, address)) = &self.diagnostic {
            return if domain == name && port == address.port() {
                Ok(vec![*address])
            } else {
                Err(HostFailure::NetworkDestination)
            };
        }
        let addresses = lookup_host((domain, port))
            .await
            .map_err(|_| HostFailure::Failed)?;
        let mut approved = Vec::new();
        for address in addresses {
            if !is_public(address.ip()) || approved.len() >= 64 {
                return Err(HostFailure::NetworkDestination);
            }
            approved.push(address);
        }
        if approved.is_empty() {
            return Err(HostFailure::NetworkDestination);
        }
        Ok(approved)
    }

    async fn exchange(
        &self,
        context: &HostContext,
        url: &Url,
        post: Option<&str>,
        headers: &[(String, String)],
    ) -> HostOutcome {
        let domain = url
            .domain()
            .ok_or(HostFailure::NetworkDestination)?
            .trim_end_matches('.');
        let port = url
            .port_or_known_default()
            .ok_or(HostFailure::NetworkDestination)?;
        if crate::validate_network_target(url.as_str(), &[domain.into()]).is_err() {
            return Err(HostFailure::NetworkDestination);
        }
        let request = encode(url, domain, port, post, headers)?;
        let addresses = self.addresses(domain, port).await?;
        if !context.is_current() {
            return Err(HostFailure::StaleContext);
        }
        let mut connection = None;
        for address in addresses {
            if let Ok(Ok(tcp)) = timeout(Duration::from_secs(2), TcpStream::connect(address)).await
            {
                connection = Some(tcp);
                break;
            }
        }
        let tcp = connection.ok_or(HostFailure::Failed)?;
        let server =
            ServerName::try_from(domain.to_owned()).map_err(|_| HostFailure::NetworkDestination)?;
        let mut stream = self
            .tls
            .connect(server, tcp)
            .await
            .map_err(|_| HostFailure::Failed)?;
        if !context.is_current() {
            return Err(HostFailure::StaleContext);
        }
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|_| HostFailure::Failed)?;
        if let Some(body) = post {
            stream
                .write_all(body.as_bytes())
                .await
                .map_err(|_| HostFailure::Failed)?;
        }
        response(&mut BufReader::new(stream)).await
    }
}

pub(super) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..=127).contains(&b))
                || (a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            // Exclude IPv4 transition, documentation and special-purpose prefixes.
            (first & 0xe000) == 0x2000
                && first != 0x2002
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                && (first & 0xfff0) != 0x3ff0
        }
    }
}

pub(super) fn request_headers(fields: &[String]) -> Result<Vec<(String, String)>, HostFailure> {
    const FORBIDDEN: &[&str] = &[
        "host",
        "connection",
        "transfer-encoding",
        "content-length",
        "accept-encoding",
        "upgrade",
        "trailer",
        "te",
        "expect",
        "proxy-connection",
        "proxy-authorization",
    ];
    fields
        .iter()
        .map(|line| {
            let (name, value) = line.split_once(':').ok_or(HostFailure::Invalid)?;
            let name = name.to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "authorization"
                    | "proxy-authorization"
                    | "cookie"
                    | "set-cookie"
                    | "x-api-key"
                    | "x-auth-token"
            ) {
                return Err(HostFailure::Secret);
            }
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                || FORBIDDEN.contains(&name.as_str())
                || !value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
            {
                return Err(HostFailure::Invalid);
            }
            Ok((name, value.trim().to_owned()))
        })
        .collect()
}

fn encode(
    url: &Url,
    domain: &str,
    port: u16,
    post: Option<&str>,
    headers: &[(String, String)],
) -> Result<String, HostFailure> {
    use std::fmt::Write as _;
    if post.is_some_and(|text| text.len() > HOST_BODY_LIMIT) {
        return Err(HostFailure::Limit);
    }
    let method = if post.is_some() { "POST" } else { "GET" };
    let authority = if port == 443 {
        domain.into()
    } else {
        format!("{domain}:{port}")
    };
    let target = url
        .query()
        .map_or_else(|| url.path().to_owned(), |q| format!("{}?{q}", url.path()));
    let mut request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept-Encoding: identity\r\n"
    );
    if let Some(body) = post {
        write!(request, "Content-Length: {}\r\n", body.len()).map_err(|_| HostFailure::Failed)?;
    }
    for (name, value) in headers {
        write!(request, "{name}: {value}\r\n").map_err(|_| HostFailure::Failed)?;
    }
    request.push_str("\r\n");
    if request.len() > HEAD_LIMIT {
        return Err(HostFailure::Limit);
    }
    Ok(request)
}

async fn line(
    reader: &mut (impl AsyncBufRead + Unpin),
    maximum: usize,
) -> Result<Vec<u8>, HostFailure> {
    let mut bytes = Vec::new();
    reader
        .take(maximum as u64)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(|_| HostFailure::Failed)?;
    if !bytes.ends_with(b"\r\n") {
        return Err(HostFailure::Invalid);
    }
    Ok(bytes)
}

enum Framing {
    Fixed(usize),
    Chunked,
    Close,
}

fn framing(head: &[u8]) -> Result<Framing, HostFailure> {
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut response = httparse::Response::new(&mut headers);
    if !response
        .parse(head)
        .map_err(|_| HostFailure::Invalid)?
        .is_complete()
    {
        return Err(HostFailure::Invalid);
    }
    let status = response.code.ok_or(HostFailure::Invalid)?;
    if (300..400).contains(&status) {
        return Err(HostFailure::NetworkDestination);
    }
    if !(200..300).contains(&status) {
        return Err(HostFailure::Failed);
    }
    let mut length = None;
    let mut chunked = false;
    for header in response.headers {
        if header.name.eq_ignore_ascii_case("content-length") {
            let value = std::str::from_utf8(header.value).map_err(|_| HostFailure::Invalid)?;
            let size = value.parse::<usize>().map_err(|_| HostFailure::Invalid)?;
            if !value.bytes().all(|byte| byte.is_ascii_digit()) || length.replace(size).is_some() {
                return Err(HostFailure::Invalid);
            }
        }
        if header.name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !header.value.eq_ignore_ascii_case(b"chunked") {
                return Err(HostFailure::Invalid);
            }
            chunked = true;
        }
        if header.name.eq_ignore_ascii_case("content-encoding")
            && !header.value.eq_ignore_ascii_case(b"identity")
        {
            return Err(HostFailure::Invalid);
        }
    }
    match (status, chunked, length) {
        (_, true, Some(_)) => Err(HostFailure::Invalid),
        (204 | 205, _, _) => Ok(Framing::Fixed(0)),
        (_, true, None) => Ok(Framing::Chunked),
        (_, false, Some(size)) => Ok(Framing::Fixed(size)),
        (_, false, None) => Ok(Framing::Close),
    }
}

async fn append(
    reader: &mut (impl AsyncBufRead + Unpin),
    body: &mut Vec<u8>,
    size: usize,
) -> Result<(), HostFailure> {
    if size > HOST_BODY_LIMIT - body.len() {
        return Err(HostFailure::Limit);
    }
    let offset = body.len();
    body.resize(offset + size, 0);
    reader
        .read_exact(&mut body[offset..])
        .await
        .map_err(|_| HostFailure::Failed)?;
    Ok(())
}

async fn chunks(
    reader: &mut (impl AsyncBufRead + Unpin),
    body: &mut Vec<u8>,
) -> Result<(), HostFailure> {
    let mut remaining = FRAMING_LIMIT;
    loop {
        let size_line = line(reader, remaining.min(256)).await?;
        remaining = remaining
            .checked_sub(size_line.len() + 2)
            .ok_or(HostFailure::Limit)?;
        let prefix = size_line
            .strip_suffix(b"\r\n")
            .ok_or(HostFailure::Invalid)?;
        let digits = prefix
            .split(|byte| *byte == b';')
            .next()
            .ok_or(HostFailure::Invalid)?;
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(HostFailure::Invalid);
        }
        let digits = std::str::from_utf8(digits).map_err(|_| HostFailure::Invalid)?;
        let size = usize::from_str_radix(digits, 16).map_err(|_| HostFailure::Limit)?;
        if size == 0 {
            // Trailers are intentionally not returned to the plugin.
            loop {
                let trailer = line(reader, remaining).await?;
                remaining -= trailer.len();
                if trailer == b"\r\n" {
                    return Ok(());
                }
            }
        }
        append(reader, body, size).await?;
        if line(reader, 2).await? != b"\r\n" {
            return Err(HostFailure::Invalid);
        }
    }
}

async fn response(reader: &mut (impl AsyncBufRead + Unpin)) -> HostOutcome {
    let mut head = Vec::new();
    loop {
        let item = line(reader, HEAD_LIMIT - head.len()).await?;
        head.extend_from_slice(&item);
        if item == b"\r\n" {
            break;
        }
    }
    let mut body = Vec::new();
    match framing(&head)? {
        Framing::Fixed(size) => append(reader, &mut body, size).await?,
        Framing::Chunked => chunks(reader, &mut body).await?,
        Framing::Close => {
            reader
                .take((HOST_BODY_LIMIT + 1) as u64)
                .read_to_end(&mut body)
                .await
                .map_err(|_| HostFailure::Failed)?;
            if body.len() > HOST_BODY_LIMIT {
                return Err(HostFailure::Limit);
            }
        }
    }
    String::from_utf8(body)
        .map(Some)
        .map_err(|_| HostFailure::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_address_policy_rejects_local_and_transition_ranges()
    -> Result<(), std::net::AddrParseError> {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "172.31.0.1",
            "192.168.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "100.64.0.1",
            "198.18.0.1",
            "203.0.113.5",
            "::",
            "::1",
            "::ffff:192.168.0.1",
            "fc00::1",
            "fe80::1",
            "2002::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(address.parse()?), "{address}");
        }
        assert!(is_public("1.1.1.1".parse()?));
        assert!(is_public("2606:4700:4700::1111".parse()?));
        Ok(())
    }
}
