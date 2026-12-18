//! Serial plugin lifecycle, local hook dispatch and persistent, redacted audit records.
mod host_diagnostic;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use exd_core::PluginsConfig;
use exd_store::{PluginAuditEntry, PluginPermissionRecord, PluginRecord, Store};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::task::JoinSet;

use crate::{HOST_BODY_LIMIT, HostAdapter, HostContext, HostFailure, HostOutcome};

use crate::runtime::{HostRequest, LuaSandboxRuntime, PluginRuntime, RuntimeError, RuntimeResult};
use crate::{
    BUILTIN_PLUGINS, BeforeSendAction, BeforeSendContext, CommandContext, CommandOutcome,
    GuardError, GuardVerdict, InputContext, InputTransformResult, InstallPreview, MAX_PLUGIN_BYTES,
    MenuAction, MenuActionResult, MessageContext, MessageDecoration, Permission, PermissionGrant,
    PluginGuard, PluginManifest, PluginSnapshot, PluginSource, ScopedPermission, SettingFieldKind,
    inspect_egress, parse_plugin_package, source_sha256,
};

const MAX_PLUGINS: usize = 16;
const MAX_PENDING_HOST: usize = 16;
const MAX_HOOK_TEXT: usize = 16 * 1024;

/// Plugin lifecycle and persistence error. Runtime errors are sanitized before publication.
#[derive(Debug, Error)]
pub enum EngineError {
    /// SQLite operation failed.
    #[error(transparent)]
    Store(#[from] exd_store::Error),
    /// Invalid package or manifest.
    #[error(transparent)]
    Guard(#[from] GuardError),
    /// File import failed.
    #[error("无法读取插件文件")]
    Io(#[from] std::io::Error),
    /// Background import task failed.
    #[error("插件导入任务失败")]
    Join(#[from] tokio::task::JoinError),
    /// Invalid installation, configuration or permission scope.
    #[error("插件设置或安装请求无效")]
    Invalid,
    /// Static review rejected the installation.
    #[error("插件静态审查未通过")]
    Blocked,
    /// The requested plugin is not installed.
    #[error("未找到插件")]
    Missing,
    /// The database contains invalid plugin configuration.
    #[error("插件数据库内容无效")]
    Json(#[from] serde_json::Error),
}

type Result<T> = std::result::Result<T, EngineError>;

struct Installed {
    record: PluginRecord,
    snapshot: PluginSnapshot,
    grants: BTreeMap<(Permission, String), PermissionGrant>,
    runtime: Option<LuaSandboxRuntime>,
    run_version: u64,
}

impl Installed {
    fn refresh_permissions(&mut self) {
        self.snapshot.scoped_permissions = scoped_grants(&self.grants);
        for permission in &self.snapshot.manifest.requested_permissions {
            let mut decisions = self
                .grants
                .iter()
                .filter_map(|((kind, _), grant)| (kind == permission).then_some(*grant));
            let first = decisions.next().unwrap_or(PermissionGrant::Deny);
            let display = if decisions.all(|grant| grant == first) {
                first
            } else {
                PermissionGrant::Deny
            };
            self.snapshot.permissions.insert(*permission, display);
        }
    }
}

/// A serial plugin actor's engine. Owns individual Lua states and an isolated store.
pub struct PluginEngine {
    store: Store,
    root: PathBuf,
    config: PluginsConfig,
    plugins: BTreeMap<String, Installed>,
    notices: Vec<String>,
    adapter: Option<Arc<dyn HostAdapter>>,
    host_context: Option<HostContext>,
    host_tasks: JoinSet<HostCompletion>,
    pending_host: BTreeMap<u64, PendingHost>,
    next_host_ticket: u64,
}

struct PendingHost {
    context: HostContext,
    plugin: String,
    permission: Permission,
    scope: String,
}

impl Drop for PluginEngine {
    fn drop(&mut self) {
        for operation in self.pending_host.values() {
            operation.context.cancel_operation();
        }
    }
}

/// Finished external I/O awaiting serialized audit and Lua delivery.
pub struct HostCompletion {
    ticket: u64,
    context: HostContext,
    plugin: String,
    run_version: u64,
    action: &'static str,
    request_id: u64,
    outcome: HostOutcome,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn defaults(manifest: &PluginManifest) -> BTreeMap<String, Value> {
    manifest
        .settings_schema
        .iter()
        .map(|field| (field.key.clone(), field.default_value.clone()))
        .collect()
}

fn scoped_grants(
    grants: &BTreeMap<(Permission, String), PermissionGrant>,
) -> Vec<ScopedPermission> {
    grants
        .iter()
        .map(|((permission, scope), grant)| ScopedPermission {
            permission: *permission,
            scope: scope.clone(),
            grant: *grant,
        })
        .collect()
}

fn grant_records(
    id: &str,
    grants: &BTreeMap<(Permission, String), PermissionGrant>,
) -> Vec<PluginPermissionRecord> {
    let updated_at = now();
    grants
        .iter()
        .map(|((permission, scope), grant)| PluginPermissionRecord {
            plugin_id: id.into(),
            permission: permission.key().into(),
            scope: scope.clone(),
            decision: grant.as_str().into(),
            updated_at,
        })
        .collect()
}

fn permission_scopes(
    manifest: &PluginManifest,
    data_root: &Path,
    existing: &BTreeMap<(Permission, String), PermissionGrant>,
    decision: &ScopedPermission,
) -> Result<Vec<String>> {
    let ScopedPermission {
        permission,
        scope,
        grant,
    } = decision;
    if !manifest.requested_permissions.contains(permission) {
        return Err(EngineError::Invalid);
    }
    let scopes = match permission {
        Permission::Network
            if scope.is_empty()
                && *grant == PermissionGrant::Deny
                && manifest.allowed_domains.is_empty() =>
        {
            Vec::new()
        }
        Permission::Network => {
            let host = crate::validate_network_target(
                &format!("https://{scope}"),
                &manifest.allowed_domains,
            )
            .map_err(|_| EngineError::Invalid)?;
            if &host != scope {
                return Err(EngineError::Invalid);
            }
            vec![host]
        }
        Permission::Files if *grant != PermissionGrant::Deny => {
            let path = Path::new(scope);
            if !path.is_absolute() || !path.is_dir() {
                return Err(EngineError::Invalid);
            }
            let root = path.canonicalize()?;
            crate::validate_file_path(scope, std::slice::from_ref(&root), data_root)
                .map_err(|_| EngineError::Invalid)?;
            vec![root.to_str().ok_or(EngineError::Invalid)?.to_owned()]
        }
        Permission::Files if scope.is_empty() => existing
            .keys()
            .filter_map(|(kind, scope)| (kind == permission).then_some(scope.clone()))
            .collect(),
        Permission::Files if existing.contains_key(&(*permission, scope.clone())) => {
            vec![scope.clone()]
        }
        Permission::Files => return Err(EngineError::Invalid),
        _ if scope.is_empty() => vec![String::new()],
        _ => return Err(EngineError::Invalid),
    };
    Ok(scopes)
}

fn scoped_updates(
    manifest: &PluginManifest,
    data_root: &Path,
    existing: &BTreeMap<(Permission, String), PermissionGrant>,
    decisions: Vec<ScopedPermission>,
) -> Result<BTreeMap<(Permission, String), PermissionGrant>> {
    let mut updates = BTreeMap::new();
    for decision in decisions {
        for scope in permission_scopes(manifest, data_root, existing, &decision)? {
            if updates
                .insert((decision.permission, scope), decision.grant)
                .is_some()
            {
                return Err(EngineError::Invalid);
            }
        }
    }
    Ok(updates)
}

fn config_values(
    manifest: &PluginManifest,
    supplied: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Value>> {
    let mut result = defaults(manifest);
    for (key, value) in supplied {
        let field = manifest
            .settings_schema
            .iter()
            .find(|field| &field.key == key)
            .ok_or(EngineError::Invalid)?;
        let valid = match field.kind {
            SettingFieldKind::Bool => value.is_boolean(),
            SettingFieldKind::Text | SettingFieldKind::Multiline => value
                .as_str()
                .is_some_and(|text| text.len() <= MAX_HOOK_TEXT),
        };
        if !valid
            || value
                .as_str()
                .is_some_and(|text| !inspect_egress(text).is_empty())
        {
            return Err(EngineError::Invalid);
        }
        result.insert(key.clone(), value.clone());
    }
    Ok(result)
}

fn record(
    manifest: &PluginManifest,
    source: PluginSource,
    package: Option<String>,
    code: &str,
    enabled: bool,
    pinned: bool,
) -> Result<PluginRecord> {
    Ok(PluginRecord {
        plugin_id: manifest.id.clone(),
        source: source.as_str().into(),
        enabled,
        pinned,
        error_count: 0,
        last_error: None,
        config_json: serde_json::to_string(&defaults(manifest))?,
        source_code: package,
        sha256: source_sha256(code),
        installed_at: now(),
        updated_at: now(),
    })
}

impl PluginEngine {
    /// Restore plugins and install bundled, audited sources on first startup.
    pub async fn open(store: Store, root: PathBuf, config: PluginsConfig) -> Result<Self> {
        let mut engine = Self {
            store,
            root: root.canonicalize().unwrap_or(root),
            config,
            plugins: BTreeMap::new(),
            notices: Vec::new(),
            adapter: None,
            host_context: None,
            host_tasks: JoinSet::new(),
            pending_host: BTreeMap::new(),
            next_host_ticket: 0,
        };
        let mut records = engine.store.list_plugins().await?;
        for builtin in BUILTIN_PLUGINS {
            if !records.iter().any(|record| record.plugin_id == builtin.id) {
                let (manifest, code) = parse_plugin_package(builtin.source)?;
                let record = record(
                    &manifest,
                    PluginSource::Builtin,
                    None,
                    &code,
                    builtin.default_enabled,
                    builtin.default_pinned,
                )?;
                engine.store.upsert_plugin(record.clone()).await?;
                records.push(record);
            }
        }
        for record in records.into_iter().take(MAX_PLUGINS) {
            match engine.restore(record.clone()).await {
                Ok(()) => {}
                Err(error @ EngineError::Store(_)) => return Err(error),
                Err(_) => {
                    let mut rejected = record;
                    rejected.enabled = false;
                    rejected.last_error = Some("插件持久化状态无效".into());
                    rejected.updated_at = now();
                    engine.store.upsert_plugin(rejected).await?;
                    engine
                        .log("catalog", "restore", "blocked", "invalid_persisted_source")
                        .await?;
                }
            }
        }
        Ok(engine)
    }

    async fn restore(&mut self, mut record: PluginRecord) -> Result<()> {
        let source = PluginSource::parse(&record.source);
        let package = match source {
            PluginSource::Builtin => BUILTIN_PLUGINS
                .iter()
                .find(|builtin| builtin.id == record.plugin_id)
                .map(|builtin| builtin.source),
            PluginSource::Local => record.source_code.as_deref(),
        }
        .ok_or(EngineError::Invalid)?;
        let (manifest, code) = parse_plugin_package(package)?;
        let guard = PluginGuard::scan(&code);
        if manifest.id != record.plugin_id
            || guard.sha256 != record.sha256
            || guard.verdict == GuardVerdict::Block
        {
            self.log(&manifest.id, "restore", "blocked", "source_integrity")
                .await?;
            return Err(EngineError::Blocked);
        }
        let supplied: BTreeMap<String, Value> = serde_json::from_str(&record.config_json)?;
        let config = config_values(&manifest, &supplied)?;
        let mut grants = BTreeMap::new();
        for entry in self
            .store
            .list_plugin_permissions(Some(record.plugin_id.clone()))
            .await?
        {
            if let Some(permission) = Permission::parse(&entry.permission)
                && manifest.requested_permissions.contains(&permission)
            {
                let grant = PermissionGrant::parse(&entry.decision);
                grants.insert((permission, entry.scope), grant);
            }
        }
        let runtime = if record.enabled && self.config.enabled {
            match LuaSandboxRuntime::new(&code) {
                Ok(runtime) => Some(runtime),
                Err(_) => {
                    record.enabled = false;
                    record.error_count = record.error_count.saturating_add(1);
                    record.last_error = Some("插件加载失败".into());
                    self.store
                        .update_plugin_status(record.clone(), "load".into(), "error", "load_error")
                        .await?;
                    None
                }
            }
        } else {
            None
        };
        let snapshot = PluginSnapshot {
            manifest,
            source,
            enabled: record.enabled,
            pinned: record.pinned,
            error_count: record.error_count.max(0) as u64,
            last_error: record.last_error.clone(),
            config,
            permissions: BTreeMap::new(),
            scoped_permissions: Vec::new(),
            guard,
            source_code: code,
        };
        let mut installed = Installed {
            record,
            snapshot,
            grants,
            runtime,
            run_version: 0,
        };
        installed.refresh_permissions();
        self.plugins
            .insert(installed.record.plugin_id.clone(), installed);
        Ok(())
    }

    /// Return the current catalog snapshot in stable order.
    pub fn snapshots(&self) -> Vec<PluginSnapshot> {
        self.plugins
            .values()
            .map(|plugin| plugin.snapshot.clone())
            .collect()
    }

    /// Sum of plugin runtime failures, usable as a cheap catalog change signal.
    pub fn error_count(&self) -> u64 {
        self.plugins
            .values()
            .map(|p| p.snapshot.error_count)
            .fold(0u64, u64::saturating_add)
    }

    /// Drain locally approved status notices, each bounded and checked before publication.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// Apply the master switch and protection level chosen by the user.
    pub fn configure(&mut self, config: PluginsConfig) {
        if !config.enabled {
            for operation in self.pending_host.values() {
                operation.context.cancel_operation();
            }
            for plugin in self.plugins.values_mut() {
                plugin.runtime = None;
                plugin.run_version = plugin.run_version.wrapping_add(1);
            }
        }
        self.config = config;
    }

    async fn log(&self, id: &str, action: &str, decision: &str, summary: &str) -> Result<()> {
        self.store
            .append_plugin_audit(
                now(),
                id.into(),
                action.into(),
                decision.into(),
                summary.into(),
            )
            .await?;
        Ok(())
    }

    /// Query the latest redacted audit entries.
    pub async fn audit(&self) -> Result<Vec<PluginAuditEntry>> {
        self.audit_filtered(None, None).await
    }

    /// Query redacted audit entries by plugin and decision prefix.
    pub async fn audit_filtered(
        &self,
        plugin: Option<String>,
        decision: Option<String>,
    ) -> Result<Vec<PluginAuditEntry>> {
        Ok(self.store.list_plugin_audit(plugin, decision, 250).await?)
    }

    /// Update one plugin's enabled state and persist it.
    pub async fn set_enabled(&mut self, id: &str, value: bool) -> Result<()> {
        let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
        let mut record = plugin.record.clone();
        record.enabled = value;
        record.updated_at = now();
        self.store
            .update_plugin_status(
                record.clone(),
                "enable".into(),
                "allowed",
                if value { "enabled" } else { "disabled" },
            )
            .await?;
        plugin.record = record;
        plugin.snapshot.enabled = value;
        if !value {
            plugin.runtime = None;
            plugin.run_version = plugin.run_version.wrapping_add(1);
            self.cancel_plugin_host(id);
        }
        Ok(())
    }

    /// Update one plugin's pin state and persist it.
    pub async fn set_pinned(&mut self, id: &str, value: bool) -> Result<()> {
        let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
        let mut record = plugin.record.clone();
        record.pinned = value;
        record.updated_at = now();
        self.store.upsert_plugin(record.clone()).await?;
        plugin.record = record;
        plugin.snapshot.pinned = value;
        Ok(())
    }

    /// Validate and persist a plugin's declared settings.
    pub async fn update_settings(
        &mut self,
        id: &str,
        config: BTreeMap<String, Value>,
    ) -> Result<()> {
        let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
        let config = config_values(&plugin.snapshot.manifest, &config)?;
        let mut record = plugin.record.clone();
        record.config_json = serde_json::to_string(&config)?;
        record.updated_at = now();
        self.store.upsert_plugin(record.clone()).await?;
        plugin.record = record;
        plugin.snapshot.config = config;
        Ok(())
    }

    /// Store the user's decision for a declared capability and explicit scope.
    pub async fn set_permission(
        &mut self,
        id: &str,
        permission: Permission,
        scope: &str,
        grant: PermissionGrant,
    ) -> Result<()> {
        self.set_permissions(
            id,
            vec![ScopedPermission {
                permission,
                scope: scope.into(),
                grant,
            }],
        )
        .await
    }

    /// Validate and save a group of scoped permission decisions atomically.
    pub async fn set_permissions(
        &mut self,
        id: &str,
        decisions: Vec<ScopedPermission>,
    ) -> Result<()> {
        let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
        let updates = scoped_updates(
            &plugin.snapshot.manifest,
            &self.root,
            &plugin.grants,
            decisions,
        )?;
        self.store
            .update_plugin_permissions(grant_records(id, &updates))
            .await?;
        for operation in self
            .pending_host
            .values()
            .filter(|operation| operation.plugin == id)
        {
            if updates.get(&(operation.permission, operation.scope.clone()))
                == Some(&PermissionGrant::Deny)
            {
                operation.context.cancel_operation();
            }
        }
        plugin.grants.extend(updates);
        plugin.refresh_permissions();
        Ok(())
    }

    /// Read and scan a bounded local package before displaying the install consent dialog.
    pub async fn preview_install(&self, path: &Path) -> Result<InstallPreview> {
        let path = path.to_owned();
        if !path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("lua") || ext.eq_ignore_ascii_case("exdplugin")
        }) {
            return Err(EngineError::Invalid);
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(EngineError::Invalid)?
            .to_owned();
        let raw = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
            let mut raw = String::new();
            std::fs::File::open(path)?
                .take((MAX_PLUGIN_BYTES + 1) as u64)
                .read_to_string(&mut raw)?;
            Ok(raw)
        })
        .await??;
        let (manifest, source_code) = parse_plugin_package(&raw)?;
        let guard = PluginGuard::scan(&source_code);
        Ok(InstallPreview {
            manifest,
            guard,
            source_code,
            file_name,
        })
    }

    /// Install the exact reviewed source after explicit user confirmation.
    pub async fn install(
        &mut self,
        preview: InstallPreview,
        decisions: Vec<ScopedPermission>,
    ) -> Result<()> {
        let package = serde_json::to_string(
            &json!({"manifest":preview.manifest,"code":preview.source_code}),
        )?;
        let (manifest, code) = parse_plugin_package(&package)?;
        let guard = PluginGuard::scan(&code);
        if guard.verdict == GuardVerdict::Block || guard != preview.guard {
            self.log(&manifest.id, "install", "blocked", "static_guard")
                .await?;
            return Err(EngineError::Blocked);
        }
        if self.plugins.contains_key(&manifest.id)
            || self.plugins.len() >= MAX_PLUGINS
            || BUILTIN_PLUGINS.iter().any(|item| item.id == manifest.id)
        {
            return Err(EngineError::Invalid);
        }
        let grants = scoped_updates(&manifest, &self.root, &BTreeMap::new(), decisions)?;
        let runtime = match LuaSandboxRuntime::new(&code) {
            Ok(runtime) => self.config.enabled.then_some(runtime),
            Err(_) => {
                self.log(&manifest.id, "install", "blocked", "load_error")
                    .await?;
                return Err(EngineError::Blocked);
            }
        };
        let record = record(
            &manifest,
            PluginSource::Local,
            Some(package),
            &code,
            true,
            false,
        )?;
        let id = manifest.id.clone();
        let snapshot = PluginSnapshot {
            config: defaults(&manifest),
            manifest,
            source: PluginSource::Local,
            enabled: true,
            pinned: false,
            error_count: 0,
            last_error: None,
            permissions: BTreeMap::new(),
            scoped_permissions: Vec::new(),
            guard,
            source_code: code,
        };
        let mut installed = Installed {
            record,
            snapshot,
            runtime,
            run_version: 0,
            grants,
        };
        installed.refresh_permissions();
        self.store
            .install_plugin(
                installed.record.clone(),
                grant_records(&id, &installed.grants),
            )
            .await?;
        self.plugins.insert(id, installed);
        Ok(())
    }

    fn active_ids(&self) -> Vec<String> {
        if !self.config.enabled {
            return Vec::new();
        }
        self.plugins
            .iter()
            .filter(|(_, plugin)| plugin.snapshot.enabled)
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn cancel_plugin_host(&self, plugin: &str) {
        for operation in self
            .pending_host
            .values()
            .filter(|operation| operation.plugin == plugin)
        {
            operation.context.cancel_operation();
        }
    }

    async fn runtime_error(&mut self, id: &str, hook: &str, summary: &'static str) -> Result<()> {
        self.cancel_plugin_host(id);
        let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
        plugin.runtime = None;
        plugin.run_version = plugin.run_version.wrapping_add(1);
        plugin.record.error_count = plugin.record.error_count.saturating_add(1);
        plugin.record.last_error = Some(summary.into());
        plugin.record.enabled = false;
        plugin.record.updated_at = now();
        plugin.snapshot.enabled = false;
        plugin.snapshot.error_count = plugin.record.error_count as u64;
        plugin.snapshot.last_error = plugin.record.last_error.clone();
        self.store
            .update_plugin_status(plugin.record.clone(), hook.into(), "error", summary)
            .await?;
        Ok(())
    }

    async fn invoke(&mut self, id: &str, hook: &str, ctx: &Value) -> Result<Value> {
        let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
        if !self.config.enabled || !plugin.snapshot.enabled {
            return Ok(Value::Null);
        }
        if plugin.runtime.is_none() {
            match LuaSandboxRuntime::new(&plugin.snapshot.source_code) {
                Ok(runtime) => plugin.runtime = Some(runtime),
                Err(_) => {
                    self.runtime_error(id, hook, "load_error").await?;
                    return Ok(Value::Null);
                }
            }
        }
        let Some(runtime) = &mut plugin.runtime else {
            return Ok(Value::Null);
        };
        let result = runtime.invoke(hook, ctx, &plugin.snapshot.config);
        self.finish_invocation(id, hook, result).await
    }

    async fn finish_invocation(
        &mut self,
        id: &str,
        hook: &str,
        result: std::result::Result<RuntimeResult, RuntimeError>,
    ) -> Result<Value> {
        match result {
            Ok(result) => {
                for request in result.requests {
                    self.host_request(id, hook, &request).await?;
                }
                Ok(result.value)
            }
            Err(error) => {
                self.runtime_error(id, hook, error.audit_tag()).await?;
                Ok(Value::Null)
            }
        }
    }

    async fn host_request(&mut self, id: &str, hook: &str, request: &HostRequest) -> Result<()> {
        let plugin = self.plugins.get(id).ok_or(EngineError::Missing)?;
        let permission = request.permission;
        let action = permission.key();
        if (permission != Permission::Files && !inspect_egress(&request.target).is_empty())
            || request
                .payload
                .iter()
                .any(|value| !inspect_egress(value).is_empty())
            || !inspect_egress(&request.payload.concat()).is_empty()
        {
            return self
                .log(id, action, "blocked_secret", "payload_redacted")
                .await;
        }
        let mut file = None;
        let scope = match permission {
            Permission::Network => match crate::validate_network_target(
                &request.target,
                &plugin.snapshot.manifest.allowed_domains,
            ) {
                Ok(host) => host,
                Err(
                    crate::NetworkReject::SsrfBlocked(_)
                    | crate::NetworkReject::UnsupportedScheme(_),
                ) => return self.log(id, action, "blocked", "network_destination").await,
                Err(_) => return self.log(id, action, "denied", "network_not_declared").await,
            },
            Permission::Files => {
                let scopes = plugin
                    .grants
                    .keys()
                    .filter_map(|(kind, scope)| (*kind == permission).then_some(scope.as_str()));
                match crate::dlp::scoped_file_target(&request.target, scopes, &self.root) {
                    Ok((root, relative)) => {
                        file = Some(relative);
                        root.to_owned()
                    }
                    Err(_) => return self.log(id, action, "blocked", "file_boundary").await,
                }
            }
            Permission::OpenLink => {
                let Ok(url) = url::Url::parse(&request.target) else {
                    return self.log(id, action, "blocked", "link_destination").await;
                };
                let domains = url
                    .host_str()
                    .map(|host| vec![host.to_owned()])
                    .unwrap_or_default();
                if crate::validate_network_target(&request.target, &domains).is_err() {
                    return self.log(id, action, "blocked", "link_destination").await;
                }
                String::new()
            }
            _ => String::new(),
        };
        if !inspect_egress(&request.target).is_empty() {
            return self
                .log(id, action, "blocked_secret", "payload_redacted")
                .await;
        }
        let grant = plugin
            .grants
            .get(&(permission, scope.clone()))
            .copied()
            .unwrap_or_else(|| {
                if !permission.is_sensitive()
                    && self.config.security_level != crate::SecurityLevel::Maximum
                {
                    PermissionGrant::AllowAlways
                } else {
                    PermissionGrant::Deny
                }
            });
        if !plugin
            .snapshot
            .manifest
            .requested_permissions
            .contains(&permission)
            || grant == PermissionGrant::Deny
        {
            return self.log(id, action, "denied", "permission_required").await;
        }
        if permission == Permission::Notifications {
            if !matches!(
                hook,
                "on_before_send" | "on_command" | "on_message_menu_click"
            ) || request.target.len() > 256
                || request.payload.len() > 1
                || request.payload.first().is_some_and(|text| text.len() > 256)
                || self.notices.len() >= 8
            {
                return self.log(id, action, "denied", "notification_context").await;
            }
            let notice = if let Some(body) = request.payload.first() {
                format!("{} · {}", request.target, body)
            } else {
                request.target.clone()
            };
            if !inspect_egress(&notice).is_empty() {
                return self
                    .log(id, action, "blocked_secret", "payload_redacted")
                    .await;
            }
            if grant == PermissionGrant::AllowOnce {
                let consumed = self
                    .store
                    .consume_notification_grant(id.into(), now())
                    .await?;
                let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
                plugin
                    .grants
                    .insert((permission, scope), PermissionGrant::Deny);
                plugin.refresh_permissions();
                if !consumed {
                    return self.log(id, action, "denied", "permission_required").await;
                }
            } else {
                self.log(id, action, "allowed", "local_notice").await?;
            }
            self.notices.push(format!("插件 {id} · {notice}"));
            return Ok(());
        }
        let Some(context) = self.host_context.clone().filter(HostContext::is_current) else {
            return self.log(id, action, "denied", "stale_context").await;
        };
        if !matches!(
            hook,
            "on_before_send" | "on_command" | "on_message_menu_click"
        ) || self.host_tasks.len() >= MAX_PENDING_HOST
        {
            return self
                .log(id, action, "denied", "host_context_or_capacity")
                .await;
        }
        let Some(adapter) = self.adapter.clone() else {
            return self.log(id, action, "denied", "no_host_context").await;
        };
        let operation = match crate::host::action(request, &scope, file, &self.root, &context) {
            Ok(operation) => operation,
            Err(error) => {
                let (decision, summary) = error.audit();
                return self.log(id, action, decision, summary).await;
            }
        };
        let run_version = plugin.run_version;
        if grant == PermissionGrant::AllowOnce {
            let claimed = self
                .store
                .reserve_plugin_grant(id.into(), action.into(), scope.clone(), now())
                .await?;
            let plugin = self.plugins.get_mut(id).ok_or(EngineError::Missing)?;
            plugin
                .grants
                .insert((permission, scope.clone()), PermissionGrant::Deny);
            plugin.refresh_permissions();
            if !claimed {
                return self.log(id, action, "denied", "permission_required").await;
            }
        } else {
            self.log(id, action, "pending", "host_dispatched").await?;
        }
        self.next_host_ticket = self.next_host_ticket.wrapping_add(1);
        let ticket = self.next_host_ticket;
        let context = context.for_operation();
        let plugin = id.to_owned();
        let request_id = request.request_id;
        self.pending_host.insert(
            ticket,
            PendingHost {
                context: context.clone(),
                plugin: plugin.clone(),
                permission,
                scope,
            },
        );
        self.host_tasks.spawn(async move {
            let outcome = if context.is_current() {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    adapter.execute(context.clone(), operation),
                )
                .await
                .unwrap_or_else(|_| {
                    context.cancel_operation();
                    Err(HostFailure::Limit)
                })
            } else {
                Err(HostFailure::StaleContext)
            };
            HostCompletion {
                ticket,
                context,
                plugin,
                run_version,
                action,
                request_id,
                outcome,
            }
        });
        Ok(())
    }

    /// Install the asynchronous adapter for this desktop or isolated fixture.
    pub fn set_host_adapter(&mut self, adapter: Arc<dyn HostAdapter>) {
        self.adapter = Some(adapter);
    }

    /// Bind externally capable requests generated by the next user-driven hook.
    pub fn set_host_context(&mut self, context: Option<HostContext>) {
        self.host_context = context;
    }

    /// Wait for one external operation without holding Lua state.
    pub async fn next_host_completion(&mut self) -> Option<HostCompletion> {
        if self.host_tasks.is_empty() {
            return std::future::pending().await;
        }
        self.host_tasks
            .join_next()
            .await
            .and_then(std::result::Result::ok)
    }

    /// Redact, audit and, when the initiating context remains active, deliver the result.
    pub async fn finish_host_completion(&mut self, completion: HostCompletion) -> Result<()> {
        let HostCompletion {
            ticket,
            context,
            plugin,
            run_version,
            action,
            request_id,
            mut outcome,
        } = completion;
        self.pending_host.remove(&ticket);
        if let Ok(Some(body)) = &outcome {
            if body.len() > HOST_BODY_LIMIT {
                outcome = Err(HostFailure::Limit);
            } else if !inspect_egress(body).is_empty() {
                outcome = Err(HostFailure::Secret);
            }
        }
        let (decision, summary) = match &outcome {
            Ok(_) => ("allowed", "host_completed"),
            Err(error) => error.audit(),
        };
        self.log(&plugin, action, decision, summary).await?;
        let active = context.is_current()
            || (matches!(outcome, Err(HostFailure::Limit)) && context.session_is_current());
        if !active || !self.config.enabled {
            return Ok(());
        }
        let Some(installed) = self.plugins.get_mut(&plugin) else {
            return Ok(());
        };
        if !installed.snapshot.enabled || installed.run_version != run_version {
            return Ok(());
        }
        let Some(runtime) = installed.runtime.as_mut() else {
            return Ok(());
        };
        let data = match outcome {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(_) => json!({"ok":false,"status":summary}),
        };
        let value = json!({"request_id":request_id,"outcome":data});
        if let Err(error) = runtime.invoke("on_host_result", &value, &installed.snapshot.config) {
            self.runtime_error(&plugin, "on_host_result", error.audit_tag())
                .await?;
        }
        Ok(())
    }

    async fn safe_text(&self, id: &str, hook: &str, value: &str, limit: usize) -> Result<bool> {
        if value.len() > limit || !inspect_egress(value).is_empty() {
            self.log(id, hook, "blocked_secret", "output_redacted")
                .await?;
            return Ok(false);
        }
        Ok(true)
    }

    /// Run the registered pure-text input transforms in stable plugin order.
    pub async fn input_transform(&mut self, ctx: &InputContext) -> Result<InputTransformResult> {
        let mut result = InputTransformResult {
            text: ctx.text.clone(),
            modified_by: None,
        };
        if ctx.text.len() > MAX_HOOK_TEXT || !inspect_egress(&ctx.text).is_empty() {
            return Ok(result);
        }
        for id in self.active_ids() {
            let value = self
                .invoke(
                    &id,
                    "on_input_transform",
                    &json!({"chat_id":ctx.chat_id,"text":result.text}),
                )
                .await?;
            if let Some(text) = value.get("text").and_then(Value::as_str)
                && text != result.text
                && self
                    .safe_text(&id, "on_input_transform", text, MAX_HOOK_TEXT)
                    .await?
            {
                result.text = text.into();
                result.modified_by = Some(id);
            }
        }
        Ok(result)
    }

    /// Apply the before-send hook chain without initiating a send itself.
    pub async fn before_send(&mut self, ctx: &BeforeSendContext) -> Result<BeforeSendAction> {
        if ctx.text.len() > MAX_HOOK_TEXT || !inspect_egress(&ctx.text).is_empty() {
            return Ok(BeforeSendAction::Allow);
        }
        let mut text = ctx.text.clone();
        let mut modified_by = None;
        for id in self.active_ids() {
            let value = self
                .invoke(
                    &id,
                    "on_before_send",
                    &json!({"chat_id":ctx.chat_id,"text":text,"reply_to":ctx.reply_to}),
                )
                .await?;
            match value.get("action").and_then(Value::as_str) {
                Some("cancel") => {
                    return Ok(BeforeSendAction::Cancel {
                        reason: "插件取消了发送".into(),
                        plugin_id: id,
                    });
                }
                Some("modify") => {
                    if let Some(replacement) = value.get("text").and_then(Value::as_str)
                        && replacement != text
                        && self
                            .safe_text(&id, "on_before_send", replacement, MAX_HOOK_TEXT)
                            .await?
                    {
                        text = replacement.into();
                        modified_by = Some(id);
                        self.log(
                            modified_by.as_deref().unwrap_or_default(),
                            "on_before_send",
                            "allowed",
                            "text_transformed",
                        )
                        .await?;
                    }
                }
                _ => {}
            }
        }
        Ok(modified_by.map_or(BeforeSendAction::Allow, |plugin_id| {
            BeforeSendAction::Modify { text, plugin_id }
        }))
    }

    /// Dispatch a user-entered slash command.
    pub async fn command(&mut self, ctx: &CommandContext) -> Result<CommandOutcome> {
        if ctx.raw.len() > MAX_HOOK_TEXT
            || !inspect_egress(&ctx.raw).is_empty()
            || !inspect_egress(&ctx.args).is_empty()
        {
            return Ok(CommandOutcome::Unhandled);
        }
        for id in self.active_ids() {
            let value = self.invoke(&id, "on_command", &json!({"chat_id":ctx.chat_id,"command":ctx.command,"args":ctx.args,"raw":ctx.raw})).await?;
            let (key, limit) = match value.get("action").and_then(Value::as_str) {
                Some("replace") => ("text", MAX_HOOK_TEXT),
                Some("notice") => ("message", 512),
                _ => continue,
            };
            if let Some(text) = value.get(key).and_then(Value::as_str)
                && self.safe_text(&id, "on_command", text, limit).await?
            {
                self.log(&id, "on_command", "allowed", "command_handled")
                    .await?;
                return Ok(if key == "text" {
                    CommandOutcome::ReplaceText {
                        text: text.into(),
                        plugin_id: id,
                    }
                } else {
                    CommandOutcome::Notice {
                        message: text.into(),
                        plugin_id: id,
                    }
                });
            }
        }
        Ok(CommandOutcome::Unhandled)
    }

    fn message_value(ctx: &MessageContext) -> Value {
        json!({"chat_id":ctx.chat_id,"message_id":ctx.message_id,"text":ctx.text,"is_outgoing":ctx.is_outgoing})
    }

    /// Collect bounded text badges for one non-sensitive message.
    pub async fn decorate(&mut self, ctx: &MessageContext) -> Result<Vec<MessageDecoration>> {
        let mut badges = Vec::new();
        if ctx.text.len() > MAX_HOOK_TEXT || !inspect_egress(&ctx.text).is_empty() {
            return Ok(badges);
        }
        for id in self.active_ids() {
            let value = self
                .invoke(&id, "on_message_decorate", &Self::message_value(ctx))
                .await?;
            if let Some(badge) = value.get("badge").and_then(Value::as_str)
                && self
                    .safe_text(&id, "on_message_decorate", badge, 96)
                    .await?
            {
                badges.push(MessageDecoration {
                    plugin_id: id,
                    badge: badge.into(),
                });
            }
        }
        Ok(badges)
    }

    /// Collect plugin menu items for one message.
    pub async fn message_menu(&mut self, ctx: &MessageContext) -> Result<Vec<MenuAction>> {
        let mut actions = Vec::new();
        if ctx.text.len() > MAX_HOOK_TEXT || !inspect_egress(&ctx.text).is_empty() {
            return Ok(actions);
        }
        for id in self.active_ids() {
            let value = self
                .invoke(&id, "on_message_menu", &Self::message_value(ctx))
                .await?;
            if let Some(entries) = value.as_array() {
                for entry in entries.iter().take(8) {
                    if let (Some(action), Some(title)) = (
                        entry.get("id").and_then(Value::as_str),
                        entry.get("title").and_then(Value::as_str),
                    ) && self.safe_text(&id, "on_message_menu", action, 64).await?
                        && self.safe_text(&id, "on_message_menu", title, 128).await?
                    {
                        actions.push(MenuAction {
                            plugin_id: id.clone(),
                            action_id: action.into(),
                            title: title.into(),
                        });
                    }
                }
            }
        }
        Ok(actions)
    }

    /// Dispatch a previously presented local message-menu item.
    pub async fn menu_click(
        &mut self,
        ctx: &MessageContext,
        action: &MenuAction,
    ) -> Result<Option<MenuActionResult>> {
        if ctx.text.len() > MAX_HOOK_TEXT || !inspect_egress(&ctx.text).is_empty() {
            return Ok(None);
        }
        if !self.message_menu(ctx).await?.contains(action) {
            return Ok(None);
        }
        let mut context = Self::message_value(ctx);
        context["action_id"] = json!(action.action_id);
        let value = self
            .invoke(&action.plugin_id, "on_message_menu_click", &context)
            .await?;
        if let Some(notice) = value.get("notice").and_then(Value::as_str)
            && self
                .safe_text(&action.plugin_id, "on_message_menu_click", notice, 512)
                .await?
        {
            self.log(
                &action.plugin_id,
                "on_message_menu_click",
                "allowed",
                "menu_handled",
            )
            .await?;
            return Ok(Some(MenuActionResult {
                plugin_id: action.plugin_id.clone(),
                notice: notice.into(),
            }));
        }
        Ok(None)
    }
}

/// Exercise bundled hooks and the defensive policy using isolated synthetic local data.
/// No external services are contacted by this diagnostic.
pub async fn check_plugins() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(directory.path().join("diagnostic.sqlite3")).await?;
    let mut engine = PluginEngine::open(
        store.clone(),
        directory.path().to_owned(),
        PluginsConfig::default(),
    )
    .await?;
    if engine.snapshots().len() != 2 || !engine.snapshots().iter().all(|plugin| plugin.enabled) {
        return Err("bundled plugins failed to load".into());
    }
    let calculate = engine
        .before_send(&BeforeSendContext {
            chat_id: 1,
            text: "=12*(3+4)".into(),
            reply_to: None,
        })
        .await?;
    if !matches!(calculate, BeforeSendAction::Modify {text, ..} if text == "12*(3+4) = 84") {
        return Err("calculator hook failed".into());
    }
    let transform = engine
        .input_transform(&InputContext {
            chat_id: 1,
            text: "/shrug".into(),
        })
        .await?;
    if transform.text != "¯\\_(ツ)_/¯" {
        return Err("input transform failed".into());
    }
    let command = engine
        .command(&CommandContext {
            chat_id: 1,
            command: "calc".into(),
            args: "2+3".into(),
            raw: "/calc 2+3".into(),
        })
        .await?;
    if !matches!(command, CommandOutcome::ReplaceText {text,..} if text == "2+3 = 5") {
        return Err("command hook failed".into());
    }
    let ctx = MessageContext {
        chat_id: 1,
        message_id: 1,
        text: "本地测试".into(),
        is_outgoing: false,
    };
    let badges = engine.decorate(&ctx).await?;
    if !badges.iter().any(|badge| badge.badge == "4 字") {
        return Err("decoration hook failed".into());
    }
    let actions = engine.message_menu(&ctx).await?;
    let action = actions
        .iter()
        .find(|action| action.plugin_id == "word-calc")
        .ok_or("missing menu hook")?;
    if engine
        .menu_click(&ctx, action)
        .await?
        .is_none_or(|result| !result.notice.contains("4 字"))
    {
        return Err("menu action failed".into());
    }
    println!(
        "VERIFIED builtins: input_transform, before_send, command, message_decorate, message_menu"
    );
    engine
        .update_settings(
            "quick-snippets",
            BTreeMap::from([("snippets".into(), json!("/local=本地自定义短语"))]),
        )
        .await?;
    let custom = engine
        .before_send(&BeforeSendContext {
            chat_id: 1,
            text: "/local".into(),
            reply_to: None,
        })
        .await?;
    if !matches!(custom, BeforeSendAction::Modify { text, .. } if text == "本地自定义短语") {
        return Err("custom snippet did not reach Lua hook".into());
    }

    let source = "-- @id diagnostic-guard\n-- @name Static review diagnostic\n-- forbidden system interface: os.execute\nreturn nil";
    let (manifest, source_code) = parse_plugin_package(source)?;
    let report = PluginGuard::scan(&source_code);
    if report.verdict != GuardVerdict::Block {
        return Err("static guard failed".into());
    }
    let preview = InstallPreview {
        manifest,
        guard: report,
        source_code,
        file_name: "guard.lua".into(),
    };
    if !matches!(
        engine.install(preview, Vec::new()).await,
        Err(EngineError::Blocked)
    ) {
        return Err("guard did not block installation".into());
    }
    let mut runtime = LuaSandboxRuntime::new(
        "function check(ctx) return os == nil and io == nil and debug == nil and package == nil and load == nil end",
    )?;
    if runtime
        .invoke("check", &Value::Null, &BTreeMap::new())?
        .value
        != Value::Bool(true)
    {
        return Err("sandbox exposed restricted globals".into());
    }
    println!("VERIFIED static guard and restricted Lua globals");

    let source = "-- @id diagnostic-policy\n-- @name Policy diagnostic\n-- @permissions Network, Files, SendMessage, ClipboardWrite, OpenLink, Notifications\n-- @domains example.invalid\nfunction check(ctx) exd.request(ctx.permission, ctx.target, ctx.payload) end\nfunction on_command(ctx) exd.request('Notifications','本地状态') end";
    let (manifest, source_code) = parse_plugin_package(source)?;
    let preview = InstallPreview {
        manifest,
        guard: PluginGuard::scan(&source_code),
        source_code,
        file_name: "diagnostic.lua".into(),
    };
    engine.install(preview, Vec::new()).await?;
    let id = "diagnostic-policy";
    engine
        .set_permission(
            id,
            Permission::Notifications,
            "",
            PermissionGrant::AllowOnce,
        )
        .await?;
    engine.invoke(id, "on_command", &Value::Null).await?;
    if engine.take_notices().len() != 1 {
        return Err("authorized local notice failed".into());
    }
    engine.invoke(id, "on_command", &Value::Null).await?;
    if !engine.take_notices().is_empty() {
        return Err("allow-once notice was reused".into());
    }
    let grants = store.list_plugin_permissions(Some(id.into())).await?;
    if !grants
        .iter()
        .any(|grant| grant.permission == "Notifications" && grant.decision == "deny")
    {
        return Err("allow-once decision not persisted".into());
    }
    println!("VERIFIED AllowOnce local notice consumed and persisted");
    for (permission, target) in [
        (Permission::Files, "config.json"),
        (Permission::Files, "../sample.txt"),
        (Permission::Network, "https://example.invalid"),
        (Permission::Network, "https://localhost"),
    ] {
        engine
            .invoke(
                id,
                "check",
                &json!({"permission":permission.key(),"target":target}),
            )
            .await?;
    }
    engine
        .set_permission(
            id,
            Permission::Network,
            "example.invalid",
            PermissionGrant::AllowAlways,
        )
        .await?;
    let samples = [
        "session_key=synthetic-test-value",
        "phone: +1 202 555 0100",
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        "login code: 123456",
        "-----BEGIN PRIVATE KEY-----",
        "api_key: synthetic-key-not-real",
    ];
    for sample in samples {
        engine
            .invoke(
                id,
                "check",
                &json!({"permission":"Network","target":"https://example.invalid","payload":sample}),
            )
            .await?;
    }
    engine
        .set_permission(
            id,
            Permission::SendMessage,
            "",
            PermissionGrant::AllowAlways,
        )
        .await?;
    engine
        .set_permission(
            id,
            Permission::ClipboardWrite,
            "",
            PermissionGrant::AllowOnce,
        )
        .await?;
    engine
        .set_permission(id, Permission::OpenLink, "", PermissionGrant::AllowAlways)
        .await?;
    for (permission, target) in [
        (Permission::SendMessage, "local-diagnostic"),
        (Permission::ClipboardWrite, "clipboard"),
        (Permission::Files, "sample.txt"),
        (Permission::OpenLink, "https://example.invalid"),
    ] {
        engine
            .invoke(
                id,
                "check",
                &json!({"permission":permission.key(),"target":target,"payload":samples[0]}),
            )
            .await?;
    }
    let audits = engine.audit().await?;
    for (action, decision, summary, minimum) in [
        ("Files", "blocked", "file_boundary", 2),
        ("Network", "denied", "permission_required", 1),
        ("Network", "blocked", "network_destination", 1),
        (
            "Network",
            "blocked_secret",
            "payload_redacted",
            samples.len(),
        ),
        ("SendMessage", "blocked_secret", "payload_redacted", 1),
        ("ClipboardWrite", "blocked_secret", "payload_redacted", 1),
        ("Files", "blocked_secret", "payload_redacted", 1),
        ("OpenLink", "blocked_secret", "payload_redacted", 1),
    ] {
        let count = audits
            .iter()
            .filter(|entry| {
                entry.action == action
                    && entry.decision == decision
                    && entry.target_summary == summary
            })
            .count();
        if count < minimum {
            return Err(format!("missing diagnostic audit: {action} {summary}").into());
        }
        println!("VERIFIED host policy: {action} {decision} {summary} count={count}");
    }
    if audits.iter().any(|entry| {
        samples
            .iter()
            .any(|sample| entry.target_summary.contains(sample))
    }) {
        return Err("audit contains sensitive plaintext".into());
    }
    println!("VERIFIED SQLite audit payload redaction");

    for (name, script, expected) in [
        (
            "restricted-api",
            "function check(ctx) return os() end",
            RuntimeError::Script,
        ),
        (
            "instruction",
            "function check(ctx) while true do end end",
            RuntimeError::ExecutionLimit,
        ),
        (
            "memory",
            "function check(ctx) return string.rep('x', 9000000) end",
            RuntimeError::MemoryLimit,
        ),
    ] {
        let source = format!("-- @id diagnostic-{name}\n-- @name Quota diagnostic\n{script}");
        let (manifest, source_code) = parse_plugin_package(&source)?;
        let id = manifest.id.clone();
        let preview = InstallPreview {
            manifest,
            guard: PluginGuard::scan(&source_code),
            source_code,
            file_name: "quota.lua".into(),
        };
        engine.install(preview, Vec::new()).await?;
        engine.invoke(&id, "check", &Value::Null).await?;
        if engine
            .snapshots()
            .iter()
            .find(|plugin| plugin.manifest.id == id)
            .is_none_or(|plugin| {
                plugin.enabled
                    || plugin.error_count != 1
                    || plugin.last_error.as_deref() != Some(expected.audit_tag())
            })
        {
            return Err(format!("unexpected {name} quota decision").into());
        }
        if !engine
            .audit_filtered(Some(id.clone()), Some("error".into()))
            .await?
            .iter()
            .any(|entry| {
                entry.plugin_id == id
                    && entry.decision == "error"
                    && entry.target_summary == expected.audit_tag()
            })
        {
            return Err(format!("missing {name} quota audit").into());
        }
        println!("VERIFIED Lua {name} quota: {}", expected.audit_tag());
    }
    let host_audit = host_diagnostic::run(&mut engine, &store).await?;
    let complete_audit = engine.audit().await?;
    drop(engine);
    drop(store);
    let reopened = Store::open(directory.path().join("diagnostic.sqlite3")).await?;
    let persisted = reopened
        .list_plugin_audit(Some("diagnostic-authorized".into()), None, 250)
        .await?;
    if persisted != host_audit {
        return Err("authorized host audit rows changed after reopening".into());
    }
    println!(
        "VERIFIED authorized host outcomes and redacted audit persisted: {} records",
        persisted.len()
    );
    let all_persisted = reopened.list_plugin_audit(None, None, 250).await?;
    if all_persisted != complete_audit {
        return Err("policy and invocation audit changed after reopening".into());
    }
    if all_persisted.iter().any(|entry| {
        [
            &entry.plugin_id,
            &entry.action,
            &entry.decision,
            &entry.target_summary,
        ]
        .iter()
        .any(|field| samples.iter().any(|sample| field.contains(sample)))
    }) {
        return Err("persisted audit contains sensitive plaintext".into());
    }
    let mut engine = PluginEngine::open(
        reopened,
        directory.path().to_owned(),
        PluginsConfig::default(),
    )
    .await?;
    if engine
        .input_transform(&InputContext {
            chat_id: 1,
            text: "/local".into(),
        })
        .await?
        .text
        != "本地自定义短语"
    {
        return Err("custom snippet did not survive reopening".into());
    }
    println!("VERIFIED custom snippet persisted after reopen");
    println!("VERIFIED SQLite v3 audit persisted after reopen");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn invalid_scope_leaves_installation_and_permissions_unmodified()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().join("install.sqlite3")).await?;
        let mut engine = PluginEngine::open(
            store.clone(),
            directory.path().to_owned(),
            PluginsConfig::default(),
        )
        .await?;
        let package = directory.path().join("scope.LUA");
        std::fs::write(
            &package,
            "-- @id scoped-test\n-- @name Scoped test\n-- @permissions Notifications, Network\n-- @domains example.invalid\n",
        )?;
        let preview = engine.preview_install(&package).await?;
        let id = preview.manifest.id.clone();
        let notice = ScopedPermission {
            permission: Permission::Notifications,
            scope: String::new(),
            grant: PermissionGrant::AllowOnce,
        };
        let invalid = ScopedPermission {
            permission: Permission::Network,
            scope: "other.invalid".into(),
            grant: PermissionGrant::AllowAlways,
        };
        assert!(
            engine
                .install(preview.clone(), vec![notice.clone(), invalid.clone()])
                .await
                .is_err()
        );
        assert!(store.get_plugin(id.clone()).await?.is_none());
        assert!(
            store
                .list_plugin_permissions(Some(id.clone()))
                .await?
                .is_empty()
        );
        assert!(
            engine
                .audit_filtered(Some(id.clone()), None)
                .await?
                .is_empty()
        );
        assert!(engine.snapshots().iter().all(|item| item.manifest.id != id));

        engine.install(preview, vec![notice.clone()]).await?;
        let mut change = notice;
        change.grant = PermissionGrant::Deny;
        assert!(
            engine
                .set_permissions(&id, vec![change, invalid])
                .await
                .is_err()
        );
        let grants = store.list_plugin_permissions(Some(id.clone())).await?;
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].decision, "allow_once");
        assert_eq!(engine.audit_filtered(Some(id), None).await?.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn isolated_diagnostics() -> std::result::Result<(), Box<dyn std::error::Error>> {
        super::check_plugins().await
    }
}
