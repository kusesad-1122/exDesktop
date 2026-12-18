//! Core types for plugin manifests, security policies, guard reports and hook results.
use std::collections::BTreeMap;

use exd_core::PluginSecurityLevel;
use serde::{Deserialize, Serialize};

/// Origin of an installed plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSource {
    /// Bundled, audited first-party plugin.
    Builtin,
    /// Imported by the user from a local `.lua` or `.exdplugin` file.
    Local,
}

impl PluginSource {
    /// Database representation for this source.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Local => "local",
        }
    }

    /// Parse from a database string.
    pub fn parse(value: &str) -> Self {
        match value {
            "builtin" => Self::Builtin,
            _ => Self::Local,
        }
    }
}

/// Capability permissions that a plugin can request from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    /// Read text from the system clipboard.
    ClipboardRead,
    /// Write text to the system clipboard.
    ClipboardWrite,
    /// Issue HTTPS requests to explicitly declared public domains.
    Network,
    /// Read or write files inside an explicitly authorized directory.
    Files,
    /// Send messages through the active account.
    SendMessage,
    /// Edit or delete messages.
    EditDeleteMessage,
    /// Show desktop notifications.
    Notifications,
    /// Open external HTTP(S) links.
    OpenLink,
}

impl Permission {
    /// All defined capability permissions.
    pub const ALL: [Self; 8] = [
        Self::ClipboardRead,
        Self::ClipboardWrite,
        Self::Network,
        Self::Files,
        Self::SendMessage,
        Self::EditDeleteMessage,
        Self::Notifications,
        Self::OpenLink,
    ];

    /// Canonical storage key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::ClipboardRead => "ClipboardRead",
            Self::ClipboardWrite => "ClipboardWrite",
            Self::Network => "Network",
            Self::Files => "Files",
            Self::SendMessage => "SendMessage",
            Self::EditDeleteMessage => "EditDeleteMessage",
            Self::Notifications => "Notifications",
            Self::OpenLink => "OpenLink",
        }
    }

    /// Localized Chinese title for the UI.
    pub const fn title_zh(self) -> &'static str {
        match self {
            Self::ClipboardRead => "读取剪贴板",
            Self::ClipboardWrite => "写入剪贴板",
            Self::Network => "网络访问 (HTTPS)",
            Self::Files => "本地文件访问",
            Self::SendMessage => "发送消息",
            Self::EditDeleteMessage => "编辑/删除消息",
            Self::Notifications => "桌面通知",
            Self::OpenLink => "打开外部链接",
        }
    }

    /// Parse a permission name from a manifest or database row.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "ClipboardRead" | "clipboard_read" => Some(Self::ClipboardRead),
            "ClipboardWrite" | "clipboard_write" => Some(Self::ClipboardWrite),
            "Network" | "network" => Some(Self::Network),
            "Files" | "files" => Some(Self::Files),
            "SendMessage" | "send_message" => Some(Self::SendMessage),
            "EditDeleteMessage" | "edit_delete_message" => Some(Self::EditDeleteMessage),
            "Notifications" | "notifications" => Some(Self::Notifications),
            "OpenLink" | "open_link" => Some(Self::OpenLink),
            _ => None,
        }
    }

    /// Whether this capability can leak sensitive data or mutate external state.
    pub const fn is_sensitive(self) -> bool {
        matches!(
            self,
            Self::ClipboardRead
                | Self::ClipboardWrite
                | Self::Network
                | Self::Files
                | Self::SendMessage
                | Self::EditDeleteMessage
                | Self::OpenLink
        )
    }
}

/// Persisted authorization choice for a plugin permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionGrant {
    /// Always reject.
    Deny,
    /// Allow one invocation, then fall back to deny.
    AllowOnce,
    /// Allow persistently (still subject to unbypassable DLP/SSRF/path guards).
    AllowAlways,
}

impl PermissionGrant {
    /// Database representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::AllowOnce => "allow_once",
            Self::AllowAlways => "allow_always",
        }
    }

    /// Parse from a database string.
    pub fn parse(raw: &str) -> Self {
        match raw {
            "allow_once" => Self::AllowOnce,
            "allow_always" => Self::AllowAlways,
            _ => Self::Deny,
        }
    }

    /// Localized Chinese label.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Deny => "拒绝",
            Self::AllowOnce => "仅本次",
            Self::AllowAlways => "始终允许",
        }
    }
}

/// Re-exported security level from `exd-core`.
pub type SecurityLevel = PluginSecurityLevel;

/// Kind of an editable field declared in a plugin's `settings_schema`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingFieldKind {
    /// Boolean toggle.
    Bool,
    /// Single-line text input.
    Text,
    /// Multi-line text editor (for example key=value snippet tables).
    Multiline,
}

/// Declarative setting field rendered by the plugin settings modal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingField {
    /// JSON key inside `config_json`.
    pub key: String,
    /// Display label.
    pub label: String,
    /// Helper description.
    #[serde(default)]
    pub description: String,
    /// Input control type.
    pub kind: SettingFieldKind,
    /// Default value serialized as JSON.
    pub default_value: serde_json::Value,
}

/// Parsed metadata header for a Lua or `.exdplugin` package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    /// Unique stable plugin identifier (ASCII slug).
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Semantic version string.
    pub version: String,
    /// Plugin author handle or display name.
    pub author: String,
    /// Short summary shown in the catalog card.
    pub description: String,
    /// Requested host capability permissions.
    #[serde(default)]
    pub requested_permissions: Vec<Permission>,
    /// Explicitly declared HTTPS domains allowed when `Permission::Network` is granted.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// Declarative configuration schema rendered in the UI.
    #[serde(default)]
    pub settings_schema: Vec<SettingField>,
}

/// Severity of a `PluginGuard` static analysis finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardSeverity {
    /// Informational note.
    Info,
    /// Elevated risk requiring review.
    Warning,
    /// High risk indicator.
    High,
    /// Critical threat causing immediate block.
    Critical,
}

/// Overall pre-install static analysis decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardVerdict {
    /// Clean or low-risk source.
    Allow,
    /// Suspicious indicators; requires explicit review.
    Warn,
    /// Malicious or sandbox-escape indicators; rejected under default policy.
    Block,
}

/// One static analysis rule hit reported by `PluginGuard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardFinding {
    /// Rule identifier aligned with `exd_plugin_guard.cpp`.
    pub rule: String,
    /// Finding severity.
    pub severity: GuardSeverity,
    /// Short technical explanation.
    pub detail: String,
    /// 1-based line number in the plugin source, when applicable.
    pub line: usize,
}

/// Structured pre-install review report generated by `PluginGuard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardReport {
    /// Final static verdict.
    pub verdict: GuardVerdict,
    /// Safety score from 0 (most dangerous) to 100 (clean).
    pub score: u8,
    /// Matched findings ordered by appearance.
    pub findings: Vec<GuardFinding>,
    /// SHA-256 hex digest of the inspected source.
    pub sha256: String,
}

/// Input context for `on_input_transform`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputContext {
    /// Active chat identifier.
    pub chat_id: i64,
    /// Current composer text.
    pub text: String,
}

/// Result of `on_input_transform` across enabled plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputTransformResult {
    /// Potentially transformed composer text.
    pub text: String,
    /// Plugin that applied the last modification, if any.
    pub modified_by: Option<String>,
}

/// Input context for `on_before_send`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeforeSendContext {
    /// Target chat identifier.
    pub chat_id: i64,
    /// Message text about to be sent.
    pub text: String,
    /// Optional message ID being replied to.
    pub reply_to: Option<i64>,
}

/// Action decided by `on_before_send`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeforeSendAction {
    /// Send the original text unchanged.
    Allow,
    /// Send modified text.
    Modify {
        /// Replacement message text.
        text: String,
        /// Plugin identifier that modified the text.
        plugin_id: String,
    },
    /// Cancel sending with a short reason.
    Cancel {
        /// User-facing cancellation notice.
        reason: String,
        /// Plugin identifier that cancelled sending.
        plugin_id: String,
    },
}

/// Input context for `on_message_decorate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageContext {
    /// Conversation identifier.
    pub chat_id: i64,
    /// Message identifier.
    pub message_id: i64,
    /// Text or caption of the message.
    pub text: String,
    /// Whether the message is outgoing.
    pub is_outgoing: bool,
}

/// Lightweight badge attached to a rendered message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageDecoration {
    /// Plugin that produced this badge.
    pub plugin_id: String,
    /// Short badge label (for example `18 字`).
    pub badge: String,
}

/// Input context for `on_command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandContext {
    /// Target chat identifier.
    pub chat_id: i64,
    /// Command name without leading slash.
    pub command: String,
    /// Remainder of the line after the command.
    pub args: String,
    /// Raw full input text.
    pub raw: String,
}

/// Outcome of `on_command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    /// No plugin handled this command.
    Unhandled,
    /// Replace the outgoing message text with the returned text.
    ReplaceText {
        /// Replacement message text.
        text: String,
        /// Plugin identifier that handled the command.
        plugin_id: String,
    },
    /// Handled locally with a status message without sending a chat message.
    Notice {
        /// Short status notice.
        message: String,
        /// Plugin identifier that handled the command.
        plugin_id: String,
    },
}

/// Context menu action offered by a plugin for a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuAction {
    /// Owning plugin identifier.
    pub plugin_id: String,
    /// Plugin-local action identifier.
    pub action_id: String,
    /// Display label in the context menu.
    pub title: String,
}

/// Result of invoking a plugin context menu action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuActionResult {
    /// Owning plugin identifier.
    pub plugin_id: String,
    /// User-facing summary message.
    pub notice: String,
}

/// Complete UI snapshot of one installed plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSnapshot {
    /// Parsed plugin manifest.
    pub manifest: PluginManifest,
    /// Built-in or local origin.
    pub source: PluginSource,
    /// Whether the plugin is currently active.
    pub enabled: bool,
    /// Whether the plugin is pinned.
    pub pinned: bool,
    /// Total runtime errors recorded.
    pub error_count: u64,
    /// Latest error summary, if any.
    pub last_error: Option<String>,
    /// Current settings map.
    pub config: BTreeMap<String, serde_json::Value>,
    /// Current per-permission grant decisions.
    pub permissions: BTreeMap<Permission, PermissionGrant>,
    /// Persisted decisions for individual authorized origins and directories.
    pub scoped_permissions: Vec<ScopedPermission>,
    /// Pre-install static analysis report.
    pub guard: GuardReport,
    /// Plaintext Lua source for inspection in the UI.
    pub source_code: String,
}

/// Explicit scoped authorization shown in the plugin permission details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedPermission {
    /// Host capability being authorized.
    pub permission: Permission,
    /// Exact origin or directory, empty for unscoped capabilities.
    pub scope: String,
    /// Current user decision for this scope.
    pub grant: PermissionGrant,
}

/// Pre-install preview shown in the consent dialog before importing a local plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPreview {
    /// Parsed manifest.
    pub manifest: PluginManifest,
    /// Static analysis report.
    pub guard: GuardReport,
    /// Extracted Lua source code.
    pub source_code: String,
    /// Original file name, if imported from disk.
    pub file_name: String,
}
