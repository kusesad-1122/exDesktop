//! State transitions and bounded requests for the native client.
mod plugins;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use exd_core::{AppConfig, SettingsPreset};
use exd_media::{NativeFrame, release_memory, usage};
use exd_privacy::{Fold, HistoryEntry, MatchMode, RadarRule, Scope, StreamerPolicy};
use exd_proto::{
    ApiCredentials, AuthState, ChatIndex, ChatList, Event, Profile, ReplyTo, SendText,
};
use exd_store::{AccountInfo, Snapshot};
use iced::{
    Size, Subscription, Task, event, keyboard,
    widget::{operation, text_editor},
    window,
};
use tokio::sync::mpsc;

use plugins::PluginUi;
pub(crate) use plugins::{PluginFilter, PluginMsg, PluginPanel, PluginSection};

use crate::{
    Mode, Options, View,
    bench::{Bench, Step},
    bridge::{
        AudioState, Details, HistoryPage, Login, MediaAsset, MediaControl, MediaRole, MediaSave,
        MediaStatsReport, MediaSync, Request, Update, VideoState,
    },
    fonts::Faces,
    media as media_layout,
    rich::Link,
    theme::Palette,
    virtual_list::Heights,
};

const HISTORY: &str = "history";
const DIALOGS: &str = "dialogs";
pub(crate) const HISTORY_TOP: f32 = 78.;
pub(crate) const NAV_WIDTH: f32 = 66.;
pub(crate) const DIALOG_WIDTH: f32 = 280.;
pub(crate) const DETAILS_WIDTH: f32 = 264.;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Setting {
    Dark,
    Md3,
    Expressive,
    Home,
    Blur,
    Smooth,
    Proxy,
    HidePhone,
    ShowIds,
    Ayu,
    TranslucentDeleted,
    Read,
    Typing,
    Stories,
    Online,
    Offline,
    Deleted,
    Edits,
    Radar,
    Flood,
    Ads,
    Ttl,
    Paste,
    QuoteReply,
    Counter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    Index,
    Appearance,
    Messages,
    Translation,
    Privacy,
    Network,
    Proxy,
    Storage,
    Plugins,
    Ai,
    Updates,
    Support,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DialogFilter {
    #[default]
    All,
    People,
    Groups,
    Channels,
    Unread,
    Mentions,
}

impl DialogFilter {
    pub fn matches(self, chat: &exd_proto::Chat) -> bool {
        use exd_proto::ChatType;
        match self {
            Self::All => true,
            Self::People => matches!(chat.kind, ChatType::Private | ChatType::Secret),
            Self::Groups => matches!(
                chat.kind,
                ChatType::BasicGroup | ChatType::Supergroup { is_channel: false }
            ),
            Self::Channels => matches!(chat.kind, ChatType::Supergroup { is_channel: true }),
            Self::Unread => chat.unread_count > 0,
            Self::Mentions => chat.unread_mentions > 0,
        }
    }
}

#[derive(Clone)]
pub(crate) enum Msg {
    Backend(Update),
    Window(window::Id, window::Event),
    Tick(Instant),
    Clock,
    IdleExit,
    Select(i64),
    Home,
    Folder(ChatList),
    Filter(DialogFilter),
    Search(String),
    DialogScroll(f32, f32),
    Open(i64),
    Scroll(f32, f32),
    Wheel(f32),
    Bottom,
    Unread,
    Read,
    ToggleDetails,
    Menu(bool),
    ShowSettings(SettingsPage),
    CloseSettings,
    SettingsSearch(String),
    SettingsBack,
    SaveFolder(String),
    CommitSaveFolder,
    ToggleGhostPanel,
    ToggleGhost,
    FocusDialogs,
    ToggleChatSearch,
    ChatSearch(String),
    FindNext,
    Escape,
    Profile,
    SavedMessages,
    ContactPicker,
    CreateGroup,
    CreateChannel,
    ContactQuery(String),
    SearchContacts,
    PickContact(i64),
    CreateTitle(String),
    SubmitCreate,
    Set(Setting, bool),
    ToggleStreamer,
    Radius(u8),
    AvatarRadius(u8),
    Port(String),
    Pool(u8),
    Domain(String),
    Editor(text_editor::Action),
    Send,
    Confirm,
    Dismiss,
    SetReply(i64),
    Quote(String),
    ClearReply,
    Reveal(i64),
    Fold(i64),
    InspectLink(Link),
    MessageActions(i64),
    CopyLink,
    OpenLink,
    OpenMessage(i64),
    Edits(i64),
    Purge(Option<i64>),
    PurgeAll,
    Forward(i64),
    ForwardTo(i64),
    SetHidden(i64, bool),
    RadarText(String),
    SaveRadar,
    RadarMode(MatchMode),
    RadarScope(Scope),
    ApiId(String),
    ApiHash(String),
    SubmitKeys,
    AuthInput(String),
    SubmitAuth,
    Qr,
    UsePhoneLogin,
    ExportPreset,
    ImportPreset,
    ImportPresetResult(Option<String>),
    PasteResult,
    MoreChats,
    Ime(bool),
    StickerSize(u16),
    OpenLightbox(i64),
    CloseLightbox,
    ToggleLightboxZoom,
    ToggleVideo(i64),
    VideoSeek(i64, f64),
    VideoRate(i64),
    VideoMute(i64),
    VideoVolume(i64, f32),
    ToggleVoice(i64),
    AudioSeek(i64, f64),
    AudioRate(i64),
    AudioStop,
    SaveMedia(i64),
    ReleaseMemory,
    MediaBenchFinish,
    Screenshot(window::Screenshot),
    Plugin(PluginMsg),
}

pub(crate) enum Modal {
    Paste(Vec<exd_privacy::SecretKind>),
    Link(Link),
    PluginLink(Link, exd_plugins::HostContext),
    Versions(i64, Arc<Vec<Snapshot>>),
    ReadMessage(i64),
    MessageActions(i64),
    Purge(Option<i64>),
    PurgeAll,
    Profile,
    Contacts,
    NewGroup,
    NewChannel,
    Forward(i64),
    PluginNotice(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Lightbox {
    pub message_id: i64,
    pub zoomed: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct VideoUi {
    pub account: i64,
    pub message_id: i64,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub rate: f32,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct AudioUi {
    pub message_id: i64,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub rate: f32,
}

#[derive(Default)]
struct MediaBench {
    started: Option<Instant>,
    phase: u8,
    video_started: bool,
    audio_started: bool,
    bg_started: Option<Instant>,
    rss_before_bg: u64,
    cpu_before_bg: f64,
    peak_before_bg: u64,
    last_offset: f32,
    last_tick: Option<Instant>,
    settled_at: Option<Instant>,
    settled_cpu: f64,
    saw_video_frame: bool,
    saw_voice_asset: bool,
}

pub(crate) struct State {
    pub mode: Mode,
    pub scene: crate::FixtureScene,
    pub cfg: AppConfig,
    pub faces: Faces,
    pub accounts: Vec<AccountInfo>,
    pub active: i64,
    pub auth: AuthState,
    pub keys_needed: bool,
    pub api_id: String,
    pub api_hash: String,
    pub auth_input: String,
    pub profile: Option<Arc<Profile>>,
    pub status: String,
    pub proxy: Option<String>,
    pub index: ChatIndex,
    pub folder: ChatList,
    pub filter: DialogFilter,
    pub dialog_ids: Vec<i64>,
    pub unread: (usize, u64),
    pub dialog_unread: usize,
    pub dialog_offset: f32,
    pub dialog_height: f32,
    pub search: String,
    pub chat: Option<i64>,
    pub history: Vec<HistoryEntry>,
    history_by_id: BTreeMap<i64, usize>,
    pub folds: BTreeMap<i64, Fold>,
    pub expanded: HashSet<i64>,
    pub row_indices: Vec<usize>,
    pub heights: Heights,
    pub offset: f32,
    pub viewport: f32,
    pub details: Option<Arc<Details>>,
    pub online_members: Option<i32>,
    pub show_details: bool,
    pub menu: bool,
    pub settings: Option<SettingsPage>,
    pub settings_search: String,
    pub plugins: PluginUi,
    pub save_folder: String,
    pub ghost_expanded: bool,
    pub chat_search: Option<String>,
    chat_search_after: Option<i64>,
    pub home_clock: (String, String),
    pub contacts: Arc<Vec<Profile>>,
    pub contact_query: String,
    pub create_title: String,
    pub create_members: HashSet<i64>,
    pub create_pending: bool,
    pub size: Size,
    pub unread_anchor: Option<i64>,
    pub editor: text_editor::Content<crate::gpu::Renderer>,
    pub reply: Option<i64>,
    pub quote: String,
    pub preedit: bool,
    pub revealed: HashSet<i64>,
    pub modal: Option<Modal>,
    pub radar_text: String,
    pub radar_mode: MatchMode,
    pub radar_scope: Scope,
    pub port: String,
    pub domain: String,
    pub pending_paste: Option<(u64, Arc<String>)>,
    pub input_warning: bool,
    pub media_assets: HashMap<(i64, MediaRole), MediaAsset>,
    pub media_errors: HashMap<(i64, MediaRole), String>,
    pub media_progress: HashMap<(i64, MediaRole), (i64, i64)>,
    pub video_frames: HashMap<i64, Arc<NativeFrame>>,
    pub video: Option<VideoUi>,
    pub audio: Option<AudioUi>,
    pub lightbox: Option<Lightbox>,
    pub media_stats: MediaStatsReport,
    pub foreground: bool,
    pub active_animations: Vec<i64>,
    pub animation_ms: u32,
    media_last: Option<Instant>,
    media_sync_sig: Option<(i64, bool, u16, bool, i64, Vec<i64>)>,
    media_bench: MediaBench,
    media_scene_done: bool,
    screenshot_path: Option<std::path::PathBuf>,
    capture_mode: bool,
    screenshot_started: Option<Instant>,
    screenshot_requested: bool,
    send: mpsc::Sender<Request>,
    window: Option<window::Id>,
    closing: bool,
    seq: u64,
    page_requested: bool,
    history_end: bool,
    bench: Bench,
    idle_exit: Option<Duration>,
    goal: Option<f32>,
    last_activity: Option<Instant>,
}

impl State {
    pub fn new(options: Options, send: mpsc::Sender<Request>, faces: Faces) -> Self {
        let port = options.config.settings.proxy.port.to_string();
        let domain = options
            .config
            .settings
            .proxy
            .fake_tls_domain
            .clone()
            .unwrap_or_default();
        let settings = match options.scene {
            crate::FixtureScene::Settings => Some(SettingsPage::Index),
            crate::FixtureScene::Appearance => Some(SettingsPage::Appearance),
            crate::FixtureScene::Privacy => Some(SettingsPage::Privacy),
            _ => None,
        };
        let filter = if options.mode == Mode::Fixture
            && !matches!(
                options.scene,
                crate::FixtureScene::Chat
                    | crate::FixtureScene::PluginChat
                    | crate::FixtureScene::PluginHistory
                    | crate::FixtureScene::PluginStreamer
            ) {
            DialogFilter::Groups
        } else {
            DialogFilter::All
        };
        let save_folder = options
            .config
            .save_folder
            .as_ref()
            .map_or_else(String::new, |path| path.display().to_string());
        let capture_mode = options.screenshot.is_some();
        Self {
            mode: options.mode,
            scene: options.scene,
            cfg: options.config,
            faces,
            send,
            accounts: Vec::new(),
            active: 1,
            auth: AuthState::WaitTdlibParameters,
            keys_needed: false,
            api_id: String::new(),
            api_hash: String::new(),
            auth_input: String::new(),
            profile: None,
            status: "正在启动会话引擎".into(),
            proxy: None,
            index: ChatIndex::default(),
            folder: ChatList::Main,
            filter,
            dialog_ids: Vec::new(),
            unread: (0, 0),
            dialog_unread: 0,
            dialog_offset: 0.,
            dialog_height: 600.,
            search: String::new(),
            chat: None,
            history: Vec::new(),
            history_by_id: BTreeMap::new(),
            folds: BTreeMap::new(),
            expanded: HashSet::new(),
            row_indices: Vec::new(),
            heights: Heights::default(),
            offset: 0.,
            viewport: 820.,
            details: None,
            online_members: None,
            show_details: false,
            menu: false,
            settings,
            settings_search: String::new(),
            plugins: PluginUi::new(options.scene),
            save_folder,
            ghost_expanded: false,
            chat_search: None,
            chat_search_after: None,
            home_clock: home_clock(),
            contacts: Arc::default(),
            contact_query: String::new(),
            create_title: String::new(),
            create_members: HashSet::new(),
            create_pending: false,
            size: Size::new(1280., 820.),
            unread_anchor: None,
            editor: text_editor::Content::new(),
            reply: None,
            quote: String::new(),
            preedit: false,
            revealed: HashSet::new(),
            modal: None,
            radar_text: String::new(),
            radar_mode: MatchMode::Literal,
            radar_scope: Scope::Any,
            port,
            domain,
            pending_paste: None,
            input_warning: false,
            media_assets: HashMap::new(),
            media_errors: HashMap::new(),
            media_progress: HashMap::new(),
            video_frames: HashMap::new(),
            video: None,
            audio: None,
            lightbox: None,
            media_stats: MediaStatsReport::default(),
            foreground: true,
            active_animations: Vec::new(),
            animation_ms: 0,
            media_last: None,
            media_sync_sig: None,
            media_bench: MediaBench::default(),
            media_scene_done: false,
            screenshot_path: options.screenshot,
            capture_mode,
            screenshot_started: None,
            screenshot_requested: false,
            window: None,
            closing: false,
            seq: 0,
            page_requested: false,
            history_end: false,
            bench: Bench::default(),
            idle_exit: options.idle_exit,
            goal: None,
            last_activity: None,
        }
    }

    pub fn palette(&self) -> Palette {
        Palette::new(&self.cfg.settings.appearance)
    }

    pub fn streamer(&self) -> StreamerPolicy {
        StreamerPolicy {
            active: self.cfg.settings.privacy.streamer_mode,
            full: true,
            everywhere: true,
            ..StreamerPolicy::default()
        }
    }

    fn request(&mut self, request: Request) {
        if let Err(error) = self.send.try_send(request) {
            self.status = if matches!(error, mpsc::error::TrySendError::Full(_)) {
                "后台队列繁忙，请重试"
            } else {
                "会话引擎已关闭"
            }
            .into();
        }
    }

    pub fn view(&self) -> View<'_> {
        crate::view::view(self)
    }

    pub fn subscribe(&self) -> Subscription<Msg> {
        let input = event::listen_with(|event, _status, _| match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if modifiers.command() =>
            {
                match key.as_ref() {
                    keyboard::Key::Character("s" | "S") if modifiers.shift() => {
                        Some(Msg::ToggleStreamer)
                    }
                    keyboard::Key::Character(",") => Some(Msg::ShowSettings(SettingsPage::Index)),
                    keyboard::Key::Named(keyboard::key::Named::Enter) => Some(Msg::Send),
                    _ => None,
                }
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Msg::Escape),
            iced::Event::InputMethod(iced::advanced::input_method::Event::Preedit(content, _)) => {
                Some(Msg::Ime(!content.is_empty()))
            }
            iced::Event::InputMethod(
                iced::advanced::input_method::Event::Commit(_)
                | iced::advanced::input_method::Event::Closed,
            ) => Some(Msg::Ime(false)),
            _ => None,
        });
        let mut streams = vec![
            window::events().map(|(id, event)| Msg::Window(id, event)),
            input,
        ];
        if self.mode == Mode::Benchmark || self.goal.is_some() {
            streams.push(
                iced::time::every(Duration::from_millis(if self.mode == Mode::Benchmark {
                    4
                } else {
                    8
                }))
                .map(Msg::Tick),
            );
        }
        let media_tick = self.mode != Mode::Benchmark
            && self.foreground
            && ((self.mode == Mode::MediaBenchmark && self.media_bench.phase < 2)
                || !self.active_animations.is_empty()
                || self.video.as_ref().is_some_and(|video| video.playing)
                || self.audio.as_ref().is_some_and(|audio| audio.playing));
        if media_tick {
            streams.push(
                iced::time::every(Duration::from_millis(
                    if self.mode == Mode::MediaBenchmark {
                        16
                    } else {
                        33
                    },
                ))
                .map(Msg::Tick),
            );
        }
        if self.screenshot_path.is_some() && !self.screenshot_requested {
            streams.push(iced::time::every(Duration::from_millis(100)).map(Msg::Tick));
        }
        if self.auth == AuthState::Ready && self.chat.is_none() {
            streams.push(iced::time::every(Duration::from_secs(15)).map(|_| Msg::Clock));
        }
        Subscription::batch(streams)
    }

    pub fn update(&mut self, message: Msg) -> Task<Msg> {
        match message {
            Msg::Backend(update) => return self.backend(update),
            Msg::Plugin(message) => return self.plugin_message(message),
            Msg::Window(id, event) => return self.window_event(id, event),
            Msg::Tick(now) => return self.tick(now),
            Msg::Clock => self.home_clock = home_clock(),
            Msg::IdleExit => return self.stop(),
            Msg::Select(id) if id != self.active || self.auth == AuthState::Closed => {
                if let Some(chat) = self.chat {
                    self.request(Request::CloseChat(self.active, chat));
                }
                self.active = id;
                self.auth = AuthState::WaitTdlibParameters;
                self.keys_needed = false;
                self.profile = None;
                self.index = ChatIndex::default();
                self.unread = (0, 0);
                self.dialog_unread = 0;
                self.contacts = Arc::default();
                self.chat = None;
                self.details = None;
                self.show_details = false;
                self.online_members = None;
                self.modal = None;
                self.menu = false;
                self.auth_input.clear();
                self.api_hash.clear();
                self.dialog_ids.clear();
                self.clear_history();
                self.request(Request::SelectAccount(id));
            }
            Msg::Select(_) => self.menu = false,
            Msg::Home => {
                self.menu = false;
                if let Some(chat) = self.chat.take() {
                    self.request(Request::CloseChat(self.active, chat));
                }
                self.clear_history();
                self.details = None;
                self.show_details = false;
                self.online_members = None;
                self.home_clock = home_clock();
            }
            Msg::Folder(list) => {
                self.folder = list;
                self.filter = DialogFilter::All;
                self.menu = false;
                self.dialog_offset = 0.;
                self.rebuild_dialogs();
                self.request(Request::LoadChats(self.active, list));
                return scroll(DIALOGS, 0.);
            }
            Msg::Filter(filter) => {
                self.folder = ChatList::Main;
                self.filter = filter;
                self.menu = false;
                self.dialog_offset = 0.;
                self.rebuild_dialogs();
                return scroll(DIALOGS, 0.);
            }
            Msg::Search(query) => {
                self.search = query;
                self.dialog_offset = 0.;
                self.rebuild_dialogs();
                return scroll(DIALOGS, 0.);
            }
            Msg::DialogScroll(offset, height) => {
                self.dialog_offset = offset;
                self.dialog_height = height;
            }
            Msg::MoreChats => self.request(Request::LoadChats(self.active, self.folder)),
            Msg::Open(chat) => {
                if self.chat == Some(chat) {
                    return Task::none();
                }
                self.clear_history();
                self.chat = Some(chat);
                self.details = None;
                self.online_members = None;
                self.unread_anchor = self
                    .index
                    .chat(chat)
                    .map(|c| c.last_read_inbox_message_id)
                    .filter(|&id| id > 0);
                self.request(Request::Open(self.active, chat));
            }
            Msg::Scroll(y, viewport) => {
                self.offset = y;
                self.viewport = viewport;
                self.sync_media();
                if self.mode != Mode::Benchmark
                    && y <= 48.
                    && !self.history.is_empty()
                    && !self.page_requested
                    && !self.history_end
                    && let (Some(chat), Some(row)) = (self.chat, self.history.first())
                {
                    self.page_requested = true;
                    self.request(Request::Earlier(self.active, chat, row.message_id()));
                }
            }
            Msg::Wheel(lines) => {
                let target =
                    (self.goal.unwrap_or(self.offset) - lines * 54.).clamp(0., self.limit());
                return self.jump(target);
            }
            Msg::Bottom => {
                if let (Some(chat), Some(message)) = (self.chat, self.history.last()) {
                    self.request(Request::Read(
                        self.active,
                        chat,
                        message.message_id(),
                        false,
                    ));
                }
                return self.jump(self.limit());
            }
            Msg::Unread => {
                let index = self.row_indices.iter().position(|&i| {
                    self.unread_anchor
                        .is_some_and(|last| self.history[i].message_id() > last)
                });
                if let Some(i) = index {
                    return self.jump((self.heights.offset(i) - HISTORY_TOP).max(0.));
                }
                self.status = "当前页没有未读锚点".into();
            }
            Msg::Read => {
                if let (Some(chat), Some(message)) = (self.chat, self.history.last()) {
                    self.request(Request::Read(self.active, chat, message.message_id(), true));
                }
            }
            Msg::ToggleDetails => {
                self.show_details = !self.show_details;
                self.rebuild_rows();
            }
            Msg::Menu(visible) => self.menu = visible,
            Msg::ShowSettings(page) => {
                if page == SettingsPage::Plugins {
                    self.open_plugins();
                    return Task::none();
                }
                if self.plugins.open {
                    if self.plugins.installing {
                        return Task::none();
                    }
                    let _ = self.plugin_message(PluginMsg::Close);
                }
                self.menu = false;
                self.settings = Some(page);
                self.settings_search.clear();
                if page == SettingsPage::Storage {
                    self.save_folder = self
                        .cfg
                        .save_folder
                        .as_ref()
                        .map_or_else(String::new, |path| path.display().to_string());
                }
                return scroll("settings", 0.);
            }
            Msg::CloseSettings => {
                self.settings = None;
                self.settings_search.clear();
            }
            Msg::SettingsBack => {
                return self.update(match self.settings {
                    Some(SettingsPage::Proxy | SettingsPage::Storage) => {
                        Msg::ShowSettings(SettingsPage::Network)
                    }
                    Some(SettingsPage::Index) | None => Msg::CloseSettings,
                    _ => Msg::ShowSettings(SettingsPage::Index),
                });
            }
            Msg::SettingsSearch(query) => {
                self.settings_search = query;
                return scroll("settings", 0.);
            }
            Msg::SaveFolder(value) => self.save_folder = value,
            Msg::CommitSaveFolder => {
                let value = self.save_folder.trim();
                let folder = std::path::PathBuf::from(value);
                if !value.is_empty() && !folder.is_absolute() {
                    self.status = "请输入绝对路径".into();
                } else {
                    self.cfg.save_folder = (!value.is_empty()).then_some(folder);
                    self.save();
                    return self.update(Msg::SettingsBack);
                }
            }
            Msg::ToggleGhostPanel => self.ghost_expanded = !self.ghost_expanded,
            Msg::ToggleGhost => {
                let prefs = &mut self.cfg.settings.privacy;
                prefs.ghost_enabled = !prefs.ghost_active();
                if prefs.ghost_enabled && prefs.ghost_count() == 0 {
                    prefs.ghost_read = true;
                    prefs.ghost_stories = true;
                    prefs.ghost_online = true;
                    prefs.ghost_typing = true;
                    prefs.ghost_offline = true;
                }
                self.save();
            }
            Msg::Profile => {
                self.menu = false;
                self.modal = Some(Modal::Profile);
            }
            Msg::SavedMessages => {
                self.menu = false;
                self.request(Request::SavedMessages(self.active));
            }
            Msg::ContactPicker | Msg::CreateGroup | Msg::CreateChannel => {
                self.menu = false;
                self.contact_query.clear();
                self.create_title.clear();
                self.create_members.clear();
                self.create_pending = false;
                self.contacts = Arc::default();
                self.modal = Some(match message {
                    Msg::CreateGroup => Modal::NewGroup,
                    Msg::CreateChannel => Modal::NewChannel,
                    _ => Modal::Contacts,
                });
                if !matches!(self.modal, Some(Modal::NewChannel)) {
                    return self.update(Msg::SearchContacts);
                }
            }
            Msg::ContactQuery(value) => self.contact_query = value,
            Msg::SearchContacts => {
                self.seq = self.seq.wrapping_add(1);
                self.request(Request::Contacts(
                    self.active,
                    self.seq,
                    self.contact_query.clone(),
                ));
            }
            Msg::PickContact(id) => match self.modal {
                Some(Modal::Contacts) => self.request(Request::OpenContact(self.active, id)),
                Some(Modal::NewGroup)
                    if !self.create_pending && !self.create_members.remove(&id) =>
                {
                    self.create_members.insert(id);
                }
                _ => {}
            },
            Msg::CreateTitle(name) => self.create_title = name,
            Msg::SubmitCreate => {
                let title: String = self.create_title.trim().chars().take(128).collect();
                if !self.create_pending && !title.is_empty() {
                    let req = match self.modal {
                        Some(Modal::NewGroup) if !self.create_members.is_empty() => {
                            Request::CreateGroup(
                                self.active,
                                title,
                                self.create_members.iter().copied().collect(),
                            )
                        }
                        Some(Modal::NewChannel) => Request::CreateChannel(self.active, title),
                        _ => return Task::none(),
                    };
                    self.create_pending = self.send.try_send(req).is_ok();
                    if !self.create_pending {
                        self.status = "创建请求繁忙，请重试".into();
                    }
                }
            }
            Msg::FocusDialogs => {
                self.menu = false;
                if !self.dialogs_visible() {
                    return Task::batch([
                        self.update(Msg::ToggleDetails),
                        operation::focus("dialog-search"),
                    ]);
                }
                return operation::focus("dialog-search");
            }
            Msg::ToggleChatSearch => {
                if self.chat_search.take().is_none() {
                    self.chat_search = Some(String::new());
                    return operation::focus("chat-search");
                }
            }
            Msg::ChatSearch(query) => {
                self.chat_search = Some(query);
                self.chat_search_after = None;
            }
            Msg::FindNext => return self.find_next(),
            Msg::Escape => {
                if !self.preedit {
                    return self.update(if self.lightbox.is_some() {
                        Msg::CloseLightbox
                    } else if self.modal.is_some() {
                        Msg::Dismiss
                    } else if self.plugins.panel.is_some() {
                        Msg::Plugin(PluginMsg::ClosePanel)
                    } else if self.plugins.open {
                        Msg::Plugin(PluginMsg::Close)
                    } else if self.settings.is_some() {
                        Msg::CloseSettings
                    } else if self.menu {
                        Msg::Menu(false)
                    } else if self.chat_search.is_some() {
                        Msg::ToggleChatSearch
                    } else if self.chat.is_some() {
                        Msg::Home
                    } else {
                        return Task::none();
                    });
                }
            }
            Msg::ToggleStreamer => {
                self.set_streamer(!self.cfg.settings.privacy.streamer_mode);
                self.save();
            }
            Msg::Set(setting, on) => {
                self.set(setting, on);
                self.save();
            }
            Msg::Radius(radius) => {
                self.cfg.settings.appearance.bubble_radius = radius;
                self.save();
            }
            Msg::AvatarRadius(radius) => {
                self.cfg.settings.appearance.avatar_radius = radius;
                self.save();
            }
            Msg::StickerSize(size) => {
                self.cfg.settings.appearance.sticker_size = size.clamp(64, 320);
                self.rebuild_rows();
                self.media_sync_sig = None;
                self.sync_media();
                self.save();
            }
            Msg::Port(value) => {
                self.port = value;
                if let Ok(port) = self.port.parse::<u16>()
                    && port != 0
                {
                    self.cfg.settings.proxy.port = port;
                    self.save();
                }
            }
            Msg::Pool(value) => {
                self.cfg.settings.proxy.pool_size = value;
                self.save();
            }
            Msg::Domain(value) => {
                self.domain = value;
                if self
                    .domain
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
                {
                    self.cfg.settings.proxy.fake_tls_domain =
                        (!self.domain.trim().is_empty()).then(|| self.domain.trim().to_owned());
                    self.save();
                }
            }
            Msg::Editor(action) => return self.editor_action(action),
            Msg::Send => self.send_message(),
            Msg::SetReply(id) => {
                self.plugins.pending_send = None;
                self.modal = None;
                let at_bottom = self.offset >= self.limit() - 35.;
                self.reply = Some(id);
                self.quote = if self.cfg.settings.messages.reply_with_quote
                    && !self.cfg.settings.privacy.streamer_mode
                {
                    self.message_body(id)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(96)
                        .collect()
                } else {
                    String::new()
                };
                if at_bottom {
                    return self.jump(self.limit());
                }
            }
            Msg::Quote(value) => {
                if !self.cfg.settings.privacy.streamer_mode {
                    self.plugins.pending_send = None;
                    self.quote = value;
                }
            }
            Msg::ClearReply => {
                self.plugins.pending_send = None;
                self.reply = None;
                self.quote.clear();
            }
            Msg::Reveal(id) => {
                self.revealed.insert(id);
            }
            Msg::Ime(active) => {
                if self.preedit != active && self.mode == Mode::Fixture {
                    println!("fixture ime_preedit={active}");
                }
                self.preedit = active;
                if active {
                    self.plugins.pending_send = None;
                } else {
                    return self.schedule_plugin_input();
                }
            }
            Msg::OpenLightbox(id) => self.open_lightbox(id),
            Msg::CloseLightbox => {
                self.lightbox = None;
                self.media_sync_sig = None;
                self.sync_media();
            }
            Msg::ToggleLightboxZoom => {
                if let Some(lightbox) = &mut self.lightbox {
                    lightbox.zoomed = !lightbox.zoomed;
                }
            }
            Msg::ToggleVideo(id) => return self.toggle_video(id),
            Msg::VideoSeek(id, position) => self.seek_video(id, position),
            Msg::VideoRate(id) => self.cycle_video_rate(id),
            Msg::VideoMute(id) => self.toggle_video_mute(id),
            Msg::VideoVolume(id, volume) => self.set_video_volume(id, volume),
            Msg::ToggleVoice(id) => self.toggle_voice(id),
            Msg::AudioSeek(id, position) => self.seek_voice(id, position),
            Msg::AudioRate(id) => self.cycle_voice_rate(id),
            Msg::AudioStop => self.stop_voice(),
            Msg::SaveMedia(id) => self.save_media(id),
            Msg::ReleaseMemory => {
                release_memory();
                if self.mode == Mode::MediaBenchmark {
                    let snapshot = usage();
                    if self.media_bench.settled_at.is_none() {
                        self.media_bench.settled_at = Some(Instant::now());
                        self.media_bench.settled_cpu = snapshot.cpu_seconds;
                    }
                    println!(
                        "media_bench release_memory rss_mib={:.2}",
                        snapshot.rss as f64 / 1_048_576.
                    );
                }
            }
            Msg::MediaBenchFinish => return self.finish_media_bench(),
            Msg::Screenshot(shot) => {
                if let Some(path) = self.screenshot_path.take() {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let width = shot.size.width;
                    let height = shot.size.height;
                    match image::save_buffer_with_format(
                        &path,
                        &shot.rgba,
                        width,
                        height,
                        image::ColorType::Rgba8,
                        image::ImageFormat::Png,
                    ) {
                        Ok(()) => println!(
                            "media_screenshot path={} width={} height={} bytes={}",
                            path.display(),
                            width,
                            height,
                            shot.rgba.len()
                        ),
                        Err(error) => eprintln!("media_screenshot failed: {error}"),
                    }
                }
                return Task::perform(
                    async {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    },
                    |()| Msg::IdleExit,
                );
            }
            Msg::Fold(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
                self.rebuild_rows();
            }
            Msg::InspectLink(link) => {
                if !self.cfg.settings.privacy.streamer_mode {
                    self.modal = Some(Modal::Link(link));
                }
            }
            Msg::MessageActions(id) => {
                self.modal = Some(Modal::MessageActions(id));
                self.query_plugin_menu(id);
            }
            Msg::CopyLink => {
                if let Some(link) = self.take_link() {
                    self.status = "已复制经确认的链接".into();
                    return iced::clipboard::write(link.url);
                }
            }
            Msg::OpenLink => {
                if let Some(link) = self.take_link()
                    && !link
                        .flags
                        .contains(&exd_privacy::LinkFlag::UnsupportedScheme)
                {
                    self.request(Request::OpenLink(link.url));
                }
            }
            Msg::OpenMessage(id) => self.modal = Some(Modal::ReadMessage(id)),
            Msg::Edits(id) => {
                if let Some(chat) = self.chat {
                    self.request(Request::Edits(self.active, chat, id));
                }
            }
            Msg::Purge(id) => self.modal = Some(Modal::Purge(id)),
            Msg::PurgeAll => self.modal = Some(Modal::PurgeAll),
            Msg::Forward(id) => self.modal = Some(Modal::Forward(id)),
            Msg::ForwardTo(to) => {
                if let (Some(Modal::Forward(id)), Some(from)) = (self.modal.take(), self.chat) {
                    self.request(Request::Forward {
                        account: self.active,
                        from,
                        id,
                        to,
                    });
                }
            }
            Msg::Confirm => match self.modal.take() {
                Some(Modal::Purge(id)) => {
                    if let Some(chat) = self.chat {
                        self.request(Request::Purge(self.active, chat, id));
                    }
                }
                Some(Modal::PurgeAll) => self.request(Request::PurgeAll(self.active)),
                Some(Modal::Paste(_)) => return self.update(Msg::PasteResult),
                _ => {}
            },
            Msg::Dismiss => {
                self.modal = None;
                self.pending_paste = None;
                self.input_warning = false;
            }
            Msg::PasteResult => {
                if let Some((_, text)) = self.pending_paste.take() {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(text)));
                    self.plugins.pending_send = None;
                    self.input_warning = false;
                    return self.schedule_plugin_input();
                }
                self.input_warning = false;
            }
            Msg::SetHidden(id, hidden) => {
                if let Some(chat) = self.chat {
                    self.request(Request::SetTopicHidden(self.active, chat, id, hidden));
                }
            }
            Msg::RadarText(value) => self.radar_text = value,
            Msg::RadarMode(mode) => self.radar_mode = mode,
            Msg::RadarScope(scope) => self.radar_scope = scope,
            Msg::SaveRadar => {
                let rules = self
                    .radar_text
                    .split([',', '\n'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| RadarRule {
                        keyword: s.into(),
                        mode: self.radar_mode,
                        scope: self.radar_scope,
                    })
                    .collect();
                self.request(Request::SetRadar(self.active, rules));
            }
            Msg::ApiId(value) => self.api_id = value,
            Msg::ApiHash(value) => self.api_hash = value,
            Msg::SubmitKeys => {
                if let Ok(id) = self.api_id.trim().parse() {
                    match ApiCredentials::new(id, std::mem::take(&mut self.api_hash)) {
                        Ok(keys) => self.request(Request::Credentials(self.active, keys)),
                        Err(_) => self.status = "请输入应用 ID 和 32 位十六进制哈希".into(),
                    }
                }
            }
            Msg::AuthInput(value) => self.auth_input = value,
            Msg::SubmitAuth => {
                let value = std::mem::take(&mut self.auth_input);
                if !value.is_empty() {
                    let login = match self.auth {
                        AuthState::WaitPhoneNumber => Some(Login::Phone(value)),
                        AuthState::WaitCode => Some(Login::Code(value)),
                        AuthState::WaitEmailAddress => Some(Login::Email(value)),
                        AuthState::WaitEmailCode => Some(Login::EmailCode(value)),
                        AuthState::WaitPassword { .. } => Some(Login::Password(value)),
                        _ => None,
                    };
                    if let Some(login) = login {
                        self.request(Request::Authorize(self.active, login));
                    }
                }
            }
            Msg::Qr => self.request(Request::Authorize(self.active, Login::Qr)),
            Msg::UsePhoneLogin => self.request(Request::UsePhoneLogin(self.active)),
            Msg::ExportPreset => {
                match SettingsPreset::capture("exDesktop".into(), &self.cfg).export() {
                    Ok(json) => {
                        self.status = "脱敏预设已复制".into();
                        return iced::clipboard::write(json);
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
            Msg::ImportPreset => return iced::clipboard::read().map(Msg::ImportPresetResult),
            Msg::ImportPresetResult(Some(value)) => {
                let plugins = self.cfg.settings.plugins.clone();
                match SettingsPreset::import(&value).and_then(|preset| preset.apply(&mut self.cfg))
                {
                    Ok(()) => {
                        self.cfg.settings.plugins = plugins;
                        self.set_streamer(self.cfg.settings.privacy.streamer_mode);
                        self.port = self.cfg.settings.proxy.port.to_string();
                        self.domain = self
                            .cfg
                            .settings
                            .proxy
                            .fake_tls_domain
                            .clone()
                            .unwrap_or_default();
                        self.save();
                    }
                    Err(_) => self.status = "剪贴板中的预设无效".into(),
                }
            }
            Msg::ImportPresetResult(None) => {}
        }
        Task::none()
    }

    fn backend(&mut self, update: Update) -> Task<Msg> {
        match update {
            Update::Plugin(update) => return self.plugin_backend(update),
            Update::HostUi(context, action, reply) => {
                return self.plugin_host_ui(context, action, reply);
            }
            Update::Accounts(accounts, active) => {
                self.accounts = accounts;
                self.active = active;
            }
            Update::NeedsCredentials(id) if id == self.active => {
                self.keys_needed = true;
                self.status = "等待应用凭据".into();
            }
            Update::Authorization(id, state) if id == self.active => {
                self.keys_needed = false;
                self.auth = state;
                self.auth_input.clear();
                self.status = if self.auth == AuthState::Ready {
                    "已连接"
                } else {
                    "等待授权"
                }
                .into();
            }
            Update::Profile(id, profile) if id == self.active => self.profile = Some(profile),
            Update::OpenChat(id, chat) if id == self.active => {
                self.modal = None;
                self.create_pending = false;
                let chat = Arc::unwrap_or_clone(chat);
                let target = chat.id;
                self.index.insert(chat);
                self.rebuild_dialogs();
                return self.update(Msg::Open(target));
            }
            Update::Contacts(id, seq, contacts) if id == self.active && seq == self.seq => {
                self.contacts = contacts;
            }
            Update::CreateFailed(id) if id == self.active => {
                self.status = "创建失败，请检查标题和权限后重试".into();
                self.create_pending = false;
            }
            Update::Native(id, event) if id == self.active => {
                self.index.apply(&event);
                if let Event::ChatOnlineMembers {
                    chat_id,
                    online_member_count,
                } = &*event
                    && self.chat == Some(*chat_id)
                {
                    self.online_members = Some(*online_member_count);
                }
                if matches!(
                    &*event,
                    Event::NewChat { .. }
                        | Event::ChatPosition { .. }
                        | Event::ChatLastMessage { .. }
                        | Event::ChatReadInbox { .. }
                        | Event::ChatUnreadMentions { .. }
                        | Event::ChatFolders { .. }
                ) {
                    self.rebuild_dialogs();
                }
            }
            Update::Chats(id, chats) if id == self.active => {
                for chat in &*chats {
                    self.index.insert(chat.clone());
                }
                self.rebuild_dialogs();
            }
            Update::History(page)
                if page.account == self.active
                    && (self.chat == Some(page.chat) || self.mode != Mode::Live) =>
            {
                self.chat = Some(page.chat);
                return self.history_page(page);
            }
            Update::Details(id, chat, details) if id == self.active && self.chat == Some(chat) => {
                self.details = Some(details)
            }
            Update::Edits(id, chat, message, versions)
                if id == self.active && self.chat == Some(chat) =>
            {
                self.modal = Some(Modal::Versions(message, versions))
            }
            Update::Purged(id, chat, message) if id == self.active && self.chat == Some(chat) => {
                self.history.retain(|row| {
                    !matches!(row, HistoryEntry::Deleted(_))
                        || message.is_some_and(|mid| mid != row.message_id())
                });
                self.rebuild_rows();
                self.status = "已移除留存的消息".into();
            }
            Update::PurgedAll(id) if id == self.active => {
                self.history
                    .retain(|row| !matches!(row, HistoryEntry::Deleted(_)));
                self.rebuild_rows();
                self.status = "已清除留存的删除消息".into();
            }
            Update::Paste(id, serial, warning)
                if id == self.active
                    && self
                        .pending_paste
                        .as_ref()
                        .is_some_and(|(seq, _)| *seq == serial) =>
            {
                if let Some(warning) = warning {
                    self.modal = Some(Modal::Paste(warning.kinds));
                    self.input_warning = true;
                } else {
                    return self.update(Msg::PasteResult);
                }
            }
            Update::Proxy(address) => self.proxy = address,
            Update::Saved => self.status = "已保存设置".into(),
            Update::SavedMedia(path) => {
                self.status = if self.cfg.settings.privacy.streamer_mode {
                    "已保存媒体".into()
                } else {
                    format!(
                        "已保存媒体 {}",
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default()
                    )
                };
            }
            Update::MediaAsset(asset) if asset.account == self.active => {
                if asset.role == MediaRole::Voice {
                    self.media_bench.saw_voice_asset = true;
                }
                self.media_errors.remove(&(asset.message_id, asset.role));
                self.media_assets
                    .insert((asset.message_id, asset.role), asset);
            }
            Update::MediaError {
                account,
                message_id,
                role,
                reason,
            } if account == self.active => {
                self.media_errors.insert((message_id, role), reason);
                if role == MediaRole::Voice
                    && self
                        .audio
                        .as_ref()
                        .is_some_and(|audio| audio.message_id == message_id)
                {
                    self.audio = None;
                }
                if role == MediaRole::Poster
                    && let Some(video) = &mut self.video
                    && video.message_id == message_id
                {
                    video.playing = false;
                }
            }
            Update::MediaProgress {
                account,
                message_id,
                role,
                downloaded,
                total,
                done,
            } if account == self.active => {
                self.media_progress
                    .insert((message_id, role), (downloaded, total));
                if done {
                    self.media_progress.remove(&(message_id, role));
                }
            }
            Update::MediaStats(report) => self.media_stats = report,
            Update::VideoFrame {
                account,
                message_id,
                frame,
            } if account == self.active => {
                self.media_bench.saw_video_frame = true;
                if self
                    .video
                    .as_ref()
                    .is_some_and(|video| video.message_id == message_id)
                {
                    if let Some(video) = &mut self.video {
                        video.position = frame.info.pts;
                    }
                    self.video_frames.insert(message_id, frame);
                }
            }
            Update::VideoState(state) if state.account == self.active => {
                self.apply_video_state(state);
            }
            Update::AudioState(state) if state.account == self.active => {
                self.apply_audio_state(state);
            }
            Update::Status(message) => {
                self.status = message;
                self.page_requested = false;
            }
            Update::Stopped => {
                if let Some(window) = self.window {
                    return window::close(window);
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn window_event(&mut self, id: window::Id, event: window::Event) -> Task<Msg> {
        match event {
            window::Event::Opened { size, .. } => {
                self.window = Some(id);
                self.size = size;
                self.viewport = size.height;
                self.dialog_height = (size.height - 52.).max(0.);
                if self.mode == Mode::Live || self.scene.is_plugin() {
                    self.request(Request::Plugin(crate::bridge::PluginRequest::Refresh));
                }
                if self.mode == Mode::Benchmark {
                    return window::set_mode(id, window::Mode::Fullscreen);
                }
                if let Some(delay) = self.idle_exit {
                    return Task::perform(async move { tokio::time::sleep(delay).await }, |()| {
                        Msg::IdleExit
                    });
                }
            }
            window::Event::Resized(size) => {
                self.size = size;
                self.viewport = size.height;
                self.dialog_height = (size.height - 52.).max(0.);
                self.rebuild_rows();
                self.offset = self.offset.min(self.limit());
                self.media_sync_sig = None;
                self.sync_media();
            }
            window::Event::Focused if self.mode != Mode::MediaBenchmark => {
                self.set_foreground(true);
            }
            window::Event::Unfocused if self.mode != Mode::MediaBenchmark => {
                if !self.capture_mode {
                    self.set_foreground(false);
                }
            }
            window::Event::FileDropped(path) if self.plugins.open => {
                if self.plugins.panel.is_none()
                    || matches!(self.plugins.panel, Some(PluginPanel::Import))
                {
                    self.inspect_plugin_file(path);
                }
            }
            window::Event::CloseRequested => return self.stop(),
            _ => {}
        }
        Task::none()
    }

    fn stop(&mut self) -> Task<Msg> {
        if !self.closing {
            self.closing = true;
            if let Some(id) = self.window {
                let sender = self.send.clone();
                return Task::perform(
                    async move {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(2),
                            sender.send(Request::Shutdown),
                        )
                        .await;
                        tokio::time::sleep(Duration::from_secs(12)).await;
                        id
                    },
                    |_| Msg::Backend(Update::Stopped),
                );
            }
        }
        Task::none()
    }

    fn tick(&mut self, at: Instant) -> Task<Msg> {
        if self.mode == Mode::Benchmark && self.history.len() >= 10_000 {
            let end = self.limit();
            let visible = self
                .heights
                .window(self.offset, self.viewport, 180.)
                .indices
                .len();
            return match self.bench.step(at, end, visible) {
                Step::Scroll(y) => {
                    self.offset = y;
                    scroll(HISTORY, y)
                }
                Step::Toggle => {
                    self.cfg.settings.appearance.gpu_blur = true;
                    Task::none()
                }
                Step::Done => self.stop(),
            };
        }
        let dt = self.media_last.map_or(0., |last| {
            at.saturating_duration_since(last).as_secs_f32().min(0.2)
        });
        self.media_last = Some(at);
        let mut task = Task::none();
        if self.mode == Mode::MediaBenchmark && self.foreground && self.history.len() >= 200 {
            task = self.media_bench_tick(at);
        }
        if self.screenshot_path.is_some()
            && !self.screenshot_requested
            && self.window.is_some()
            && self.auth == AuthState::Ready
            && (self.chat.is_some() || self.scene.is_plugin())
        {
            let started = *self.screenshot_started.get_or_insert(at);
            let loaded = |id: i64, role: MediaRole| {
                self.media_assets.contains_key(&(id, role))
                    || self.media_errors.contains_key(&(id, role))
            };
            let ready = match self.scene {
                crate::FixtureScene::Plugins => self.plugins.loaded,
                crate::FixtureScene::PluginAudit => {
                    self.plugins.loaded && self.plugins.audit_loaded
                }
                crate::FixtureScene::PluginChat | crate::FixtureScene::PluginHistory => {
                    self.plugins.loaded
                        && self.chat.is_some()
                        && self
                            .plugins
                            .decorations
                            .values()
                            .any(|badges| !badges.is_empty())
                }
                crate::FixtureScene::PluginStreamer => self.plugins.loaded && self.chat.is_some(),
                crate::FixtureScene::MediaStreamer => true,
                crate::FixtureScene::MediaLightbox => {
                    self.lightbox.is_some()
                        && loaded(237, MediaRole::Original)
                        && loaded(238, MediaRole::Sticker)
                        && loaded(239, MediaRole::Poster)
                        && loaded(240, MediaRole::Voice)
                }
                _ => {
                    loaded(237, MediaRole::Full)
                        && loaded(238, MediaRole::Sticker)
                        && loaded(239, MediaRole::Poster)
                        && loaded(240, MediaRole::Voice)
                }
            };
            if (ready && at.saturating_duration_since(started) >= Duration::from_millis(700))
                || at.saturating_duration_since(started) >= Duration::from_secs(7)
            {
                self.screenshot_requested = true;
                if let Some(id) = self.window {
                    task = Task::batch([task, window::screenshot(id).map(Msg::Screenshot)]);
                }
            }
        }
        if self.foreground {
            if !self.active_animations.is_empty() && dt > 0. {
                self.animation_ms = (self.animation_ms + (dt * 1000.) as u32) % 60_000;
            }
            if let Some(video) = &mut self.video
                && video.playing
                && dt > 0.
            {
                video.position = (video.position + f64::from(dt) * f64::from(video.rate))
                    .min(video.duration.max(0.1));
            }
            let mut finished_voice = false;
            if let Some(audio) = &mut self.audio
                && audio.playing
                && dt > 0.
            {
                audio.position = (audio.position + f64::from(dt) * f64::from(audio.rate))
                    .min(audio.duration.max(0.1));
                finished_voice = audio.position >= audio.duration.max(0.1) - 0.01;
            }
            if finished_voice {
                self.audio = None;
                self.request(Request::MediaControl(MediaControl::StopVoice));
            }
        }
        if let Some(goal) = self.goal {
            self.offset += (goal - self.offset) * 0.28;
            if (goal - self.offset).abs() < 1. {
                self.goal = None;
                self.offset = goal;
            }
            self.sync_media();
            return Task::batch([task, scroll(HISTORY, self.offset)]);
        }
        task
    }

    fn media_bench_tick(&mut self, at: Instant) -> Task<Msg> {
        if self.media_bench.started.is_none() {
            self.media_bench.started = Some(at);
            self.media_bench.last_tick = Some(at);
            self.media_bench.last_offset = 0.;
        }
        let started = self.media_bench.started.unwrap_or(at);
        if self.media_bench.phase == 0 {
            if !self.media_bench.video_started
                && let Some(id) = self.visible_round_video()
            {
                self.media_bench.video_started = true;
                let _ = self.toggle_video(id);
            }
            if !self.media_bench.audio_started
                && let Some(id) = self.visible_voice()
            {
                self.media_bench.audio_started = true;
                self.toggle_voice(id);
            }
            let elapsed = at.saturating_duration_since(started);
            let playback_ready = self.media_bench.saw_video_frame
                && self.media_bench.saw_voice_asset
                && elapsed >= Duration::from_millis(900);
            if playback_ready || elapsed >= Duration::from_secs(5) {
                self.media_bench.phase = 1;
                self.media_bench.last_tick = Some(at);
            }
            return Task::none();
        }
        if self.media_bench.phase == 1 {
            let dt = at
                .saturating_duration_since(self.media_bench.last_tick.unwrap_or(at))
                .as_secs_f32()
                .min(0.1);
            self.media_bench.last_tick = Some(at);
            let total = self.heights.total();
            let limit = self.limit();
            let speed = (total / 16.0).clamp(1600., 3600.);
            self.offset = (self.offset + speed * dt).min(limit);
            self.media_bench.last_offset = self.offset;
            self.sync_media();
            if self.offset >= limit - 0.5 {
                let snapshot = usage();
                self.media_bench.phase = 2;
                self.media_bench.rss_before_bg = snapshot.rss;
                self.media_bench.cpu_before_bg = snapshot.cpu_seconds;
                self.media_bench.peak_before_bg = snapshot.peak;
                self.media_bench.bg_started = Some(at);
                self.set_foreground(false);
                let mut tasks = vec![
                    Task::perform(
                        async {
                            tokio::time::sleep(Duration::from_millis(650)).await;
                        },
                        |()| Msg::ReleaseMemory,
                    ),
                    Task::perform(
                        async {
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        },
                        |()| Msg::MediaBenchFinish,
                    ),
                    scroll(HISTORY, self.offset),
                ];
                if let Some(id) = self.window {
                    tasks.push(window::minimize(id, true));
                }
                return Task::batch(tasks);
            }
            return scroll(HISTORY, self.offset);
        }
        Task::none()
    }

    fn finish_media_bench(&mut self) -> Task<Msg> {
        release_memory();
        let current = usage();
        let now = Instant::now();
        let started = self
            .media_bench
            .settled_at
            .or(self.media_bench.bg_started)
            .unwrap_or(now);
        let cpu_start = if self.media_bench.settled_at.is_some() {
            self.media_bench.settled_cpu
        } else {
            self.media_bench.cpu_before_bg
        };
        let elapsed = now.saturating_duration_since(started).as_secs_f64();
        let cpu_pct = if elapsed > 0. {
            (current.cpu_seconds - cpu_start).max(0.) * 100. / elapsed
        } else {
            0.
        };
        let rss_before = self.media_bench.rss_before_bg;
        let rss_after = current.rss;
        let peak = current.peak.max(self.media_bench.peak_before_bg);
        let drop = rss_before.saturating_sub(rss_after) as f64 / 1_048_576.;
        let stats = self.media_stats;
        println!(
            "media_bench messages={} peak_rss_mib={:.2} rss_before_bg_mib={:.2} rss_after_bg_mib={:.2} rss_drop_mib={:.2} cache_peak_bytes={} cache_limit_bytes={} cache_bytes={} cache_evictions={} disk_bytes={} active_video={} active_audio={} video_frames={} voice_decoded={} background_cpu_pct={:.3}",
            240,
            peak as f64 / 1_048_576.,
            rss_before as f64 / 1_048_576.,
            rss_after as f64 / 1_048_576.,
            drop,
            stats.peak,
            stats.limit,
            stats.bytes,
            stats.evictions,
            stats.disk_bytes,
            stats.active_video,
            stats.active_audio,
            self.media_bench.saw_video_frame,
            self.media_bench.saw_voice_asset,
            cpu_pct,
        );
        self.media_bench.phase = 3;
        self.stop()
    }

    fn visible_ids(&self) -> Vec<i64> {
        let virtual_offset = (self.offset - HISTORY_TOP).max(0.);
        let visible = self.heights.window(virtual_offset, self.viewport, 80.);
        visible
            .indices
            .filter_map(|index| {
                self.row_indices
                    .get(index)
                    .and_then(|&row| self.history.get(row))
                    .map(HistoryEntry::message_id)
            })
            .collect()
    }

    pub(crate) fn on_screen_ids(&self) -> Vec<i64> {
        let virtual_offset = (self.offset - HISTORY_TOP).max(0.);
        let visible = self.heights.window(virtual_offset, self.viewport, 0.);
        visible
            .indices
            .filter_map(|index| {
                self.row_indices
                    .get(index)
                    .and_then(|&row| self.history.get(row))
                    .map(HistoryEntry::message_id)
            })
            .collect()
    }

    fn visible_round_video(&self) -> Option<i64> {
        self.visible_ids().into_iter().find(|&id| {
            self.message(id).is_some_and(|message| {
                media_layout::source(message)
                    .is_some_and(|source| source.kind == crate::bridge::MediaKind::RoundVideo)
            })
        })
    }

    fn visible_voice(&self) -> Option<i64> {
        self.visible_ids().into_iter().find(|&id| {
            self.message(id).is_some_and(|message| {
                media_layout::source(message)
                    .is_some_and(|source| source.kind == crate::bridge::MediaKind::Voice)
            })
        })
    }

    pub(crate) fn message(&self, id: i64) -> Option<&exd_proto::Message> {
        let &index = self.history_by_id.get(&id)?;
        match self.history.get(index)? {
            HistoryEntry::Live { message, .. } => Some(message.as_ref()),
            HistoryEntry::Deleted(_) => None,
        }
    }

    fn sync_media(&mut self) {
        self.sync_plugin_decorations();
        let ordered = self.visible_ids();
        let lightbox_id = self
            .lightbox
            .as_ref()
            .map_or(0, |lightbox| lightbox.message_id);
        let mask = self.streamer().active;
        let sticker_size = self.cfg.settings.appearance.sticker_size;
        let signature = (
            self.active,
            self.foreground,
            sticker_size,
            mask,
            lightbox_id,
            ordered.clone(),
        );
        if self.media_sync_sig.as_ref() == Some(&signature) {
            return;
        }
        self.media_sync_sig = Some(signature);
        if !self.foreground {
            self.media_assets.clear();
            self.video_frames.clear();
            self.media_errors.clear();
            self.media_progress.clear();
            self.active_animations.clear();
            self.request(Request::MediaSync(MediaSync {
                account: self.active,
                foreground: false,
                cache_bytes: self.media_cache_bytes(),
                save_folder: self.cfg.save_folder.clone(),
                visible: Vec::new(),
            }));
            return;
        }
        if mask {
            self.media_assets.clear();
            self.video_frames.clear();
            self.media_errors.clear();
            self.media_progress.clear();
            self.active_animations.clear();
            if self.video.is_some() || self.audio.is_some() {
                self.video = None;
                self.audio = None;
                self.request(Request::MediaControl(MediaControl::StopAll));
            }
            self.request(Request::MediaSync(MediaSync {
                account: self.active,
                foreground: true,
                cache_bytes: self.media_cache_bytes(),
                save_folder: self.cfg.save_folder.clone(),
                visible: Vec::new(),
            }));
            return;
        }
        let mut keep = ordered.clone();
        if lightbox_id != 0 && !keep.contains(&lightbox_id) {
            keep.push(lightbox_id);
        }
        let keep_set: HashSet<i64> = keep.iter().copied().collect();
        let mut asks = Vec::new();
        for &id in &keep {
            if let Some(message) = self.message(id)
                && let Some(ask) = media_layout::ask(message, sticker_size, lightbox_id == id)
            {
                asks.push(ask);
            }
        }
        self.active_animations.clear();
        for id in &ordered {
            if let Some(message) = self.message(*id)
                && media_layout::animation_candidate(&message.content)
                && !self.active_animations.contains(id)
            {
                self.active_animations.push(*id);
                if self.active_animations.len() >= 8 {
                    break;
                }
            }
        }
        if self
            .video
            .as_ref()
            .is_some_and(|video| !keep_set.contains(&video.message_id))
        {
            self.stop_video();
        }
        let audio_id = self
            .audio
            .as_ref()
            .filter(|audio| audio.playing)
            .map(|audio| audio.message_id);
        self.media_assets.retain(|&(message_id, role), _| {
            keep_set.contains(&message_id)
                || audio_id == Some(message_id) && role == MediaRole::Voice
        });
        self.media_errors
            .retain(|&(message_id, _), _| keep_set.contains(&message_id));
        self.media_progress
            .retain(|&(message_id, _), _| keep_set.contains(&message_id));
        self.video_frames
            .retain(|message_id, _| keep_set.contains(message_id));
        self.request(Request::MediaSync(MediaSync {
            account: self.active,
            foreground: true,
            cache_bytes: self.media_cache_bytes(),
            save_folder: self.cfg.save_folder.clone(),
            visible: asks,
        }));
    }

    fn media_cache_bytes(&self) -> usize {
        usize::try_from(self.cfg.settings.media_cache_mib)
            .unwrap_or(64)
            .saturating_mul(1024 * 1024)
            .max(64 * 1024)
    }

    fn set_foreground(&mut self, foreground: bool) {
        if self.foreground == foreground {
            return;
        }
        self.foreground = foreground;
        self.media_sync_sig = None;
        if !foreground {
            self.media_assets.clear();
            self.video_frames.clear();
            self.media_errors.clear();
            self.media_progress.clear();
            self.active_animations.clear();
            self.animation_ms = 0;
            self.media_last = None;
            if self.video.take().is_some() {
                self.request(Request::MediaControl(MediaControl::StopVideo));
            }
            if let Some(audio) = &mut self.audio {
                audio.playing = false;
            }
            self.request(Request::MediaControl(MediaControl::PauseVoice));
            self.sync_media();
        } else {
            self.media_last = Some(Instant::now());
            self.sync_media();
        }
    }

    fn open_lightbox(&mut self, id: i64) {
        if self.streamer().active {
            return;
        }
        let Some(message) = self.message(id) else {
            return;
        };
        if media_layout::source(message).is_none() {
            return;
        }
        self.lightbox = Some(Lightbox {
            message_id: id,
            zoomed: false,
        });
        self.media_sync_sig = None;
        self.sync_media();
    }

    fn save_media(&mut self, id: i64) {
        if self.streamer().active {
            return;
        }
        let Some(message) = self.message(id) else {
            return;
        };
        let Some(source) = media_layout::source(message) else {
            return;
        };
        if source.primary.local_path.is_none() {
            self.status = "媒体尚未下载完成".into();
            return;
        }
        self.request(Request::MediaSave(MediaSave {
            account: self.active,
            message_id: id,
            source: source.primary.local_path,
            file_name: source.file_name,
        }));
    }

    fn toggle_video(&mut self, id: i64) -> Task<Msg> {
        if self.streamer().active {
            return Task::none();
        }
        if let Some(video) = &mut self.video
            && video.message_id == id
        {
            video.playing = !video.playing;
            if video.playing {
                if video.position >= video.duration - 0.03 {
                    video.position = 0.;
                    let rate = video.rate;
                    let volume = video.volume;
                    let muted = video.muted;
                    let account = video.account;
                    let Some(message) = self.message(id) else {
                        return Task::none();
                    };
                    let Some(source) = media_layout::source(message) else {
                        return Task::none();
                    };
                    self.video_frames.remove(&id);
                    self.media_last = Some(Instant::now());
                    self.request(Request::MediaControl(MediaControl::PlayVideo {
                        account,
                        message_id: id,
                        path: source.primary.local_path,
                        file_id: source.primary.file_id,
                        unique_id: source.primary.unique_id,
                        start: 0.,
                        rate,
                        volume,
                        muted,
                    }));
                } else {
                    self.request(Request::MediaControl(MediaControl::ResumeVideo));
                }
            } else {
                self.request(Request::MediaControl(MediaControl::PauseVideo));
            }
            self.media_last = Some(Instant::now());
            return Task::none();
        }
        if self.video.is_some() {
            self.stop_video();
        }
        let Some(message) = self.message(id) else {
            return Task::none();
        };
        let Some(source) = media_layout::source(message) else {
            return Task::none();
        };
        let duration = source.duration.max(0.1);
        self.video_frames.remove(&id);
        self.video = Some(VideoUi {
            account: self.active,
            message_id: id,
            playing: true,
            position: 0.,
            duration,
            rate: 1.,
            volume: 1.,
            muted: false,
        });
        self.media_last = Some(Instant::now());
        self.request(Request::MediaControl(MediaControl::PlayVideo {
            account: self.active,
            message_id: id,
            path: source.primary.local_path,
            file_id: source.primary.file_id,
            unique_id: source.primary.unique_id,
            start: 0.,
            rate: 1.,
            volume: 1.,
            muted: false,
        }));
        Task::none()
    }

    fn seek_video(&mut self, id: i64, position: f64) {
        if let Some(video) = &mut self.video
            && video.message_id == id
        {
            video.position = position.clamp(0., video.duration.max(0.1));
            let pos = video.position;
            self.request(Request::MediaControl(MediaControl::SeekVideo {
                message_id: id,
                position: pos,
            }));
        }
    }

    fn cycle_video_rate(&mut self, id: i64) {
        if let Some(video) = &mut self.video
            && video.message_id == id
        {
            video.rate = match video.rate {
                rate if rate < 0.75 => 1.0,
                rate if rate < 1.25 => 1.5,
                rate if rate < 1.75 => 2.0,
                _ => 0.5,
            };
            let rate = video.rate;
            self.request(Request::MediaControl(MediaControl::VideoRate {
                message_id: id,
                rate,
            }));
        }
    }

    fn toggle_video_mute(&mut self, id: i64) {
        if let Some(video) = &mut self.video
            && video.message_id == id
        {
            video.muted = !video.muted;
            let muted = video.muted;
            self.request(Request::MediaControl(MediaControl::VideoMute {
                message_id: id,
                muted,
            }));
        }
    }

    fn set_video_volume(&mut self, id: i64, volume: f32) {
        if let Some(video) = &mut self.video
            && video.message_id == id
        {
            video.volume = volume.clamp(0., 1.);
            let volume = video.volume;
            self.request(Request::MediaControl(MediaControl::VideoVolume {
                message_id: id,
                volume,
            }));
        }
    }

    fn stop_video(&mut self) {
        if let Some(video) = self.video.take() {
            self.video_frames.remove(&video.message_id);
            self.request(Request::MediaControl(MediaControl::StopVideo));
        }
    }

    fn toggle_voice(&mut self, id: i64) {
        if self.streamer().active {
            return;
        }
        if let Some(audio) = &mut self.audio
            && audio.message_id == id
        {
            audio.playing = !audio.playing;
            self.media_last = Some(Instant::now());
            let control = if audio.playing {
                MediaControl::ResumeVoice
            } else {
                MediaControl::PauseVoice
            };
            self.request(Request::MediaControl(control));
            return;
        }
        let Some(message) = self.message(id) else {
            return;
        };
        let Some(source) = media_layout::source(message) else {
            return;
        };
        self.audio = Some(AudioUi {
            message_id: id,
            playing: true,
            position: 0.,
            duration: source.duration.max(0.1),
            rate: 1.,
        });
        self.media_last = Some(Instant::now());
        self.request(Request::MediaControl(MediaControl::PlayVoice {
            account: self.active,
            message_id: id,
            path: source.primary.local_path,
            file_id: source.primary.file_id,
            unique_id: source.primary.unique_id,
            start: 0.,
            rate: 1.,
            volume: 1.,
        }));
    }

    fn seek_voice(&mut self, id: i64, position: f64) {
        if let Some(audio) = &mut self.audio
            && audio.message_id == id
        {
            audio.position = position.clamp(0., audio.duration.max(0.1));
            let position = audio.position;
            self.request(Request::MediaControl(MediaControl::SeekVoice {
                message_id: id,
                position,
            }));
        }
    }

    fn cycle_voice_rate(&mut self, id: i64) {
        if let Some(audio) = &mut self.audio
            && audio.message_id == id
        {
            audio.rate = match audio.rate {
                rate if rate < 1.25 => 1.5,
                rate if rate < 1.75 => 2.0,
                _ => 1.0,
            };
            let rate = audio.rate;
            self.request(Request::MediaControl(MediaControl::VoiceRate {
                message_id: id,
                rate,
            }));
        }
    }

    fn stop_voice(&mut self) {
        if self.audio.take().is_some() {
            self.request(Request::MediaControl(MediaControl::StopVoice));
        }
    }

    fn apply_video_state(&mut self, state: VideoState) {
        if state.message_id == 0 {
            return;
        }
        if let Some(video) = &mut self.video
            && video.message_id == state.message_id
        {
            video.playing = state.playing;
            video.position = state.position;
            video.duration = state.duration.max(0.1);
            video.rate = state.rate;
            video.volume = state.volume;
            video.muted = state.muted;
        }
    }

    fn apply_audio_state(&mut self, state: AudioState) {
        if state.message_id == 0 {
            return;
        }
        if let Some(audio) = &mut self.audio
            && audio.message_id == state.message_id
        {
            audio.playing = state.playing;
            audio.position = state.position;
            audio.duration = state.duration.max(0.1);
            audio.rate = state.rate;
        }
    }

    fn editor_action(&mut self, action: text_editor::Action) -> Task<Msg> {
        if let text_editor::Action::Edit(text_editor::Edit::Paste(text)) = &action
            && self.cfg.settings.privacy.paste_guard
        {
            self.plugins.pending_send = None;
            self.seq = self.seq.wrapping_add(1);
            self.pending_paste = Some((self.seq, text.clone()));
            if self
                .send
                .try_send(Request::CheckPaste(self.active, self.seq, text.clone()))
                .is_err()
            {
                self.pending_paste = None;
                self.status = "粘贴检查未完成，请重试。".into();
            }
            return Task::none();
        }
        let edited = action.is_edit();
        self.editor.perform(action);
        if edited
            && let Some(chat) = self.chat
            && self
                .last_activity
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(4))
        {
            self.last_activity = Some(Instant::now());
            self.request(Request::Typing(self.active, chat));
        }
        if edited {
            self.plugins.pending_send = None;
            self.schedule_plugin_input()
        } else {
            Task::none()
        }
    }

    fn send_message(&mut self) {
        if self.preedit
            || self.pending_paste.is_some()
            || self.auth != AuthState::Ready
            || self.modal.is_some()
            || self.plugins.open
            || self.settings.is_some()
            || self.plugins.pending_send.is_some()
        {
            return;
        }
        let Some(chat_id) = self.chat else { return };
        let body = self.editor.text();
        let body = body.trim_end();
        if body.trim().is_empty() {
            return;
        }
        let reply_to = self.reply.map(|message_id| {
            let quote = (!self.quote.is_empty())
                .then(|| self.message_body(message_id).find(&self.quote))
                .flatten()
                .and_then(|start| {
                    i32::try_from(
                        self.message_body(message_id)[..start]
                            .encode_utf16()
                            .count(),
                    )
                    .ok()
                })
                .map(|position| exd_proto::Quote {
                    text: self.quote.clone(),
                    position,
                });
            ReplyTo { message_id, quote }
        });
        let send = SendText {
            chat_id,
            topic: self
                .reply
                .and_then(|id| self.history_by_id.get(&id))
                .and_then(|&idx| match &self.history[idx] {
                    HistoryEntry::Live { message, .. } => message.topic_id,
                    _ => None,
                }),
            reply_to,
            text: body.to_owned(),
        };
        if self.plugin_hooks_active() {
            self.prepare_plugin_send(send);
        } else {
            self.submit_send(send);
        }
    }

    fn submit_send(&mut self, send: SendText) {
        if self.send.try_send(Request::Send(self.active, send)).is_ok() {
            self.editor = text_editor::Content::new();
            self.reply = None;
            self.quote.clear();
        } else {
            self.status = "发送队列繁忙，草稿已保留".into();
        }
    }

    fn set(&mut self, setting: Setting, value: bool) {
        let a = &mut self.cfg.settings.appearance;
        let p = &mut self.cfg.settings.privacy;
        match setting {
            Setting::Dark => a.dark = value,
            Setting::Md3 => a.md3 = value,
            Setting::Expressive => a.expressive = value,
            Setting::Home => a.home_screen = value,
            Setting::Blur => a.gpu_blur = value,
            Setting::Smooth => a.smooth_scroll = value,
            Setting::Proxy => self.cfg.settings.proxy.enabled = value,
            Setting::HidePhone => p.hide_phone = value,
            Setting::ShowIds => p.show_ids = value,
            Setting::Ayu => p.ayu_features = value,
            Setting::TranslucentDeleted => p.translucent_deleted = value,
            Setting::Read => p.ghost_read = value,
            Setting::Typing => p.ghost_typing = value,
            Setting::Stories => p.ghost_stories = value,
            Setting::Online => p.ghost_online = value,
            Setting::Offline => p.ghost_offline = value,
            Setting::Deleted => p.keep_deleted = value,
            Setting::Edits => p.edit_history = value,
            Setting::Radar => p.keyword_radar = value,
            Setting::Flood => p.collapse_flood = value,
            Setting::Ads => p.block_ads = value,
            Setting::Ttl => p.save_ttl = value,
            Setting::Paste => p.paste_guard = value,
            Setting::QuoteReply => self.cfg.settings.messages.reply_with_quote = value,
            Setting::Counter => self.cfg.settings.messages.character_counter = value,
        }
        if matches!(setting, Setting::Flood | Setting::Deleted | Setting::Ayu) {
            self.rebuild_rows();
        }
    }

    fn set_streamer(&mut self, enabled: bool) {
        self.cfg.settings.privacy.streamer_mode = enabled;
        if enabled {
            self.plugins.clear_chat();
            if !self.plugins.installing {
                let _ = self.plugin_message(PluginMsg::ClosePanel);
            }
            self.quote.clear();
            self.status = "主播模式已开启".into();
            self.chat_search = None;
            self.lightbox = None;
            self.video = None;
            self.audio = None;
            self.media_assets.clear();
            self.video_frames.clear();
            self.active_animations.clear();
            self.media_sync_sig = None;
            self.request(Request::MediaControl(MediaControl::StopAll));
            self.sync_media();
            if matches!(self.modal, Some(Modal::Link(_) | Modal::PluginLink(..))) {
                self.modal = None;
            }
        } else {
            self.media_sync_sig = None;
            self.sync_media();
        }
    }

    fn take_link(&mut self) -> Option<Link> {
        match self.modal.take() {
            Some(Modal::Link(link)) => Some(link),
            Some(Modal::PluginLink(link, context)) if self.host_ui_current(&context) => Some(link),
            _ => None,
        }
    }

    fn host_ui_current(&self, context: &exd_plugins::HostContext) -> bool {
        context.is_current()
            && context.account == self.active
            && self.chat == Some(context.chat)
            && !self.streamer().active
    }

    fn plugin_host_ui(
        &mut self,
        context: exd_plugins::HostContext,
        action: crate::bridge::HostUiAction,
        reply: crate::bridge::HostUiReply,
    ) -> Task<Msg> {
        use crate::bridge::HostUiAction;
        use exd_plugins::HostFailure;

        if !reply.pending() || !self.host_ui_current(&context) {
            reply.complete(Err(HostFailure::StaleContext));
            return Task::none();
        }
        match action {
            HostUiAction::ReadClipboard => iced::clipboard::read().map(move |text| {
                let result = if !context.is_current() {
                    Err(HostFailure::StaleContext)
                } else if text
                    .as_ref()
                    .is_some_and(|value| value.len() > exd_plugins::HOST_BODY_LIMIT)
                {
                    Err(HostFailure::Limit)
                } else {
                    Ok(text)
                };
                reply.complete(result);
                Msg::Clock
            }),
            HostUiAction::WriteClipboard(text) => iced::clipboard::write(text.clone()).chain(
                iced::clipboard::read().map(move |written| {
                    reply.complete(if written.as_deref() == Some(&text) {
                        Ok(None)
                    } else {
                        Err(HostFailure::Failed)
                    });
                    Msg::Clock
                }),
            ),
            HostUiAction::ConfirmLink(url) => {
                if self.modal.is_none() {
                    self.modal = Some(Modal::PluginLink(
                        Link {
                            url,
                            flags: Vec::new(),
                        },
                        context,
                    ));
                    reply.complete(Ok(None));
                } else {
                    reply.complete(Err(HostFailure::StaleContext));
                }
                Task::none()
            }
        }
    }

    fn save(&mut self) {
        self.request(Request::SaveConfig(Box::new(self.cfg.clone())));
    }

    fn rebuild_dialogs(&mut self) {
        let term = self.search.to_lowercase();
        self.unread = self.index.unread_summary();
        self.dialog_unread = 0;
        self.dialog_ids = self
            .index
            .ordered(self.folder)
            .into_iter()
            .filter(|c| self.filter.matches(c))
            .filter(|c| term.is_empty() || c.title.to_lowercase().contains(&term))
            .inspect(|c| self.dialog_unread += usize::from(c.unread_count > 0))
            .map(|c| c.id)
            .collect();
    }

    fn clear_history(&mut self) {
        self.plugins.clear_chat();
        self.pending_paste = None;
        self.input_warning = false;
        if self.video.take().is_some() || self.audio.take().is_some() {
            self.request(Request::MediaControl(MediaControl::StopAll));
        }
        self.lightbox = None;
        self.media_assets.clear();
        self.video_frames.clear();
        self.media_errors.clear();
        self.media_progress.clear();
        self.active_animations.clear();
        self.media_sync_sig = None;
        self.history.clear();
        self.folds.clear();
        self.expanded.clear();
        self.revealed.clear();
        self.reply = None;
        self.quote.clear();
        self.preedit = false;
        self.chat_search = None;
        self.chat_search_after = None;
        self.editor = text_editor::Content::new();
        self.offset = 0.;
        self.goal = None;
        self.history_end = false;
        self.page_requested = false;
        self.rebuild_rows();
    }

    fn history_page(&mut self, page: Arc<HistoryPage>) -> Task<Msg> {
        self.plugins.reset_decorations();
        let old_offset = self.offset;
        let old_total = self.heights.total();
        let anchor = self
            .row_indices
            .get(self.heights.window(self.offset, 1., 0.).indices.start)
            .map(|&i| self.history[i].message_id());
        let page = Arc::unwrap_or_clone(page);
        self.page_requested = false;
        self.history_end |= page.end_reached;
        if page.append {
            let mut rows: BTreeMap<_, _> = std::mem::take(&mut self.history)
                .into_iter()
                .map(|row| (row.message_id(), row))
                .collect();
            rows.extend(page.rows.into_iter().map(|r| (r.message_id(), r)));
            self.folds
                .extend(page.folds.into_iter().map(|f| (f.first_id, f)));
            self.history = rows.into_values().collect();
        } else {
            self.history = page.rows;
            self.folds = page.folds.into_iter().map(|f| (f.first_id, f)).collect();
            self.history_end = page.end_reached;
        }
        self.history.sort_by_key(|r| (r.sent_at(), r.message_id()));
        self.rebuild_rows();
        self.offset = if !page.append || old_total - old_offset - self.viewport < 40. {
            self.limit()
        } else if let Some(id) = anchor {
            self.row_indices
                .iter()
                .position(|&i| self.history[i].message_id() == id)
                .map_or(old_offset, |n| self.heights.offset(n))
        } else {
            old_offset
        };
        if self.mode == Mode::MediaBenchmark {
            self.offset = 0.;
        }
        if !page.append
            && self.mode == Mode::Live
            && let Some(row) = self.history.last()
        {
            self.request(Request::Read(
                self.active,
                page.chat,
                row.message_id(),
                false,
            ));
        }
        if self.scene == crate::FixtureScene::MediaLightbox
            && !self.media_scene_done
            && self.message(237).is_some()
        {
            self.media_scene_done = true;
            self.open_lightbox(237);
        } else {
            self.media_sync_sig = None;
            self.sync_media();
        }
        scroll(HISTORY, self.offset)
    }

    pub fn message_body(&self, id: i64) -> &str {
        self.history_by_id
            .get(&id)
            .and_then(|&idx| self.history.get(idx))
            .map(row_text)
            .unwrap_or_default()
    }

    pub fn bubble_width(&self) -> f32 {
        let columns = NAV_WIDTH
            + if self.dialogs_visible() {
                DIALOG_WIDTH
            } else {
                0.
            }
            + if self.show_details { DETAILS_WIDTH } else { 0. };
        ((self.size.width - columns - 30.) * 0.79).clamp(152., 575.)
    }

    pub fn dialogs_visible(&self) -> bool {
        !self.show_details || self.size.width >= 1000. || self.chat.is_none()
    }

    pub fn composer_height(&self) -> f32 {
        if self.reply.is_some() { 98. } else { 62. }
    }

    pub fn history_bottom(&self) -> f32 {
        self.composer_height() + 17.
    }

    fn find_next(&mut self) -> Task<Msg> {
        let Some(query) = self
            .chat_search
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
        else {
            return Task::none();
        };
        let query = query.to_lowercase();
        let start = self.chat_search_after.and_then(|id| {
            self.row_indices
                .iter()
                .position(|&i| self.history[i].message_id() == id)
        });
        let first = start.map_or(0, |i| i + 1);
        let found = (first..self.row_indices.len()).chain(0..first).find(|&i| {
            row_text(&self.history[self.row_indices[i]])
                .to_lowercase()
                .contains(&query)
        });
        if let Some(i) = found {
            self.chat_search_after = Some(self.history[self.row_indices[i]].message_id());
            self.jump(self.heights.offset(i))
        } else {
            Task::none()
        }
    }

    pub fn rebuild_rows(&mut self) {
        self.row_indices.clear();
        self.history_by_id.clear();
        let mut hidden_until = None;
        for (i, row) in self.history.iter().enumerate() {
            let id = row.message_id();
            self.history_by_id.insert(id, i);
            if hidden_until.is_some_and(|last| id <= last) {
                continue;
            }
            if matches!(row, HistoryEntry::Deleted(_))
                && (!self.cfg.settings.privacy.keep_deleted
                    || !self.cfg.settings.privacy.ayu_features)
            {
                continue;
            }
            self.row_indices.push(i);
            if self.cfg.settings.privacy.collapse_flood && !self.expanded.contains(&id) {
                hidden_until = self.folds.get(&id).map(|f| f.last_id);
            }
        }
        let width = self.bubble_width();
        let sticker_size = self.cfg.settings.appearance.sticker_size;
        self.heights.rebuild(self.row_indices.iter().map(|&i| {
            let row = &self.history[i];
            row_height(row, message_width(row, width, sticker_size), sticker_size)
        }));
        self.sync_media();
    }

    fn limit(&self) -> f32 {
        (self.heights.total() + HISTORY_TOP + self.history_bottom() - self.viewport).max(0.)
    }

    fn jump(&mut self, y: f32) -> Task<Msg> {
        if self.cfg.settings.appearance.smooth_scroll
            && (self.offset - y).abs() <= self.viewport * 3.
        {
            self.goal = Some(y);
            Task::none()
        } else {
            self.offset = y;
            self.sync_media();
            scroll(HISTORY, y)
        }
    }
}

fn home_clock() -> (String, String) {
    use chrono::Datelike as _;
    let now = chrono::Local::now();
    let weekdays = [
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
        "星期日",
    ];
    let weekday = weekdays[now.weekday().num_days_from_monday() as usize];
    (
        now.format("%H:%M").to_string(),
        format!("{}月{}日 · {weekday}", now.month(), now.day()),
    )
}

pub(crate) fn row_text(row: &HistoryEntry) -> &str {
    match row {
        HistoryEntry::Live { message, .. } => message
            .content
            .formatted_text()
            .map_or("", |text| text.text.as_str()),
        HistoryEntry::Deleted(message) => &message.snapshot.body,
    }
}

pub(crate) fn message_width(row: &HistoryEntry, limit: f32, sticker_size: u16) -> f32 {
    if let HistoryEntry::Live { message, .. } = row
        && let Some(source) = media_layout::source(message)
    {
        let layout = media_layout::layout(&source, limit, sticker_size);
        return if media_layout::is_sticker(&message.content) {
            (layout.width + 8.).min(limit)
        } else {
            (layout.width + 26.).min(limit).max(152.)
        };
    }
    let longest = row_text(row)
        .lines()
        .take(8)
        .map(|line| line.chars().take(140).map(glyph_width).sum::<f32>())
        .fold(0., f32::max);
    let context = matches!(
        row,
        HistoryEntry::Live { message, .. }
        if message.reply_to.is_some() || message.forward_info.is_some()
    );
    (longest + 38.)
        .max(if context { 218. } else { 142. })
        .min(limit)
}

fn glyph_width(c: char) -> f32 {
    if c.is_ascii() { 7.3 } else { 14. }
}

pub(crate) fn row_height(row: &HistoryEntry, width: f32, sticker_size: u16) -> f32 {
    if let HistoryEntry::Live { message, .. } = row
        && let Some(source) = media_layout::source(message)
    {
        let layout = media_layout::layout(&source, width, sticker_size);
        let incoming = !message.is_outgoing;
        let mut sum = 0.;
        let mut count = 0usize;
        if incoming {
            sum += 16.;
            count += 1;
        }
        if message.forward_info.is_some() {
            sum += 15.;
            count += 1;
        }
        if message.reply_to.is_some() {
            sum += 15.;
            count += 1;
        }
        sum += layout.height;
        count += 1;
        let caption = message
            .content
            .formatted_text()
            .map_or("", |text| text.text.as_str());
        let caption_h = media_layout::caption_height(caption, width);
        if caption_h > 0. {
            sum += caption_h;
            count += 1;
        }
        sum += 16.;
        count += 1;
        let spacing = if count > 1 {
            3. * (count - 1) as f32
        } else {
            0.
        };
        let padding = if media_layout::is_sticker(&message.content) {
            2.
        } else {
            16.
        };
        return sum + spacing + padding + 8.;
    }
    let body = row_text(row);
    let width = (width - 27.).max(32.);
    let lines = body
        .lines()
        .filter(|line| !line.trim_start().starts_with("\u{60}\u{60}\u{60}"))
        .take(8)
        .map(|line| {
            let estimate = line.chars().take(450).map(glyph_width).sum::<f32>();
            (estimate / width).ceil().clamp(1., 7.) as usize
        })
        .sum::<usize>()
        .clamp(1, 8);
    let (metadata, incoming) = match row {
        HistoryEntry::Live { message, .. } => (
            usize::from(message.reply_to.is_some()) + usize::from(message.forward_info.is_some()),
            !message.is_outgoing,
        ),
        _ => (0, false),
    };
    (45 + lines * 18 + metadata * 18 + usize::from(incoming) * 16) as f32
}

pub(crate) fn scroll(id: &'static str, y: f32) -> Task<Msg> {
    operation::scroll_to(
        id,
        operation::AbsoluteOffset {
            x: None,
            y: Some(y.max(0.)),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use exd_proto::{
        Content, File, LocalFile, Message, Photo, PhotoSize, RemoteFile, Sender, Sticker,
        StickerFormat,
    };

    #[test]
    fn plugin_link_requires_window_confirmation_and_current_chat() {
        use crate::bridge::{HostUiAction, HostUiReply};
        use exd_plugins::HostContext;
        use tokio::sync::oneshot;

        let (mut state, mut requests) = composer();
        let chat = state.chat.expect("fixture has an open chat");
        let context = HostContext::new(state.active, chat, None, None);
        let url = "https://example.invalid/from-plugin".to_owned();
        let (reply, mut result) = oneshot::channel();
        std::mem::drop(state.plugin_host_ui(
            context.clone(),
            HostUiAction::ConfirmLink(url.clone()),
            HostUiReply::new(reply),
        ));
        assert!(matches!(result.try_recv(), Ok(Ok(None))));
        assert!(matches!(state.modal, Some(Modal::PluginLink(..))));
        assert!(requests.try_recv().is_err());

        std::mem::drop(state.update(Msg::OpenLink));
        assert!(matches!(requests.try_recv(), Ok(Request::OpenLink(link)) if link == url));

        let (reply, mut result) = oneshot::channel();
        std::mem::drop(state.plugin_host_ui(
            context.clone(),
            HostUiAction::ConfirmLink(url),
            HostUiReply::new(reply),
        ));
        assert!(matches!(result.try_recv(), Ok(Ok(None))));
        context.revoke();
        std::mem::drop(state.update(Msg::OpenLink));
        assert!(requests.try_recv().is_err());
    }

    fn composer() -> (State, mpsc::Receiver<Request>) {
        let (send, rx) = mpsc::channel(8);
        let options = Options {
            config: AppConfig::default(),
            mode: Mode::Fixture,
            idle_exit: None,
            scene: crate::FixtureScene::default(),
            screenshot: None,
        };
        let faces = Faces {
            sans: iced::Font::DEFAULT,
            mono: iced::Font::MONOSPACE,
        };
        let mut state = State::new(options, send, faces);
        state.auth = AuthState::Ready;
        state.chat = Some(63);
        (state, rx)
    }

    #[test]
    fn composing_text_blocks_send_until_ime_commit() {
        let (mut state, mut requests) = composer();
        std::mem::drop(state.update(Msg::Ime(true)));
        std::mem::drop(state.update(Msg::Send));
        assert!(requests.try_recv().is_err());
        let text = Arc::new("你好，Metal".to_owned());
        std::mem::drop(state.update(Msg::Editor(text_editor::Action::Edit(
            text_editor::Edit::Paste(text),
        ))));
        let Ok(Request::CheckPaste(account, seq, _)) = requests.try_recv() else {
            panic!("missing paste check")
        };
        std::mem::drop(state.update(Msg::Backend(Update::Paste(account, seq, None))));
        std::mem::drop(state.update(Msg::Send));
        assert!(requests.try_recv().is_err());
        std::mem::drop(state.update(Msg::Ime(false)));
        std::mem::drop(state.update(Msg::Send));
        let Ok(Request::Send(_, sent)) = requests.try_recv() else {
            panic!("missing message send")
        };
        assert_eq!(sent.text, "你好，Metal");
    }

    #[test]
    fn paste_warning_defers_insertion_and_cancel_removes_payload() {
        let (mut state, mut requests) = composer();
        let draft = format!("password = {}", "sample9".repeat(3));
        std::mem::drop(state.update(Msg::Editor(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new(draft)),
        ))));
        let Ok(Request::CheckPaste(account, seq, content)) = requests.try_recv() else {
            panic!("missing paste check")
        };
        let warning = exd_privacy::inspect_paste(&content);
        std::mem::drop(state.update(Msg::Backend(Update::Paste(account, seq, warning))));
        assert!(matches!(state.modal, Some(Modal::Paste(_))));
        assert!(state.editor.text().trim().is_empty());
        std::mem::drop(state.update(Msg::Dismiss));
        assert!(state.pending_paste.is_none());
        assert!(state.editor.text().trim().is_empty());
    }

    #[test]
    fn streamer_toggle_closes_pending_link_and_discards_quote_text() {
        let (mut state, _) = composer();
        let link = Link {
            url: "https://example.org/preview".into(),
            flags: Vec::new(),
        };
        state.reply = Some(7);
        state.quote = "reply excerpt".into();
        std::mem::drop(state.update(Msg::InspectLink(link.clone())));
        assert!(matches!(state.modal, Some(Modal::Link(_))));
        std::mem::drop(state.update(Msg::ToggleStreamer));
        assert!(state.streamer().active);
        assert_eq!(state.reply, Some(7));
        assert!(state.quote.is_empty());
        assert!(state.modal.is_none());
        std::mem::drop(state.update(Msg::InspectLink(link)));
        assert!(state.modal.is_none());
    }

    fn sample_file(id: i32) -> File {
        File {
            id,
            size: 128,
            expected_size: 128,
            local: LocalFile {
                path: format!("/tmp/exd-sample-{id}.bin"),
                can_be_downloaded: true,
                is_downloading_active: false,
                is_downloading_completed: true,
                downloaded_size: 128,
            },
            remote: Some(RemoteFile {
                unique_id: format!("sample-{id}"),
            }),
        }
    }

    fn sample_message(id: i64, content: Content) -> Message {
        Message {
            id,
            chat_id: 63,
            sender_id: Some(Sender::User { user_id: 7 }),
            topic_id: None,
            reply_to: None,
            date: 1_788_000_000 + id,
            edit_date: 0,
            sending_state: None,
            is_outgoing: false,
            can_be_saved: true,
            forward_info: None,
            has_reply_markup: false,
            self_destruct_type: None,
            content,
        }
    }

    fn sticker_message(id: i64) -> Message {
        sample_message(
            id,
            Content::Sticker {
                sticker: Box::new(Sticker {
                    format: StickerFormat::Tgs,
                    width: 192,
                    height: 192,
                    thumbnail: None,
                    sticker: sample_file(200 + i32::try_from(id).unwrap_or(0)),
                }),
            },
        )
    }

    fn photo_message(id: i64) -> Message {
        sample_message(
            id,
            Content::Photo {
                photo: Photo {
                    sizes: vec![PhotoSize {
                        photo: sample_file(101),
                        width: 640,
                        height: 360,
                    }],
                },
                caption: exd_proto::FormattedText::default(),
            },
        )
    }

    fn media_state() -> (State, mpsc::Receiver<Request>) {
        let (send, rx) = mpsc::channel(64);
        let mut config = AppConfig::default();
        config.settings.appearance.smooth_scroll = false;
        let options = Options {
            config,
            mode: Mode::Fixture,
            idle_exit: None,
            scene: crate::FixtureScene::Media,
            screenshot: None,
        };
        let faces = Faces {
            sans: iced::Font::DEFAULT,
            mono: iced::Font::MONOSPACE,
        };
        let mut state = State::new(options, send, faces);
        state.auth = AuthState::Ready;
        state.chat = Some(63);
        state.viewport = 4000.;
        let mut rows = vec![HistoryEntry::Live {
            message: Box::new(photo_message(999)),
            edit_history: false,
        }];
        rows.extend((1..=12).map(|id| HistoryEntry::Live {
            message: Box::new(sticker_message(id)),
            edit_history: false,
        }));
        state.history = rows;
        state.rebuild_rows();
        (state, rx)
    }

    fn has_background_sync(requests: &mut mpsc::Receiver<Request>) -> bool {
        let mut saw = false;
        while let Ok(request) = requests.try_recv() {
            if let Request::MediaSync(sync) = request
                && !sync.foreground
            {
                saw = true;
            }
        }
        saw
    }

    #[test]
    fn visible_animations_are_capped_and_background_clears_them() {
        let (mut state, mut requests) = media_state();
        assert_eq!(state.active_animations.len(), 8);
        assert_eq!(state.active_animations, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        state.set_foreground(false);
        assert!(!state.foreground);
        assert!(state.active_animations.is_empty());
        assert!(state.media_assets.is_empty());
        assert!(has_background_sync(&mut requests));
        state.set_foreground(true);
        assert_eq!(state.active_animations.len(), 8);
    }

    #[test]
    fn escape_closes_lightbox_and_streamer_mode_clears_media_state() {
        let (mut state, _) = media_state();
        std::mem::drop(state.update(Msg::OpenLightbox(999)));
        assert!(state.lightbox.is_some());
        std::mem::drop(state.update(Msg::Escape));
        assert!(state.lightbox.is_none());
        std::mem::drop(state.update(Msg::OpenLightbox(999)));
        assert!(state.lightbox.is_some());
        state.set_streamer(true);
        assert!(state.lightbox.is_none());
        assert!(state.active_animations.is_empty());
    }

    #[test]
    fn sticker_size_changes_layout_and_is_persisted_in_config() {
        let (mut state, _) = media_state();
        let before = state.heights.offset(2) - state.heights.offset(1);
        std::mem::drop(state.update(Msg::StickerSize(220)));
        let after = state.heights.offset(2) - state.heights.offset(1);
        assert!(after > before);
        assert_eq!(state.cfg.settings.appearance.sticker_size, 220);
    }

    #[test]
    fn transport_controls_emit_matching_backend_requests() {
        let (mut state, mut requests) = media_state();
        state.video = Some(VideoUi {
            account: 1,
            message_id: 77,
            playing: true,
            position: 0.,
            duration: 3.,
            rate: 1.,
            volume: 1.,
            muted: false,
        });
        state.audio = Some(AudioUi {
            message_id: 88,
            playing: true,
            position: 0.,
            duration: 3.,
            rate: 1.,
        });
        std::mem::drop(state.update(Msg::VideoSeek(77, 1.5)));
        std::mem::drop(state.update(Msg::VideoRate(77)));
        std::mem::drop(state.update(Msg::VideoMute(77)));
        std::mem::drop(state.update(Msg::AudioSeek(88, 1.2)));
        std::mem::drop(state.update(Msg::AudioRate(88)));
        std::mem::drop(state.update(Msg::SaveMedia(999)));
        let mut kinds = HashSet::new();
        while let Ok(request) = requests.try_recv() {
            match request {
                Request::MediaControl(MediaControl::SeekVideo { .. }) => {
                    kinds.insert("seek-video");
                }
                Request::MediaControl(MediaControl::VideoRate { .. }) => {
                    kinds.insert("video-rate");
                }
                Request::MediaControl(MediaControl::VideoMute { .. }) => {
                    kinds.insert("video-mute");
                }
                Request::MediaControl(MediaControl::SeekVoice { .. }) => {
                    kinds.insert("seek-voice");
                }
                Request::MediaControl(MediaControl::VoiceRate { .. }) => {
                    kinds.insert("voice-rate");
                }
                Request::MediaSave(_) => {
                    kinds.insert("save");
                }
                _ => {}
            }
        }
        for expected in [
            "seek-video",
            "video-rate",
            "video-mute",
            "seek-voice",
            "voice-rate",
            "save",
        ] {
            assert!(kinds.contains(expected), "missing {expected}");
        }
    }
}
