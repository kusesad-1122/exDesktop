use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use exd_core::PluginSecurityLevel;
use exd_plugins::{
    GuardVerdict, InstallPreview, MenuAction, MessageContext, MessageDecoration, Permission,
    PermissionGrant, PluginManifest, PluginSnapshot, PluginSource, ScopedPermission,
    SettingFieldKind,
};
use exd_proto::SendText;
use exd_store::PluginAuditEntry;
use iced::{Task, widget::text_editor};
use serde_json::Value;

use super::{Modal, Msg, State};
use crate::{
    FixtureScene, Mode,
    bridge::{PluginGrant, PluginRequest, PluginUpdate, Request},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginFilter {
    #[default]
    All,
    Enabled,
    Disabled,
    Errors,
    Pinned,
}

impl PluginFilter {
    pub fn matches(self, plugin: &PluginSnapshot) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => plugin.enabled,
            Self::Disabled => !plugin.enabled,
            Self::Errors => plugin.error_count != 0,
            Self::Pinned => plugin.pinned,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginSection {
    #[default]
    Catalog,
    Engine,
    Audit,
}

pub(crate) enum PluginPanel {
    Import,
    Review(u64, Arc<InstallPreview>),
    ConfirmLevel(PluginSecurityLevel),
    Source(String),
    Settings(String),
    Permissions(String),
}

#[derive(Clone)]
pub(crate) enum PluginMsg {
    Close,
    ClosePanel,
    Section(PluginSection),
    Filter(PluginFilter),
    SourceFilter(Option<PluginSource>),
    Search(String),
    TogglePinnedFirst,
    ToggleGrid,
    SetEnabled(String, bool),
    SetPinned(String, bool),
    EngineEnabled(bool),
    ChooseLevel(PluginSecurityLevel),
    ConfirmLevel,
    ShowSource(String),
    SourcePage(usize),
    ShowSettings(String),
    SettingValue(String, Value),
    SettingEdit(String, text_editor::Action),
    SaveSettings,
    ShowPermissions(String),
    ChangeGrant(usize, PermissionGrant),
    ChangeScope(usize, String),
    SavePermissions,
    ShowImport,
    ImportPath(String),
    Inspect,
    ConfirmInstall,
    AuditPlugin(Option<String>),
    AuditDecision(Option<String>),
    RefreshAudit,
    TransformInput(u64),
    MenuClick(i64, MenuAction),
}

pub(super) struct PendingSend {
    serial: u64,
    account: i64,
    draft: SendText,
}

pub(crate) struct PluginUi {
    pub open: bool,
    pub loaded: bool,
    pub section: PluginSection,
    pub panel: Option<PluginPanel>,
    pub catalog: Arc<Vec<PluginSnapshot>>,
    pub filter: PluginFilter,
    pub source_filter: Option<PluginSource>,
    pub search: String,
    pub pinned_first: bool,
    pub grid: bool,
    pub status: String,
    pub source_page: usize,
    pub import_path: String,
    pub inspecting: bool,
    pub installing: bool,
    pub grants: Vec<PluginGrant>,
    pub original_grants: Vec<PluginGrant>,
    pub settings_draft: BTreeMap<String, Value>,
    pub multiline: HashMap<String, text_editor::Content<crate::gpu::Renderer>>,
    pub audit: Arc<Vec<PluginAuditEntry>>,
    pub audit_plugin: Option<String>,
    pub audit_decision: Option<String>,
    pub audit_loaded: bool,
    pub decorations: HashMap<i64, Vec<MessageDecoration>>,
    pub menu: Arc<Vec<MenuAction>>,
    pub(super) pending_send: Option<PendingSend>,
    serial: u64,
    preview_serial: Option<u64>,
    audit_serial: Option<u64>,
    input_revision: u64,
    input_pending: Option<(u64, String)>,
    decoration_pending: Option<(u64, Vec<i64>)>,
    menu_pending: Option<u64>,
    menu_invoked: bool,
    history_sample_ready: bool,
}

impl PluginUi {
    pub(super) fn new(scene: FixtureScene) -> Self {
        Self {
            open: matches!(scene, FixtureScene::Plugins | FixtureScene::PluginAudit),
            section: if scene == FixtureScene::PluginAudit {
                PluginSection::Audit
            } else {
                PluginSection::Catalog
            },
            loaded: false,
            panel: None,
            catalog: Arc::default(),
            filter: PluginFilter::All,
            source_filter: None,
            search: String::new(),
            pinned_first: true,
            grid: true,
            status: String::new(),
            source_page: 0,
            import_path: String::new(),
            inspecting: false,
            installing: false,
            grants: Vec::new(),
            original_grants: Vec::new(),
            settings_draft: BTreeMap::new(),
            multiline: HashMap::new(),
            audit: Arc::default(),
            audit_plugin: None,
            audit_decision: None,
            audit_loaded: false,
            decorations: HashMap::new(),
            menu: Arc::default(),
            pending_send: None,
            serial: 0,
            preview_serial: None,
            audit_serial: None,
            input_revision: 0,
            input_pending: None,
            decoration_pending: None,
            menu_pending: None,
            menu_invoked: false,
            history_sample_ready: false,
        }
    }

    fn next(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    pub fn plugin(&self, id: &str) -> Option<&PluginSnapshot> {
        self.catalog.iter().find(|plugin| plugin.manifest.id == id)
    }

    pub fn sending(&self) -> bool {
        self.pending_send.is_some()
    }

    pub(super) fn reset_decorations(&mut self) {
        self.decorations.clear();
        self.decoration_pending = None;
    }

    pub(super) fn clear_chat(&mut self) {
        self.reset_decorations();
        self.input_revision = self.next();
        self.input_pending = None;
        self.pending_send = None;
        self.menu = Arc::default();
        self.menu_pending = None;
        self.menu_invoked = false;
    }
}

fn permission_defaults(
    manifest: &PluginManifest,
    existing: &[ScopedPermission],
) -> Vec<PluginGrant> {
    let mut result = Vec::new();
    for &permission in &manifest.requested_permissions {
        let grant_for_scope = |scope: &str| {
            existing
                .iter()
                .find(|item| item.permission == permission && item.scope == scope)
                .map_or(PermissionGrant::Deny, |item| item.grant)
        };
        if permission == Permission::Network && !manifest.allowed_domains.is_empty() {
            result.extend(manifest.allowed_domains.iter().map(|domain| PluginGrant {
                permission,
                scope: domain.clone(),
                grant: grant_for_scope(domain),
            }));
        } else {
            if permission == Permission::Files {
                result.extend(
                    existing
                        .iter()
                        .filter(|item| item.permission == permission && !item.scope.is_empty())
                        .map(|item| PluginGrant {
                            permission,
                            scope: item.scope.clone(),
                            grant: item.grant,
                        }),
                );
            }
            result.push(PluginGrant {
                permission,
                scope: String::new(),
                grant: if permission == Permission::Files {
                    PermissionGrant::Deny
                } else {
                    grant_for_scope("")
                },
            });
        }
    }
    result
}

fn empty_file_scope(grant: &PluginGrant) -> bool {
    grant.permission == Permission::Files && grant.scope.is_empty()
}

fn valid_scope(grant: &PluginGrant) -> bool {
    match grant.permission {
        Permission::Files => {
            (grant.scope.is_empty() && grant.grant == PermissionGrant::Deny)
                || PathBuf::from(&grant.scope).is_absolute()
        }
        Permission::Network => !grant.scope.is_empty() || grant.grant == PermissionGrant::Deny,
        _ => true,
    }
}

fn level_rank(level: PluginSecurityLevel) -> u8 {
    match level {
        PluginSecurityLevel::Maximum => 0,
        PluginSecurityLevel::Standard => 1,
        PluginSecurityLevel::Optimal => 2,
    }
}

fn safe_label(text: &str, max: usize) -> Option<String> {
    if exd_privacy::inspect_paste(text).is_some() {
        return None;
    }
    let clean: String = text
        .chars()
        .filter(|character| !character.is_control())
        .take(max)
        .collect();
    (!clean.trim().is_empty()).then_some(clean)
}

impl State {
    fn plugin_request(&mut self, request: PluginRequest) -> bool {
        if self.send.try_send(Request::Plugin(request)).is_ok() {
            true
        } else {
            self.plugins.status = "插件服务繁忙，请重试".into();
            self.status.clone_from(&self.plugins.status);
            false
        }
    }

    pub(super) fn open_plugins(&mut self) {
        self.settings = None;
        self.menu = false;
        self.plugins.open = true;
        self.plugins.section = PluginSection::Catalog;
        self.plugins.panel = None;
        self.plugins.search.clear();
        self.plugins.status.clear();
        self.plugin_request(PluginRequest::Refresh);
    }

    fn close_plugin_panel(&mut self) {
        if self.plugins.installing {
            return;
        }
        if let Some(serial) = self.plugins.preview_serial.take() {
            self.plugin_request(PluginRequest::Discard(serial));
        }
        self.plugins.inspecting = false;
        self.plugins.panel = None;
        self.plugins.import_path.clear();
        self.plugins.grants.clear();
        self.plugins.original_grants.clear();
        self.plugins.settings_draft.clear();
        self.plugins.multiline.clear();
    }

    fn query_plugin_audit(&mut self) {
        let serial = self.plugins.next();
        self.plugins.audit_loaded = false;
        self.plugins.audit_serial = Some(serial);
        let plugin = self.plugins.audit_plugin.clone();
        let decision = self.plugins.audit_decision.clone();
        if !self.plugin_request(PluginRequest::Audit(serial, plugin, decision)) {
            self.plugins.audit_serial = None;
        }
    }

    pub(super) fn inspect_plugin_file(&mut self, path: PathBuf) {
        if self.plugins.inspecting || self.plugins.installing || self.streamer().active {
            return;
        }
        if !path.is_absolute()
            || !path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("lua") || ext.eq_ignore_ascii_case("exdplugin")
            })
        {
            self.plugins.status = "请选择绝对路径下的 .lua 或 .exdplugin 文件".into();
            return;
        }
        let serial = self.plugins.next();
        self.plugins.status.clear();
        self.plugins.preview_serial = Some(serial);
        self.plugins.panel = Some(PluginPanel::Import);
        self.plugins.inspecting = self.plugin_request(PluginRequest::Inspect(serial, path));
        if !self.plugins.inspecting {
            self.plugins.preview_serial = None;
        }
    }

    pub(super) fn plugin_message(&mut self, message: PluginMsg) -> Task<Msg> {
        match message {
            PluginMsg::Close => {
                if !self.plugins.installing {
                    self.close_plugin_panel();
                    self.plugins.open = false;
                }
            }
            PluginMsg::ClosePanel => self.close_plugin_panel(),
            PluginMsg::Section(section) => {
                self.plugins.section = section;
                if section == PluginSection::Audit {
                    self.query_plugin_audit();
                }
            }
            PluginMsg::Filter(filter) => {
                self.plugins.filter = filter;
                self.plugins.section = PluginSection::Catalog;
            }
            PluginMsg::SourceFilter(source) => {
                self.plugins.source_filter = source;
                self.plugins.section = PluginSection::Catalog;
            }
            PluginMsg::Search(value) => self.plugins.search = value,
            PluginMsg::TogglePinnedFirst => self.plugins.pinned_first = !self.plugins.pinned_first,
            PluginMsg::ToggleGrid => self.plugins.grid = !self.plugins.grid,
            PluginMsg::EngineEnabled(enabled) => {
                self.plugin_request(PluginRequest::SetEngineEnabled(enabled));
            }
            PluginMsg::SetEnabled(id, enabled) => {
                self.plugin_request(PluginRequest::SetEnabled(id, enabled));
            }
            PluginMsg::SetPinned(id, pinned) => {
                self.plugin_request(PluginRequest::SetPinned(id, pinned));
            }
            PluginMsg::ChooseLevel(level) => {
                let current = self.cfg.settings.plugins.security_level;
                if level_rank(level) > level_rank(current) {
                    self.plugins.panel = Some(PluginPanel::ConfirmLevel(level));
                } else if current != level {
                    self.plugin_request(PluginRequest::SetSecurityLevel(level, false));
                }
            }
            PluginMsg::ConfirmLevel => {
                if let Some(PluginPanel::ConfirmLevel(level)) = self.plugins.panel
                    && self.plugin_request(PluginRequest::SetSecurityLevel(level, true))
                {
                    self.plugins.panel = None;
                }
            }
            PluginMsg::ShowSource(id) => {
                self.plugins.source_page = 0;
                self.plugins.panel = Some(PluginPanel::Source(id));
            }
            PluginMsg::SourcePage(page) => self.plugins.source_page = page,
            PluginMsg::ShowSettings(id) => {
                if !self.streamer().active
                    && let Some(plugin) = self.plugins.plugin(&id)
                {
                    let draft = plugin
                        .manifest
                        .settings_schema
                        .iter()
                        .map(|field| {
                            let value = plugin
                                .config
                                .get(&field.key)
                                .unwrap_or(&field.default_value);
                            (field.key.clone(), value.clone())
                        })
                        .collect::<BTreeMap<_, _>>();
                    let editors = plugin
                        .manifest
                        .settings_schema
                        .iter()
                        .filter(|field| field.kind == SettingFieldKind::Multiline)
                        .map(|field| {
                            let text = draft
                                .get(&field.key)
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            (field.key.clone(), text_editor::Content::with_text(text))
                        })
                        .collect();
                    self.plugins.settings_draft = draft;
                    self.plugins.multiline = editors;
                    self.plugins.panel = Some(PluginPanel::Settings(id));
                }
            }
            PluginMsg::SettingValue(key, value) => {
                if let Some(field) = self.plugins.settings_draft.get_mut(&key) {
                    *field = value;
                }
            }
            PluginMsg::SettingEdit(key, action) => {
                if let Some(content) = self.plugins.multiline.get_mut(&key) {
                    let edited = action.is_edit();
                    content.perform(action);
                    if edited {
                        self.plugins
                            .settings_draft
                            .insert(key, Value::String(content.text()));
                    }
                }
            }
            PluginMsg::SaveSettings => {
                if let Some(PluginPanel::Settings(id)) = &self.plugins.panel {
                    let id = id.clone();
                    let config = self.plugins.settings_draft.clone();
                    if self.plugin_request(PluginRequest::SetConfig(id, config)) {
                        self.close_plugin_panel();
                    }
                }
            }
            PluginMsg::ShowPermissions(id) => {
                if let Some(plugin) = self.plugins.plugin(&id) {
                    self.plugins.grants =
                        permission_defaults(&plugin.manifest, &plugin.scoped_permissions);
                    self.plugins
                        .original_grants
                        .clone_from(&self.plugins.grants);
                    self.plugins.panel = Some(PluginPanel::Permissions(id));
                }
            }
            PluginMsg::ChangeGrant(index, choice) => {
                if let Some(grant) = self.plugins.grants.get_mut(index) {
                    grant.grant = choice;
                }
            }
            PluginMsg::ChangeScope(index, scope) => {
                if let Some(grant) = self.plugins.grants.get_mut(index)
                    && grant.permission == Permission::Files
                    && self
                        .plugins
                        .original_grants
                        .get(index)
                        .is_none_or(|original| original.scope.is_empty())
                {
                    grant.scope = scope;
                }
            }
            PluginMsg::SavePermissions => {
                if let Some(PluginPanel::Permissions(id)) = &self.plugins.panel {
                    let id = id.clone();
                    let grants = self.plugins.grants.clone();
                    if !grants.iter().all(valid_scope) {
                        self.plugins.status = "请选择明确的文件目录或 HTTPS 域名".into();
                    } else {
                        let changes = grants
                            .into_iter()
                            .enumerate()
                            .filter(|(index, grant)| {
                                !empty_file_scope(grant)
                                    && self.plugins.original_grants.get(*index) != Some(grant)
                            })
                            .map(|(_, grant)| grant)
                            .collect::<Vec<_>>();
                        if changes.is_empty()
                            || self.plugin_request(PluginRequest::SetPermissions(id, changes))
                        {
                            self.close_plugin_panel();
                        }
                    }
                }
            }
            PluginMsg::ShowImport => {
                if !self.streamer().active {
                    self.plugins.status.clear();
                    self.plugins.import_path.clear();
                    self.plugins.panel = Some(PluginPanel::Import);
                }
            }
            PluginMsg::ImportPath(path) => self.plugins.import_path = path,
            PluginMsg::Inspect => {
                self.inspect_plugin_file(PathBuf::from(self.plugins.import_path.trim()));
            }
            PluginMsg::ConfirmInstall => {
                if let Some(PluginPanel::Review(serial, preview)) = &self.plugins.panel
                    && preview.guard.verdict != GuardVerdict::Block
                    && !self.plugins.installing
                    && !self.streamer().active
                {
                    if self.plugins.grants.iter().all(valid_scope) {
                        let serial = *serial;
                        let grants = self
                            .plugins
                            .grants
                            .iter()
                            .filter(|grant| !empty_file_scope(grant))
                            .cloned()
                            .collect();
                        self.plugins.installing =
                            self.plugin_request(PluginRequest::Install(serial, grants));
                    } else {
                        self.plugins.status = "请选择明确的文件目录或 HTTPS 域名".into();
                    }
                }
            }
            PluginMsg::AuditPlugin(plugin) => {
                self.plugins.audit_plugin = plugin;
                self.query_plugin_audit();
            }
            PluginMsg::AuditDecision(decision) => {
                self.plugins.audit_decision = decision;
                self.query_plugin_audit();
            }
            PluginMsg::RefreshAudit => self.query_plugin_audit(),
            PluginMsg::TransformInput(serial) => self.transform_plugin_input(serial),
            PluginMsg::MenuClick(id, action) => {
                if matches!(self.modal, Some(Modal::MessageActions(message)) if id == message)
                    && self.plugins.menu.iter().any(|item| item == &action)
                    && self.plugin_hooks_active()
                    && let Some(context) = self.plugin_message_context(id)
                {
                    self.plugins.menu_invoked =
                        self.plugin_request(PluginRequest::MenuClick(self.active, context, action));
                    self.modal = None;
                }
            }
        }
        Task::none()
    }

    pub(super) fn plugin_backend(&mut self, update: PluginUpdate) -> Task<Msg> {
        match update {
            PluginUpdate::Catalog(config, catalog) => {
                let first = !self.plugins.loaded;
                let changed = self.cfg.settings.plugins != config
                    || self.plugins.catalog.len() != catalog.len()
                    || self
                        .plugins
                        .catalog
                        .iter()
                        .zip(catalog.iter())
                        .any(|(old, new)| {
                            old.manifest.id != new.manifest.id
                                || old.enabled != new.enabled
                                || old.config != new.config
                                || old.scoped_permissions != new.scoped_permissions
                                || old.guard.sha256 != new.guard.sha256
                        });
                self.cfg.settings.plugins = config;
                self.plugins.catalog = catalog;
                self.plugins.loaded = true;
                if changed || first {
                    self.plugins.reset_decorations();
                    self.plugins.input_revision = self.plugins.next();
                    self.plugins.input_pending = None;
                    self.sync_plugin_decorations();
                }
                if self.plugins.open && self.plugins.section == PluginSection::Audit && first {
                    self.query_plugin_audit();
                }
            }
            PluginUpdate::Preview(serial, preview)
                if self.plugins.open && self.plugins.preview_serial == Some(serial) =>
            {
                self.plugins.inspecting = false;
                self.plugins.source_page = 0;
                self.plugins.grants = permission_defaults(&preview.manifest, &[]);
                self.plugins.original_grants.clear();
                self.plugins.panel = Some(PluginPanel::Review(serial, preview));
            }
            PluginUpdate::Installed(serial, installed)
                if self.plugins.preview_serial == Some(serial) =>
            {
                self.plugins.installing = false;
                self.plugins.inspecting = false;
                if installed || !matches!(self.plugins.panel, Some(PluginPanel::Review(..))) {
                    self.plugins.preview_serial = None;
                }
                self.plugins.status = if installed {
                    "插件已安装".into()
                } else {
                    "插件安装未完成".into()
                };
                if installed {
                    self.close_plugin_panel();
                }
            }
            PluginUpdate::Audit(serial, entries) if self.plugins.audit_serial == Some(serial) => {
                self.plugins.audit = entries;
                self.plugins.audit_loaded = true;
            }
            PluginUpdate::Input(account, chat, serial, text)
                if self.active == account && self.chat == Some(chat) =>
            {
                if self
                    .plugins
                    .input_pending
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == serial)
                    && let Some((_, original)) = self.plugins.input_pending.take()
                {
                    if serial != self.plugins.input_revision {
                        return self.schedule_plugin_input();
                    }
                    if self.plugin_hooks_active()
                        && self.plugins.pending_send.is_none()
                        && !self.preedit
                        && self.pending_paste.is_none()
                        && self.editor.text().trim_end() == original
                        && text != original
                        && text.len() <= 16 * 1024
                        && exd_privacy::inspect_paste(&text).is_none()
                    {
                        self.editor = text_editor::Content::with_text(&text);
                        self.editor
                            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
                    }
                }
            }
            PluginUpdate::PreparedSend(account, serial, send, notice) => {
                if self
                    .plugins
                    .pending_send
                    .as_ref()
                    .is_some_and(|pending| pending.account == account && pending.serial == serial)
                    && let Some(pending) = self.plugins.pending_send.take()
                    && self.active == account
                    && self.chat == Some(pending.draft.chat_id)
                    && self.editor.text().trim_end() == pending.draft.text
                    && !self.preedit
                    && self.pending_paste.is_none()
                    && self.plugin_hooks_active()
                {
                    match send {
                        Some(prepared)
                            if prepared.chat_id == pending.draft.chat_id
                                && prepared.reply_to == pending.draft.reply_to
                                && prepared.topic == pending.draft.topic
                                && !prepared.text.trim().is_empty()
                                && (prepared.text == pending.draft.text
                                    || exd_privacy::inspect_paste(&prepared.text).is_none()) =>
                        {
                            self.submit_send(prepared);
                        }
                        _ => {
                            self.modal = Some(Modal::PluginNotice(
                                notice
                                    .as_deref()
                                    .and_then(|text| safe_label(text, 256))
                                    .unwrap_or_else(|| "插件取消了此次发送，草稿已保留".into()),
                            ));
                        }
                    }
                }
            }
            PluginUpdate::Decorations(account, chat, serial, decorations)
                if account == self.active && self.chat == Some(chat) =>
            {
                if self
                    .plugins
                    .decoration_pending
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == serial)
                    && let Some((_, requested)) = self.plugins.decoration_pending.take()
                    && self.plugin_hooks_active()
                {
                    for id in requested {
                        let badges = decorations
                            .iter()
                            .find(|(message, _)| *message == id)
                            .map(|(_, badges)| {
                                badges
                                    .iter()
                                    .take(2)
                                    .filter_map(|decoration| {
                                        safe_label(&decoration.badge, 16).map(|badge| {
                                            MessageDecoration {
                                                plugin_id: decoration.plugin_id.clone(),
                                                badge,
                                            }
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        self.plugins.decorations.insert(id, badges);
                    }
                    if self.scene == FixtureScene::PluginHistory
                        && !self.plugins.history_sample_ready
                        && self
                            .plugins
                            .decorations
                            .values()
                            .any(|items| !items.is_empty())
                    {
                        self.plugins.history_sample_ready = true;
                        let enabled = self
                            .plugins
                            .catalog
                            .iter()
                            .filter(|item| item.enabled)
                            .count();
                        println!(
                            "plugin_history_ready messages={} enabled_plugins={enabled} decorated_rows={}",
                            self.history.len(),
                            self.plugins
                                .decorations
                                .values()
                                .filter(|items| !items.is_empty())
                                .count()
                        );
                    }
                    self.sync_plugin_decorations();
                }
            }
            PluginUpdate::Menu(account, chat, id, serial, actions)
                if account == self.active
                    && self.chat == Some(chat)
                    && self.plugin_hooks_active()
                    && matches!(self.modal, Some(Modal::MessageActions(message)) if id == message)
                    && self.plugins.menu_pending == Some(serial) =>
            {
                self.plugins.menu_pending = None;
                self.plugins.menu = Arc::new(
                    actions
                        .iter()
                        .filter_map(|action| {
                            let title = safe_label(&action.title, 40)?;
                            Some(MenuAction {
                                title,
                                ..action.clone()
                            })
                        })
                        .take(12)
                        .collect(),
                );
            }
            PluginUpdate::Notice(message) => {
                let message = if self.streamer().active {
                    "插件通知已遮罩".into()
                } else {
                    safe_label(&message, 256).unwrap_or_else(|| "插件通知".into())
                };
                self.plugins.status = message.clone();
                self.plugins.inspecting = false;
                if self.plugins.menu_invoked {
                    self.plugins.menu_invoked = false;
                    if !self.streamer().active {
                        self.modal = Some(Modal::PluginNotice(message.clone()));
                    }
                }
                self.status = message;
            }
            _ => {}
        }
        Task::none()
    }

    pub(crate) fn plugin_hooks_active(&self) -> bool {
        self.plugins.loaded
            && self.cfg.settings.plugins.enabled
            && !self.streamer().active
            && self.mode != Mode::Benchmark
            && self.mode != Mode::MediaBenchmark
            && self.plugins.catalog.iter().any(|plugin| plugin.enabled)
    }

    pub(super) fn schedule_plugin_input(&mut self) -> Task<Msg> {
        self.plugins.input_revision = self.plugins.next();
        let serial = self.plugins.input_revision;
        if self.plugin_hooks_active() && !self.preedit {
            Task::perform(
                async move {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    serial
                },
                |serial| Msg::Plugin(PluginMsg::TransformInput(serial)),
            )
        } else {
            Task::none()
        }
    }

    fn transform_plugin_input(&mut self, serial: u64) {
        if !self.plugin_hooks_active()
            || self.preedit
            || self.pending_paste.is_some()
            || self.plugins.pending_send.is_some()
            || self.plugins.input_pending.is_some()
            || self.plugins.input_revision != serial
            || self.plugins.open
            || self.modal.is_some()
        {
            return;
        }
        let Some(chat_id) = self.chat else { return };
        let text = self.editor.text().trim_end().to_owned();
        if text.trim().is_empty() || text.len() > 16 * 1024 {
            return;
        }
        if self.plugin_request(PluginRequest::Input(
            self.active,
            serial,
            exd_plugins::InputContext {
                chat_id,
                text: text.clone(),
            },
        )) {
            self.plugins.input_pending = Some((serial, text));
        }
    }

    pub(super) fn prepare_plugin_send(&mut self, send: SendText) {
        if self.plugins.pending_send.is_some() {
            return;
        }
        let serial = self.plugins.next();
        self.plugins.input_revision = serial;
        if self.plugin_request(PluginRequest::PrepareSend(
            self.active,
            serial,
            send.clone(),
        )) {
            self.plugins.pending_send = Some(PendingSend {
                serial,
                account: self.active,
                draft: send,
            });
        }
    }

    fn plugin_message_context(&self, id: i64) -> Option<MessageContext> {
        let message = self.message(id)?;
        let text = message.content.formatted_text()?.text.clone();
        if text.trim().is_empty() {
            return None;
        }
        Some(MessageContext {
            chat_id: message.chat_id,
            message_id: id,
            text,
            is_outgoing: message.is_outgoing,
        })
    }

    pub(super) fn sync_plugin_decorations(&mut self) {
        if !self.plugin_hooks_active() || !self.foreground {
            self.plugins.reset_decorations();
            return;
        }
        let Some(chat) = self.chat else { return };
        let visible: Vec<i64> = self.visible_ids().into_iter().take(64).collect();
        self.plugins
            .decorations
            .retain(|id, _| visible.contains(id));
        if self.plugins.decoration_pending.is_some() {
            return;
        }
        let rows: Vec<MessageContext> = visible
            .iter()
            .filter(|id| !self.plugins.decorations.contains_key(id))
            .filter_map(|&id| self.plugin_message_context(id))
            .collect();
        if rows.is_empty() {
            return;
        }
        let serial = self.plugins.next();
        let ids = rows.iter().map(|row| row.message_id).collect();
        if self.plugin_request(PluginRequest::Decorate(self.active, chat, serial, rows)) {
            self.plugins.decoration_pending = Some((serial, ids));
        }
    }

    pub(super) fn query_plugin_menu(&mut self, id: i64) {
        self.plugins.menu = Arc::default();
        self.plugins.menu_pending = None;
        if self.plugin_hooks_active()
            && let Some(context) = self.plugin_message_context(id)
        {
            let serial = self.plugins.next();
            if self.plugin_request(PluginRequest::Menu(self.active, serial, context)) {
                self.plugins.menu_pending = Some(serial);
            }
        }
    }
}
