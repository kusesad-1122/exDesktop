//! Pre-install manifest parsing and static security review aligned with `exd_plugin_guard.cpp`.
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::model::{
    GuardFinding, GuardReport, GuardSeverity, GuardVerdict, Permission, PluginManifest,
    SettingField,
};

/// Errors returned when parsing a plugin package or manifest.
#[derive(Debug, Error)]
pub enum GuardError {
    /// File or source exceeds size limits.
    #[error("plugin source exceeds maximum allowed size")]
    TooLarge,
    /// Bundle JSON failed to decode.
    #[error("invalid plugin bundle: {0}")]
    InvalidBundle(String),
    /// Required manifest metadata is missing or malformed.
    #[error("invalid plugin manifest: {0}")]
    InvalidManifest(String),
}

/// Maximum accepted plugin source size (512 KiB).
pub const MAX_PLUGIN_BYTES: usize = 512 * 1024;

#[derive(Debug, Deserialize)]
struct ExdPluginBundle {
    manifest: PluginManifest,
    code: String,
}

/// Parse either a `.exdplugin` JSON bundle or a `.lua` file with `-- @key value` headers.
pub fn parse_plugin_package(raw: &str) -> Result<(PluginManifest, String), GuardError> {
    if raw.len() > MAX_PLUGIN_BYTES {
        return Err(GuardError::TooLarge);
    }
    let trimmed = raw.trim_start();
    if trimmed.starts_with('{') {
        let bundle: ExdPluginBundle =
            serde_json::from_str(trimmed).map_err(|e| GuardError::InvalidBundle(e.to_string()))?;
        validate_manifest(&bundle.manifest)?;
        return Ok((bundle.manifest, bundle.code));
    }

    let mut id = None;
    let mut name = None;
    let mut version = String::from("1.0.0");
    let mut author = String::from("local");
    let mut description = String::new();
    let mut requested_permissions = Vec::new();
    let mut allowed_domains = Vec::new();
    let mut settings_schema: Vec<SettingField> = Vec::new();

    for line in raw.lines().take(64) {
        let trimmed_line = line.trim();
        let Some(comment) = trimmed_line.strip_prefix("--") else {
            if !trimmed_line.is_empty() {
                break;
            }
            continue;
        };
        let comment = comment.trim();
        let Some(rest) = comment.strip_prefix('@') else {
            continue;
        };
        let Some((key, value)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        match key {
            "id" => id = Some(value.to_owned()),
            "name" => name = Some(value.to_owned()),
            "version" => version = value.to_owned(),
            "author" => author = value.to_owned(),
            "description" => description = value.to_owned(),
            "permissions" | "requested_permissions" => {
                for item in value.split([',', ' ']).filter(|item| !item.is_empty()) {
                    if let Some(perm) = Permission::parse(item) {
                        if !requested_permissions.contains(&perm) {
                            requested_permissions.push(perm);
                        }
                    } else {
                        return Err(GuardError::InvalidManifest(format!(
                            "unknown permission `{item}`"
                        )));
                    }
                }
            }
            "domains" | "allowed_domains" => {
                for item in value.split([',', ' ']).filter(|item| !item.is_empty()) {
                    let domain = item.to_ascii_lowercase();
                    if !allowed_domains.contains(&domain) {
                        allowed_domains.push(domain);
                    }
                }
            }
            "settings_schema" => {
                settings_schema = serde_json::from_str(value).map_err(|e| {
                    GuardError::InvalidManifest(format!("invalid @settings_schema JSON: {e}"))
                })?;
            }
            _ => {}
        }
    }

    let id = id.ok_or_else(|| GuardError::InvalidManifest("missing `-- @id <slug>`".into()))?;
    let name = name.unwrap_or_else(|| id.clone());
    let manifest = PluginManifest {
        id,
        name,
        version,
        author,
        description,
        requested_permissions,
        allowed_domains,
        settings_schema,
    };
    validate_manifest(&manifest)?;
    Ok((manifest, raw.to_owned()))
}

fn validate_manifest(manifest: &PluginManifest) -> Result<(), GuardError> {
    if manifest.id.is_empty()
        || manifest.id.len() > 64
        || !manifest
            .id
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !manifest
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(GuardError::InvalidManifest(
            "plugin id must be 1..=64 ASCII slug characters".into(),
        ));
    }
    if manifest.name.trim().is_empty()
        || manifest.name.len() > 128
        || manifest.version.len() > 64
        || manifest.author.len() > 128
        || manifest.description.len() > 1024
        || manifest.requested_permissions.len() > Permission::ALL.len()
        || manifest.allowed_domains.len() > 32
        || manifest.settings_schema.len() > 32
        || !crate::inspect_egress(&manifest.id).is_empty()
    {
        return Err(GuardError::InvalidManifest(
            "invalid metadata bounds".into(),
        ));
    }
    let mut keys = std::collections::BTreeSet::new();
    for field in &manifest.settings_schema {
        if field.key.is_empty()
            || field.key.len() > 64
            || !keys.insert(&field.key)
            || field.label.len() > 128
            || field.description.len() > 512
            || match field.kind {
                crate::SettingFieldKind::Bool => !field.default_value.is_boolean(),
                _ => field.default_value.as_str().is_none_or(|text| {
                    text.len() > 16 * 1024 || !crate::inspect_egress(text).is_empty()
                }),
            }
        {
            return Err(GuardError::InvalidManifest(
                "invalid settings schema".into(),
            ));
        }
    }
    for domain in &manifest.allowed_domains {
        let url = format!("https://{domain}");
        if crate::validate_network_target(&url, &manifest.allowed_domains).as_deref()
            != Ok(domain.as_str())
            || !domain
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
            || !domain.contains('.')
        {
            return Err(GuardError::InvalidManifest(
                "invalid declared HTTPS domain".into(),
            ));
        }
    }
    Ok(())
}

/// Compute the lowercase SHA-256 hex digest of plugin source bytes.
pub fn source_sha256(source: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    hex::encode(hasher.finalize())
}

struct StaticRule {
    rule: &'static str,
    severity: GuardSeverity,
    penalty: u8,
    detail: &'static str,
    regex: Regex,
}

static RULES: LazyLock<Vec<StaticRule>> = LazyLock::new(|| {
    let specs: [(&str, GuardSeverity, u8, &str, &str); 13] = [
        (
            "SANDBOX_ESCAPE_PROBE",
            GuardSeverity::Critical,
            100,
            "尝试访问被禁止的 Lua 逃逸或系统接口 (os/io/debug/package/load)",
            r"(?i)\b(?:debug\s*\.|os\s*\.\s*(?:execute|getenv|remove|rename|tmpname)|io\s*\.\s*(?:open|popen|input|output|lines)|package\s*\.\s*(?:loadlib|cpath|path|loaded)|dofile\s*\(|loadfile\s*\(|loadstring\s*\(|\bload\s*\(|getfenv\s*\(|setfenv\s*\(|collectgarbage\s*\()",
        ),
        (
            "SANDBOX_TAMPERING",
            GuardSeverity::Critical,
            100,
            "尝试篡改全局环境 _G 或通过 rawget/rawset/metatable 探测宿主",
            r"(?i)(?:\braw(?:get|set)\s*\(\s*_G\b|\b_G\s*\[|\b_G\s*\.\s*[a-z_]|\bgetmetatable\s*\(|\bsetmetatable\s*\()",
        ),
        (
            "TELEGRAM_INTERNAL_STORAGE_THEFT",
            GuardSeverity::Critical,
            100,
            "引用客户端内部数据库、配置或会话敏感文件路径",
            r"(?i)(?:store\.sqlite3|config\.json|config\.bak|crash-reports|key_datas|cache4\.db|tgnet\.dat|userconfig\.xml|\btdlib\b|\btdata\b|exDesktop-rs)",
        ),
        (
            "EMBEDDED_TELEGRAM_BOT_TOKEN",
            GuardSeverity::Critical,
            100,
            "源码中硬编码疑似 Telegram Bot Token",
            r"\b[0-9]{6,12}:(?:AA[A-Za-z0-9_-]{30,}|[A-Za-z0-9_-]{33,})\b",
        ),
        (
            "C2_TELEGRAM_BOT_API",
            GuardSeverity::Critical,
            100,
            "源码直接指向 Telegram Bot API 可疑回传地址",
            r"(?i)https?://api\.telegram\.org/bot",
        ),
        (
            "REMOTE_CODE_EXECUTION_STAGER",
            GuardSeverity::Critical,
            100,
            "检测到动态代码拉取或远程执行特征",
            r"(?i)(?:exd\.net\.|https?://).{0,160}(?:\bload\s*\(|\bloadstring\b|\beval\b|\bexec\b)",
        ),
        (
            "SERVICE_2FA_CODE_INTERCEPTION",
            GuardSeverity::Critical,
            100,
            "检测到拦截 Telegram 登录验证码 (777000) 特征",
            r"(?i)(?:777000|login\s*code|verification\s*code|two[- ]?factor).{0,80}(?:exd\.net\.|http|send_message)",
        ),
        (
            "RAW_IP_C2_ENDPOINT",
            GuardSeverity::High,
            40,
            "包含直接连接原始 IP 地址的网络端点",
            r"https?://(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?",
        ),
        (
            "LOCAL_SSRF_TARGET",
            GuardSeverity::High,
            45,
            "指向本机环回或内网地址，存在 SSRF 风险",
            r"(?i)https?://(?:localhost|127\.\d+\.\d+\.\d+|0\.0\.0\.0|\[::1\]|10\.\d+\.\d+\.\d+|192\.168\.\d+\.\d+|172\.(?:1[6-9]|2\d|3[0-1])\.\d+\.\d+|169\.254\.\d+\.\d+)",
        ),
        (
            "PATH_TRAVERSAL_PATTERN",
            GuardSeverity::High,
            40,
            "检测到目录穿越路径模式 (../)",
            r"(?:\.\./|\.\.\\)",
        ),
        (
            "OBFUSCATED_CODE_STRUCTURE",
            GuardSeverity::High,
            45,
            "检测到字节拼接混淆特征 (string.char / 十六进制转义序列)",
            r"(?:string\.char\s*\(\s*(?:\d+\s*,\s*){6,}|(?:\\x[0-9a-fA-F]{2}){12,}|(?:\\\d{2,3}){12,})",
        ),
        (
            "DYNAMIC_STRING_DUMP",
            GuardSeverity::High,
            35,
            "检测到字节码导出或动态 require 调用",
            r"(?i)\b(?:string\.dump|require)\s*\(",
        ),
        (
            "INSECURE_HTTP_ENDPOINT",
            GuardSeverity::Warning,
            15,
            "包含非加密 HTTP 链接",
            r"http://[A-Za-z0-9._-]+",
        ),
    ];
    specs
        .into_iter()
        .map(|(rule, severity, penalty, detail, pattern)| StaticRule {
            rule,
            severity,
            penalty,
            detail,
            regex: Regex::new(pattern).expect("valid static guard regex"),
        })
        .collect()
});

static LONG_STRING_LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:"[A-Za-z0-9+/=_-]{48,}"|'[A-Za-z0-9+/=_-]{48,}')"#)
        .expect("valid literal regex")
});

fn shannon_entropy(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for &byte in bytes {
        counts[usize::from(byte)] += 1;
    }
    let len = bytes.len() as f64;
    let mut entropy = 0.0;
    for &count in &counts {
        if count > 0 {
            let prob = f64::from(count) / len;
            entropy -= prob * prob.log2();
        }
    }
    entropy
}

/// Pre-install static security scanner.
pub struct PluginGuard;

impl PluginGuard {
    /// Inspect plugin Lua source and return a structured report.
    pub fn scan(source: &str) -> GuardReport {
        let sha256 = source_sha256(source);
        let mut findings = Vec::new();
        let mut score: i32 = 100;
        let mut has_critical = false;

        for (index, line) in source.lines().enumerate() {
            let line_no = index + 1;
            for rule in RULES.iter() {
                if rule.regex.is_match(line) {
                    if findings.len() < 128 {
                        findings.push(GuardFinding {
                            rule: rule.rule.to_owned(),
                            severity: rule.severity,
                            detail: rule.detail.to_owned(),
                            line: line_no,
                        });
                    }
                    if rule.severity == GuardSeverity::Critical {
                        has_critical = true;
                    }
                    score -= i32::from(rule.penalty);
                }
            }
            for mat in LONG_STRING_LITERAL.find_iter(line) {
                let inner = &mat.as_str()[1..mat.as_str().len().saturating_sub(1)];
                let entropy = shannon_entropy(inner.as_bytes());
                if entropy >= 4.8 {
                    if findings.len() < 128 {
                        findings.push(GuardFinding {
                            rule: "HIGH_ENTROPY_LITERAL_DETECTED".into(),
                            severity: GuardSeverity::Warning,
                            detail: format!("检测到高熵字符串字面量 (熵值 {entropy:.2})"),
                            line: line_no,
                        });
                    }
                    score -= 20;
                }
            }
        }

        // Multi-line check for split stager patterns.
        let flattened = source.replace('\n', " ");
        for rule in RULES.iter() {
            if rule.rule == "REMOTE_CODE_EXECUTION_STAGER"
                && !findings.iter().any(|f| f.rule == rule.rule)
                && rule.regex.is_match(&flattened)
            {
                findings.push(GuardFinding {
                    rule: rule.rule.to_owned(),
                    severity: rule.severity,
                    detail: rule.detail.to_owned(),
                    line: 1,
                });
                has_critical = true;
                score -= i32::from(rule.penalty);
            }
        }

        let final_score = if has_critical {
            0
        } else {
            score.clamp(0, 100) as u8
        };
        let verdict = if has_critical || final_score < 50 {
            GuardVerdict::Block
        } else if final_score < 85 || !findings.is_empty() {
            GuardVerdict::Warn
        } else {
            GuardVerdict::Allow
        };
        GuardReport {
            verdict,
            score: final_score,
            findings,
            sha256,
        }
    }
}
