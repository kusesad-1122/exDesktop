//! Unbypassable egress DLP, SSRF prevention and file sandbox path validation.
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

use base64::Engine;
use exd_privacy::{SecretKind, inspect_paste};
use regex::Regex;
use url::{Host, Url};

/// Category of sensitive data blocked on a plugin egress boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SensitiveCategory {
    /// Password, bearer token or secret assignment.
    SecretAssignment,
    /// Telegram Bot Token.
    BotToken,
    /// Developer or cloud API key.
    ApiKey,
    /// PEM private key envelope.
    PrivateKey,
    /// JSON Web Token.
    Jwt,
    /// BIP-39 recovery mnemonic.
    Mnemonic,
    /// Login or two-factor verification code.
    VerificationCode,
    /// Phone number.
    PhoneNumber,
    /// Telegram session key or internal database path.
    SessionOrInternalPath,
}

impl SensitiveCategory {
    /// Safe, non-sensitive tag suitable for SQLite audit logs.
    pub const fn audit_tag(self) -> &'static str {
        match self {
            Self::SecretAssignment => "secret_assignment",
            Self::BotToken => "bot_token",
            Self::ApiKey => "api_key",
            Self::PrivateKey => "private_key",
            Self::Jwt => "jwt",
            Self::Mnemonic => "bip39_mnemonic",
            Self::VerificationCode => "verification_code",
            Self::PhoneNumber => "phone_number",
            Self::SessionOrInternalPath => "session_or_internal_path",
        }
    }
}

static OTP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)(?:(?:login|verification|auth|telegram|otp|2fa|security)\s*(?:code|pin)|验证码|登录码|动态口令)[^0-9]{0,16}\b[0-9]{4,8}\b|\b[0-9]{5,6}\b[^\n]{0,20}(?:telegram|login\s*code|验证码)",
    )
    .expect("valid otp regex")
});

static PHONE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:\+[1-9][0-9]{0,2}[\s.-]?(?:\(?[0-9]{2,4}\)?[\s.-]?){2,4}[0-9]{2,4}|\b1[3-9][0-9]{9}\b)",
    )
    .expect("valid phone regex")
});

static SESSION_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:store\.sqlite3|config\.json|config\.bak|crash-reports|key_datas|cache4\.db|tgnet\.dat|userconfig\.xml|td\.binlog|auth[_-]?key\s*[:=]\s*[0-9a-f]{16,}|session[_-]?key\s*[:=]\s*[^\s,;]{8,}|EXD_DATA_DIR|exDesktop-rs[/\\]accounts)",
    )
    .expect("valid session path regex")
});

static BASE64_CHUNK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9+/]{24,}={0,2}").expect("valid base64 chunk regex"));

fn push_unique(out: &mut Vec<SensitiveCategory>, category: SensitiveCategory) {
    if !out.contains(&category) {
        out.push(category);
    }
}

fn inspect_plain_slice(text: &str, out: &mut Vec<SensitiveCategory>) {
    // `inspect_paste` scans up to 4096 chars; slide with overlap so large payloads cannot bypass.
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut start_idx = 0usize;
    loop {
        let start_byte = chars.get(start_idx).map_or(text.len(), |(b, _)| *b);
        let end_idx = (start_idx + 4096).min(chars.len());
        let end_byte = chars.get(end_idx).map_or(text.len(), |(b, _)| *b);
        let window = &text[start_byte..end_byte];
        if let Some(warning) = inspect_paste(window) {
            for kind in warning.kinds {
                let cat = match kind {
                    SecretKind::Assignment => SensitiveCategory::SecretAssignment,
                    SecretKind::BotToken => SensitiveCategory::BotToken,
                    SecretKind::ApiKey => SensitiveCategory::ApiKey,
                    SecretKind::PrivateKey => SensitiveCategory::PrivateKey,
                    SecretKind::Jwt => SensitiveCategory::Jwt,
                    SecretKind::Mnemonic => SensitiveCategory::Mnemonic,
                };
                push_unique(out, cat);
            }
        }
        if end_idx >= chars.len() {
            break;
        }
        start_idx = end_idx.saturating_sub(256);
    }

    if OTP_RE.is_match(text) {
        push_unique(out, SensitiveCategory::VerificationCode);
    }
    if PHONE_RE.is_match(text) {
        push_unique(out, SensitiveCategory::PhoneNumber);
    }
    if SESSION_PATH_RE.is_match(text) {
        push_unique(out, SensitiveCategory::SessionOrInternalPath);
    }
}

fn percent_decode_lossy(input: &str) -> Option<String> {
    if !input.contains('%') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_pair) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_pair, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Inspect any outbound plugin payload (URL, header, body, message, clipboard or file write).
/// Returns detected sensitive categories; empty means clean.
pub fn inspect_egress(text: &str) -> Vec<SensitiveCategory> {
    let mut found = Vec::new();
    inspect_plain_slice(text, &mut found);
    if let Some(decoded) = percent_decode_lossy(text) {
        inspect_plain_slice(&decoded, &mut found);
    }
    for mat in BASE64_CHUNK_RE.find_iter(text).take(16) {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(mat.as_str())
            && let Ok(decoded) = std::str::from_utf8(&bytes)
        {
            inspect_plain_slice(decoded, &mut found);
        }
    }
    found
}

/// Build a safe audit target summary that never exposes blocked secret plaintext.
pub fn sanitize_audit_target(raw: &str) -> String {
    let categories = inspect_egress(raw);
    if !categories.is_empty() {
        let tags: Vec<&str> = categories.iter().map(|c| c.audit_tag()).collect();
        return format!("[redacted:{}]", tags.join(","));
    }
    format!("[redacted:payload_bytes={}]", raw.len())
}

/// Reasons why a network destination is rejected before any connection is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkReject {
    /// URL failed parsing.
    InvalidUrl,
    /// Non-HTTPS scheme (including HTTP, UDP, file, ws).
    UnsupportedScheme(String),
    /// Localhost, loopback, RFC1918 private IP or link-local SSRF target.
    SsrfBlocked(String),
    /// Domain was not declared in the plugin manifest's `allowed_domains`.
    UndeclaredDomain(String),
}

fn is_private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || (a == 100 && (64..=127).contains(&b))
        || (a == 0)
}

fn is_private_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_private_v4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00
        || (seg0 & 0xffc0) == 0xfe80
}

/// Validate an outbound network URL against HTTPS, SSRF and manifest allowlist rules.
pub fn validate_network_target(
    raw_url: &str,
    declared_domains: &[String],
) -> Result<String, NetworkReject> {
    let url = Url::parse(raw_url.trim()).map_err(|_| NetworkReject::InvalidUrl)?;
    if url.scheme() != "https" {
        return Err(NetworkReject::UnsupportedScheme(url.scheme().to_owned()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(NetworkReject::InvalidUrl);
    }
    let host = url.host().ok_or(NetworkReject::InvalidUrl)?;
    match host {
        Host::Ipv4(ip) => {
            if is_private_v4(ip) {
                return Err(NetworkReject::SsrfBlocked(ip.to_string()));
            }
            Err(NetworkReject::SsrfBlocked(format!("raw_ip:{ip}")))
        }
        Host::Ipv6(ip) => {
            if is_private_v6(ip) {
                return Err(NetworkReject::SsrfBlocked(ip.to_string()));
            }
            Err(NetworkReject::SsrfBlocked(format!("raw_ip:{ip}")))
        }
        Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
            {
                return Err(NetworkReject::SsrfBlocked(lower));
            }
            if let Ok(ip) = lower.parse::<IpAddr>() {
                let private = match ip {
                    IpAddr::V4(v4) => is_private_v4(v4),
                    IpAddr::V6(v6) => is_private_v6(v6),
                };
                if private {
                    return Err(NetworkReject::SsrfBlocked(lower));
                }
                return Err(NetworkReject::SsrfBlocked(format!("raw_ip:{lower}")));
            }
            let declared = declared_domains.iter().any(|allowed| {
                let allowed = allowed.trim().trim_end_matches('.').to_ascii_lowercase();
                !allowed.is_empty() && lower == allowed
            });
            if !declared {
                return Err(NetworkReject::UndeclaredDomain(lower));
            }
            Ok(lower)
        }
    }
}

/// Reasons why a plugin file path access is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathReject {
    /// Empty path or contains `..` traversal segments.
    Traversal,
    /// Targets protected client storage (`EXD_DATA_DIR`, `accounts/`, `tdlib/`, `store.sqlite3`, etc.).
    ProtectedClientData,
    /// No authorized root directory has been granted or path escapes the authorized root.
    OutsideAuthorizedRoot,
}

const PROTECTED_SEGMENTS: [&str; 8] = [
    "store.sqlite3",
    "config.json",
    "config.bak",
    "crash-reports",
    "accounts",
    "tdlib",
    "tdata",
    "key_datas",
];

fn normalize_lexical(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(part) => out.push(part),
        }
    }
    Some(out)
}

pub(crate) fn mentions_protected_data(path: &Path, data_dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    if path.components().count() >= data_dir.components().count()
        && path
            .iter()
            .zip(data_dir.iter())
            .all(|(candidate, root)| candidate.eq_ignore_ascii_case(root))
    {
        return true;
    }
    if path.starts_with(data_dir) {
        return true;
    }
    if let Ok(canon_data) = data_dir.canonicalize()
        && path.starts_with(&canon_data)
    {
        return true;
    }
    for component in path.components() {
        if let Component::Normal(seg) = component {
            let lower = seg.to_string_lossy().to_ascii_lowercase();
            if PROTECTED_SEGMENTS.iter().any(|item| *item == lower)
                || lower.ends_with(".sqlite3")
                || lower.ends_with(".sqlite3-wal")
                || lower.ends_with(".sqlite3-shm")
            {
                return true;
            }
        }
    }
    false
}

pub(crate) fn scoped_file_target<'a>(
    raw: &str,
    scopes: impl Iterator<Item = &'a str>,
    data_dir: &Path,
) -> Result<(&'a str, PathBuf), PathReject> {
    let target = normalize_lexical(Path::new(raw)).ok_or(PathReject::Traversal)?;
    if target.as_os_str().is_empty() || mentions_protected_data(&target, data_dir) {
        return Err(PathReject::ProtectedClientData);
    }
    let scope = if target.is_absolute() {
        scopes
            .filter(|scope| target.starts_with(scope))
            .max_by_key(|scope| Path::new(scope).components().count())
    } else {
        let mut scopes = scopes;
        let first = scopes.next();
        if scopes.next().is_some() {
            return Err(PathReject::OutsideAuthorizedRoot);
        }
        first
    }
    .ok_or(PathReject::OutsideAuthorizedRoot)?;
    let root = Path::new(scope);
    let relative = if target.is_absolute() {
        target
            .strip_prefix(root)
            .map_err(|_| PathReject::OutsideAuthorizedRoot)?
            .to_owned()
    } else {
        target
    };
    if relative.file_name().is_none() || mentions_protected_data(&root.join(&relative), data_dir) {
        return Err(PathReject::ProtectedClientData);
    }
    Ok((scope, relative))
}

/// Validate that a requested file path is strictly inside an explicitly authorized directory
/// and never touches `EXD_DATA_DIR` or internal client databases/configs.
pub fn validate_file_path(
    raw_path: &str,
    authorized_roots: &[PathBuf],
    data_dir: &Path,
) -> Result<PathBuf, PathReject> {
    if raw_path.trim().is_empty() {
        return Err(PathReject::Traversal);
    }
    let candidate = Path::new(raw_path);
    if candidate
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(PathReject::Traversal);
    }
    if mentions_protected_data(candidate, data_dir) {
        return Err(PathReject::ProtectedClientData);
    }
    if authorized_roots.is_empty() {
        return Err(PathReject::OutsideAuthorizedRoot);
    }
    for root in authorized_roots {
        let Ok(canon_root) = root.canonicalize() else {
            continue;
        };
        if mentions_protected_data(&canon_root, data_dir) {
            continue;
        }
        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            canon_root.join(candidate)
        };
        let Some(lexical) = normalize_lexical(&joined) else {
            return Err(PathReject::Traversal);
        };
        if mentions_protected_data(&lexical, data_dir) {
            return Err(PathReject::ProtectedClientData);
        }
        let resolved = if lexical.exists() {
            lexical
                .canonicalize()
                .map_err(|_| PathReject::OutsideAuthorizedRoot)?
        } else if let Some(parent) = lexical.parent() {
            let canon_parent = parent
                .canonicalize()
                .map_err(|_| PathReject::OutsideAuthorizedRoot)?;
            match lexical.file_name() {
                Some(name) => canon_parent.join(name),
                None => canon_parent,
            }
        } else {
            return Err(PathReject::OutsideAuthorizedRoot);
        };
        if mentions_protected_data(&resolved, data_dir) {
            return Err(PathReject::ProtectedClientData);
        }
        if resolved.starts_with(&canon_root) {
            return Ok(resolved);
        }
    }
    Err(PathReject::OutsideAuthorizedRoot)
}
