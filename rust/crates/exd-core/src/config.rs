//! Versioned configuration. Only portable settings enter a preset.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use thiserror::Error;

#[derive(Debug, Error)]
/// Configuration storage and validation errors.
pub enum ConfigError {
    /// File system error.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Invalid JSON or field type.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// Do not overwrite data written by a newer client.
    #[error("unsupported schema version {0}")]
    Version(u32),
    /// Out-of-range limits or invalid name.
    #[error("invalid settings")]
    Invalid,
}

/// Privacy defaults follow the migrated ghost_* and ayu_keep_deleted flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Privacy {
    /// Hide the phone number in the UI.
    pub hide_phone: bool,
    /// Show native IDs on the profile and chat information surfaces.
    pub show_ids: bool,
    /// Enable the AyuGram ghost, deletion, edit and view-once policies.
    pub ayu_features: bool,
    /// Dim messages retained after deletion.
    pub translucent_deleted: bool,
    /// Apply presentation masking to account and chat metadata.
    pub streamer_mode: bool,
    /// Retain deleted messages locally.
    pub keep_deleted: bool,
    /// Retain previous message versions.
    pub edit_history: bool,
    /// Enable the selected ghost actions without discarding their settings.
    pub ghost_enabled: bool,
    /// Suppress message reads.
    pub ghost_read: bool,
    /// Suppress story reads.
    pub ghost_stories: bool,
    /// Suppress online status.
    pub ghost_online: bool,
    /// Suppress composing actions.
    pub ghost_typing: bool,
    /// Restore offline status after sending.
    pub ghost_offline: bool,
    /// Enable keyword monitoring.
    pub keyword_radar: bool,
    /// Save incoming view-once media.
    pub save_ttl: bool,
    /// Warn on sensitive paste.
    pub paste_guard: bool,
    /// Fold runs of repeated messages in groups.
    pub collapse_flood: bool,
    /// Suppress lists of sponsored messages and proxy promotions.
    pub block_ads: bool,
}
impl Default for Privacy {
    fn default() -> Self {
        Self {
            hide_phone: true,
            show_ids: true,
            ayu_features: true,
            translucent_deleted: true,
            streamer_mode: false,
            keep_deleted: false,
            edit_history: true,
            ghost_enabled: true,
            ghost_read: false,
            ghost_stories: false,
            ghost_online: false,
            ghost_typing: false,
            ghost_offline: false,
            keyword_radar: false,
            save_ttl: false,
            paste_guard: true,
            collapse_flood: false,
            block_ads: true,
        }
    }
}

impl Privacy {
    /// Apply the AyuGram master switch without overwriting individual choices.
    pub fn effective(mut self) -> Self {
        if !self.ayu_features || !self.ghost_enabled {
            self.ghost_read = false;
            self.ghost_typing = false;
            self.ghost_stories = false;
            self.ghost_online = false;
            self.ghost_offline = false;
        }
        if !self.ayu_features {
            self.keep_deleted = false;
            self.edit_history = false;
            self.save_ttl = false;
        }
        self
    }

    /// Count the five configured ghost-mode actions.
    pub fn ghost_count(&self) -> usize {
        [
            self.ghost_read,
            self.ghost_typing,
            self.ghost_stories,
            self.ghost_online,
            self.ghost_offline,
        ]
        .into_iter()
        .filter(|enabled| *enabled)
        .count()
    }

    /// Whether the current selection applies to outbound ghost actions.
    pub fn ghost_active(&self) -> bool {
        self.ayu_features && self.ghost_enabled && self.ghost_count() > 0
    }
}

/// Visual options shared by the desktop views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// Material Design 3.
    pub md3: bool,
    /// Use the dark semantic color palette.
    pub dark: bool,
    /// Expressive styling.
    pub expressive: bool,
    /// Show the original exDesktop dashboard for an empty chat selection.
    pub home_screen: bool,
    /// Enable GPU glass panels.
    pub gpu_blur: bool,
    /// Animate scroll changes.
    pub smooth_scroll: bool,
    /// Avatar corner radius in logical pixels.
    pub avatar_radius: u8,
    /// Display side of chat stickers in logical pixels.
    pub sticker_size: u16,
    /// Message corner radius in logical pixels.
    pub bubble_radius: u8,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            md3: true,
            dark: true,
            expressive: true,
            home_screen: true,
            gpu_blur: false,
            smooth_scroll: true,
            avatar_radius: 28,
            sticker_size: 160,
            bubble_radius: 16,
        }
    }
}

/// Chat composer preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Messages {
    /// Start replies with a quoted excerpt from the original message.
    pub reply_with_quote: bool,
    /// Display the draft's character count.
    pub character_counter: bool,
}

impl Default for Messages {
    fn default() -> Self {
        Self {
            reply_with_quote: true,
            character_counter: false,
        }
    }
}

/// Protection level for the sandboxed plugin engine.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSecurityLevel {
    /// Default strictest mode: all sensitive capabilities require explicit grant.
    #[default]
    Maximum,
    /// Local text hooks run without repeated confirmation; sensitive capabilities require grant.
    Standard,
    /// Relaxed mode after explicit downgrade confirmation; sensitive data egress remains blocked.
    Optimal,
}

/// Portable plugin engine preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginsConfig {
    /// Master switch for the plugin engine.
    pub enabled: bool,
    /// Active protection tier.
    pub security_level: PluginSecurityLevel,
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            security_level: PluginSecurityLevel::Maximum,
        }
    }
}

/// Transport settings, deliberately separated from authentication material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    /// Enable the local proxy.
    pub enabled: bool,
    /// First port to try.
    pub port: u16,
    /// Warm connections per DC.
    pub pool_size: u8,
    /// Socket buffer hint in KiB, clamped to 4–4096 by the proxy.
    pub buffer_kib: u32,
    /// Direct routes keyed by DC.
    pub dc_ip: BTreeMap<i16, IpAddr>,
    /// Allow Cloudflare fallback.
    pub cf: bool,
    /// Relay suffix.
    pub cfproxy_domain: Option<String>,
    /// Worker endpoint.
    pub cfproxy_worker_domain: Option<String>,
    /// Optional Fake-TLS server name.
    pub fake_tls_domain: Option<String>,
}
impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: 1443,
            pool_size: 4,
            buffer_kib: 256,
            dc_ip: BTreeMap::new(),
            cf: true,
            cfproxy_domain: None,
            cfproxy_worker_domain: None,
            fake_tls_domain: None,
        }
    }
}

/// Fields eligible for sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Local privacy policy.
    pub privacy: Privacy,
    /// Theme and rendering.
    pub appearance: Appearance,
    /// Chat composer preferences.
    pub messages: Messages,
    /// Bounded image pool in MiB.
    pub media_cache_mib: u32,
    /// Network preferences.
    pub proxy: ProxyConfig,
    /// Plugin engine preferences.
    pub plugins: PluginsConfig,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            privacy: Privacy::default(),
            appearance: Appearance::default(),
            messages: Messages::default(),
            media_cache_mib: 64,
            proxy: ProxyConfig::default(),
            plugins: PluginsConfig::default(),
        }
    }
}
impl Settings {
    fn validate(&self) -> Result<(), ConfigError> {
        if self.proxy.pool_size > 64 || self.media_cache_mib == 0 || self.proxy.port == 0 {
            return Err(ConfigError::Invalid);
        }
        Ok(())
    }
}

/// Local-only values. Never part of a settings preset.
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credentials {
    /// Optional local API key.
    pub api_key: Option<String>,
    /// Hexadecimal local proxy secret.
    pub proxy_secret: Option<String>,
    /// Local Telegram application ID.
    pub telegram_api_id: Option<i32>,
    /// Local Telegram application API hash.
    pub telegram_api_hash: Option<String>,
}
impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credentials([redacted])")
    }
}

fn version() -> u32 {
    1
}
fn supported(v: u32) -> Result<(), ConfigError> {
    if v > version() {
        return Err(ConfigError::Version(v));
    }
    Ok(())
}

/// Local configuration including private credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// On-disk format.
    pub schema_version: u32,
    /// Shareable settings.
    pub settings: Settings,
    /// Host-only fields.
    pub credentials: Credentials,
    /// Optional host-local directory for saved media. Excluded from portable presets.
    pub save_folder: Option<PathBuf>,
}
impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: version(),
            settings: Settings::default(),
            credentials: Credentials::default(),
            save_folder: None,
        }
    }
}

fn replace(dir: &Path, file: &str, bytes: &[u8]) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(file)).map_err(|e| e.error)?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<AppConfig, ConfigError> {
    let mut value: AppConfig = serde_json::from_slice(bytes)?;
    supported(value.schema_version)?;
    value.validate()?;
    value.schema_version = version();
    Ok(value)
}
fn read(path: &Path) -> Result<Option<AppConfig>, ConfigError> {
    match fs::read(path) {
        Ok(bytes) => decode(&bytes).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
impl AppConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        if self
            .save_folder
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            return Err(ConfigError::Invalid);
        }
        self.settings.validate()
    }

    /// Recover from the previous valid generation. Only a fresh directory uses defaults.
    ///
    /// # Errors
    /// Fails on IO errors, future versions or corruption without a valid backup.
    pub fn load(dir: &Path) -> Result<Self, ConfigError> {
        match read(&dir.join("config.json")) {
            Ok(Some(config)) => Ok(config),
            Ok(None) => Ok(read(&dir.join("config.bak"))?.unwrap_or_default()),
            Err(err @ (ConfigError::Json(_) | ConfigError::Invalid)) => {
                read(&dir.join("config.bak"))?.ok_or(err)
            }
            Err(e) => Err(e),
        }
    }
    /// Sync and atomically replace each file, preserving a verified backup.
    ///
    /// # Errors
    /// Fails if the current generation is newer, validation fails or a file cannot be synced.
    pub fn save(&self, dir: &Path) -> Result<(), ConfigError> {
        supported(self.schema_version)?;
        self.validate()?;
        super::private_dir(dir)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        let previous = match read(&dir.join("config.json")) {
            Ok(Some(value)) => Some(value),
            Ok(None) | Err(ConfigError::Json(_) | ConfigError::Invalid) => {
                read(&dir.join("config.bak"))?
            }
            Err(e) => return Err(e),
        };
        let backup = previous
            .map(|c| serde_json::to_vec_pretty(&c))
            .transpose()?;
        replace(dir, "config.bak", backup.as_deref().unwrap_or(&bytes))?;
        replace(dir, "config.json", &bytes)?;
        Ok(())
    }
}

/// Portable preset. Applying one preserves all local credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsPreset {
    /// Preset format. Unversioned documents use defaults.
    #[serde(default = "version", alias = "v")]
    pub schema_version: u32,
    /// Display name.
    pub name: String,
    /// Portable values only.
    pub settings: Settings,
}
impl SettingsPreset {
    /// Capture an allowlisted subset of local configuration.
    pub fn capture(name: String, config: &AppConfig) -> Self {
        Self {
            schema_version: version(),
            name,
            settings: config.settings.clone(),
        }
    }
    fn validate(&self) -> Result<(), ConfigError> {
        supported(self.schema_version)?;
        if self.name.trim().is_empty() {
            return Err(ConfigError::Invalid);
        }
        self.settings.validate()
    }
    /// Export a portable JSON preset.
    ///
    /// # Errors
    /// Rejects invalid settings and unsupported versions.
    pub fn export(&self) -> Result<String, ConfigError> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }
    /// Read v0 or v1, dropping unknown private fields.
    ///
    /// # Errors
    /// Rejects malformed, invalid or future documents.
    pub fn import(json: &str) -> Result<Self, ConfigError> {
        let mut preset: Self = serde_json::from_str(json)?;
        preset.validate()?;
        preset.schema_version = version();
        Ok(preset)
    }
    /// Replace only the portable portion.
    ///
    /// # Errors
    /// Rejects unsupported versions or invalid settings.
    pub fn apply(&self, config: &mut AppConfig) -> Result<(), ConfigError> {
        self.validate()?;
        let plugins = config.settings.plugins.clone();
        config.settings.clone_from(&self.settings);
        config.settings.plugins = plugins;
        Ok(())
    }
}
