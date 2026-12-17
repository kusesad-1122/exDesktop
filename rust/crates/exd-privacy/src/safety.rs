//! Local paste and link diagnostics. Warnings do not carry the pasted secret.
use std::{ops::Range, sync::LazyLock};

use bip39::Language;
use exd_proto::{FormattedText, TextEntityType};
use regex::Regex;
use url::{Host, Url};

/// Why the client should confirm a paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// Password, token or secret assignment.
    Assignment,
    /// Token for a Telegram bot.
    BotToken,
    /// Cloud access or developer API key.
    ApiKey,
    /// Text within a PEM private-key envelope.
    PrivateKey,
    /// JSON Web Token.
    Jwt,
    /// A phrase composed of BIP-39 words.
    Mnemonic,
}

/// A paste warning with types only, safe for logs or telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteWarning {
    /// Detected secret classes.
    pub kinds: Vec<SecretKind>,
}

static SECRETS: LazyLock<Vec<(SecretKind, Regex)>> = LazyLock::new(|| {
    [
        (SecretKind::PrivateKey, r"-----BEGIN [A-Z ]*PRIVATE KEY(?: BLOCK)?-----"),
        (SecretKind::BotToken, r"\b[0-9]{6,12}:(?:AA[A-Za-z0-9_-]{30,}|[A-Za-z0-9_-]{33,})\b"),
        (SecretKind::ApiKey, r"\b(?:sk-(?:[a-z]+-)?[A-Za-z0-9_-]{16,}|gh[pousr]_[[:alnum:]]{20,}|github_pat_[A-Za-z0-9_]{20,}|(?:AKIA|ASIA)[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{20,}|(?:sk|pk|rk)_(?:live|test)_[A-Za-z0-9]{10,}|glpat-[A-Za-z0-9_-]{16,}|xox[abpros]-[A-Za-z0-9-]{10,}|gsk_[[:alnum:]]{16,})\b"),
        (SecretKind::Jwt, r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b"),
        (SecretKind::Assignment, r#"(?ix)\b(?:password|passwd|passcode|pwd|token|secret|api[_ -]?(?:key|hash)|client[_ -]?secret|пароль|токен|секрет|密码|口令)["']?\s*[:=]\s*["']?[^\s,;"'{}]{4,}|\bBearer\s+[A-Za-z0-9._~+/=-]{16,}"#),
    ]
    .into_iter()
    .map(|(kind, pattern)| (kind, Regex::new(pattern).expect("valid secret pattern")))
    .collect()
});
static SEED_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*(?:seed(?: phrase)?|mnemonic|recovery phrase|сид[- ]?фраза|助记词)\s*[:=]\s*",
    )
    .expect("valid mnemonic label pattern")
});

fn resembles_mnemonic(input: &str) -> bool {
    input.lines().any(|line| {
        let clean = SEED_LABEL.replace(line, "");
        let words = clean.split_ascii_whitespace().collect::<Vec<_>>();
        matches!(words.len(), 12 | 15 | 18 | 21 | 24)
            && words.iter().all(|word| {
                Language::English
                    .find_word(&word.to_ascii_lowercase())
                    .is_some()
            })
    })
}

/// Detect common sensitive paste classes in at most 4096 characters.
pub fn inspect_paste(text: &str) -> Option<PasteWarning> {
    let end = text.char_indices().nth(4096).map_or(text.len(), |(i, _)| i);
    let text = &text[..end];
    let mut kinds = SECRETS
        .iter()
        .filter_map(|(kind, re)| re.is_match(text).then_some(*kind))
        .collect::<Vec<_>>();
    if resembles_mnemonic(text) {
        kinds.push(SecretKind::Mnemonic);
    }
    (!kinds.is_empty()).then_some(PasteWarning { kinds })
}

/// Phishing or promotion signal attached to a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkFlag {
    /// Displayed domain does not match the destination.
    MismatchedDomain,
    /// A Telegram mention points to another target.
    MismatchedMention,
    /// A label uses Unicode through IDNA/Punycode.
    InternationalizedDomain,
    /// A label combines Latin, Cyrillic or Greek scripts.
    MixedScripts,
    /// A domain resembles a Telegram domain.
    TelegramLookalike,
    /// A referral or tracking parameter is present.
    Tracking,
    /// The destination is not an HTTP(S) URL.
    UnsupportedScheme,
}

/// A warning for one link entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkWarning {
    /// A byte range in the displayed text.
    pub span: Range<usize>,
    /// Indicators for the destination.
    pub flags: Vec<LinkFlag>,
}

static CYRILLIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Cyrillic}").expect("valid Unicode script"));
static GREEK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Greek}").expect("valid Unicode script"));
static LATIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Latin}").expect("valid Unicode script"));
static REFERRAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:r|inv|invite|aff|partner|promo|bonus)(?:[_-]|$)|ref|^[0-9]{5,}$")
        .expect("valid referral pattern")
});

fn web_url(s: &str) -> Option<Url> {
    let s = s.trim();
    let url = if s.contains("://") {
        Url::parse(s).ok()?
    } else {
        if s.is_empty() || s.chars().any(char::is_whitespace) || !s.split('/').next()?.contains('.')
        {
            return None;
        }
        Url::parse(&format!("https://{s}")).ok()?
    };
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn canonical_host(url: &Url) -> Option<&str> {
    let host = url.host_str()?.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    Some(match host {
        "telegram.me" | "telegram.dog" => "t.me",
        _ => host,
    })
}

fn official(host: &str) -> bool {
    host == "t.me" || host == "telegram.org" || host.ends_with(".telegram.org")
}

fn telegram_lookalike(host: &str, unicode: &str) -> bool {
    if official(host) {
        return false;
    }
    let skeleton = unicode
        .chars()
        .map(|c| match c {
            'а' | 'α' => 'a',
            'е' | 'ε' => 'e',
            'і' | 'ι' => 'i',
            'ӏ' | 'ⅼ' => 'l',
            'ο' | 'о' => 'o',
            'ρ' | 'р' => 'p',
            'т' | 'τ' => 't',
            'г' => 'r',
            'м' | 'μ' => 'm',
            'ɡ' | 'ց' => 'g',
            other => other,
        })
        .collect::<String>();
    skeleton == "t.me"
        || skeleton.ends_with(".t.me")
        || skeleton.starts_with("t.me.")
        || skeleton.contains(".t.me.")
        || skeleton.contains("telegram.org")
        || skeleton.split('.').any(|label| {
            label == "telegram" || label.starts_with("telegram-") || label.ends_with("-telegram")
        })
}

fn tracking(url: &Url, host: &str) -> bool {
    url.query_pairs().any(|(key, value)| {
        let key = key.to_ascii_lowercase();
        key.starts_with("utm_")
            || matches!(
                key.as_str(),
                "ref"
                    | "referral"
                    | "ref_id"
                    | "refid"
                    | "aff"
                    | "affiliate"
                    | "aff_id"
                    | "partner"
                    | "promo"
                    | "invite"
                    | "inviter"
                    | "clickid"
                    | "click_id"
                    | "subid"
                    | "sub_id"
                    | "fbclid"
                    | "gclid"
                    | "msclkid"
            )
            || (host == "t.me"
                && matches!(
                    key.as_str(),
                    "start" | "startapp" | "startgroup" | "startattach"
                )
                && REFERRAL.is_match(&value))
    })
}

/// Analyze a displayed label and destination without connecting to it.
pub fn inspect_link(label: &str, destination: &str) -> Vec<LinkFlag> {
    let Some(url) = web_url(destination) else {
        return vec![LinkFlag::UnsupportedScheme];
    };
    let Some(host) = canonical_host(&url) else {
        return vec![LinkFlag::UnsupportedScheme];
    };
    let mut flags = Vec::new();
    if let Some(visible) = web_url(label)
        && canonical_host(&visible).is_some_and(|shown| shown != host)
    {
        flags.push(LinkFlag::MismatchedDomain);
    }
    if let Some(name) = label.trim().strip_prefix('@')
        && !(host == "t.me"
            && url
                .path_segments()
                .and_then(|mut p| p.next())
                .is_some_and(|s| s.eq_ignore_ascii_case(name)))
    {
        flags.push(LinkFlag::MismatchedMention);
    }
    if matches!(url.host(), Some(Host::Domain(_))) {
        let (unicode, _) = idna::domain_to_unicode(host);
        if host.split('.').any(|label| label.starts_with("xn--")) {
            flags.push(LinkFlag::InternationalizedDomain);
        }
        if unicode.split('.').any(|label| {
            u8::from(CYRILLIC.is_match(label))
                + u8::from(GREEK.is_match(label))
                + u8::from(LATIN.is_match(label))
                > 1
        }) {
            flags.push(LinkFlag::MixedScripts);
        }
        if telegram_lookalike(host, &unicode) {
            flags.push(LinkFlag::TelegramLookalike);
        }
    }
    if tracking(&url, host) {
        flags.push(LinkFlag::Tracking);
    }
    flags
}

fn utf16_boundary(text: &str, position: u32) -> Option<usize> {
    let mut offset = 0;
    for (i, c) in text.char_indices() {
        if offset == position {
            return Some(i);
        }
        offset += c.len_utf16() as u32;
        if offset > position {
            return None;
        }
    }
    (offset == position).then_some(text.len())
}

/// Inspect link entities using TDLib's UTF-16 offsets.
pub fn inspect_entities(text: &FormattedText) -> Vec<LinkWarning> {
    text.entities
        .iter()
        .filter_map(|e| {
            let span = utf16_boundary(&text.text, e.offset)?
                ..utf16_boundary(&text.text, e.offset.checked_add(e.length)?)?;
            let shown = &text.text[span.clone()];
            let (label, href) = match &e.kind {
                TextEntityType::Url => ("", shown),
                TextEntityType::TextUrl { url } => (shown, url.as_str()),
                TextEntityType::Other => return None,
            };
            let flags = inspect_link(label, href);
            (!flags.is_empty()).then_some(LinkWarning { span, flags })
        })
        .collect()
}
