//! Owned data carried between the window and its asynchronous account actors.
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use exd_core::{AppConfig, PluginSecurityLevel, PluginsConfig};
use exd_media::{ImageSource, NativeFrame, Voice};
use exd_plugins::{
    ChatMutation, HostContext, HostOutcome, InputContext, InstallPreview, MenuAction,
    MessageContext, MessageDecoration, Permission, PermissionGrant, PluginSnapshot,
};
use exd_privacy::{Fold, HistoryEntry, PasteWarning, RadarRule};
use exd_proto::{
    ApiCredentials, AuthState, Chat, ChatList, Event, ForumTopic, Profile, SendText, StickerFormat,
};
use exd_store::{AccountInfo, PluginAuditEntry, RadarHit, Snapshot};

/// A decoded representation requested for one media message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaRole {
    /// Small preview shown while the full image decodes.
    Thumb,
    /// Chat-sized decoded image or bounded animation.
    Full,
    /// High-resolution image for the centered lightbox.
    Original,
    /// Sticker rendered at the configured sticker size.
    Sticker,
    /// First frame or low-resolution thumbnail of a video.
    Poster,
    /// Decoded Opus PCM and its waveform envelope.
    Voice,
}

/// The media kind used to select a decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// A still or animated photo.
    Photo,
    /// A static or animated Telegram sticker.
    Sticker(StickerFormat),
    /// A GIF or other bounded animation.
    Animation,
    /// A regular video.
    Video,
    /// A square video note with a circular mask.
    RoundVideo,
    /// An OGG/Opus voice note.
    Voice,
}

/// One account-local source rendition.
#[derive(Debug, Clone, Default)]
pub struct MediaFile {
    /// Local path supplied by TDLib or the fixture.
    pub local_path: Option<PathBuf>,
    /// TDLib file identifier used for on-demand downloads.
    pub file_id: Option<i32>,
    /// Stable remote identity used for disk cache keys.
    pub unique_id: Option<String>,
    /// Expected encoded size in bytes.
    pub size: i64,
    /// Bytes already present.
    pub downloaded: i64,
    /// Whether TDLib may download this rendition.
    pub downloadable: bool,
}

/// A media request for one visible message.
#[derive(Debug, Clone)]
pub struct MediaAsk {
    /// Message containing this medium.
    pub message_id: i64,
    /// Decoder family.
    pub kind: MediaKind,
    /// Logical display width derived from native metadata.
    pub width: u32,
    /// Logical display height derived from native metadata.
    pub height: u32,
    /// Runtime in seconds for videos and voice notes.
    pub duration: f64,
    /// Original or primary encoded file.
    pub primary: MediaFile,
    /// Optional smaller still thumbnail.
    pub thumb: Option<MediaFile>,
    /// Decoded roles currently needed by the window.
    pub roles: Vec<MediaRole>,
    /// Configured sticker side in pixels.
    pub sticker_size: u32,
}

/// A coherent snapshot of visible media and foreground state.
#[derive(Debug, Clone)]
pub struct MediaSync {
    /// Active account.
    pub account: i64,
    /// Whether the window may decode and animate media.
    pub foreground: bool,
    /// Current RAM budget in bytes.
    pub cache_bytes: usize,
    /// User-configured save folder.
    pub save_folder: Option<PathBuf>,
    /// Visible messages in display order.
    pub visible: Vec<MediaAsk>,
}

/// Transport controls for hardware-decoded video and native audio playback.
#[derive(Debug, Clone)]
pub enum MediaControl {
    /// Start a video from a local path or obtain it through TDLib first.
    PlayVideo {
        /// Account owning the message.
        account: i64,
        /// Message ID used to correlate frames.
        message_id: i64,
        /// Local encoded file if already present.
        path: Option<PathBuf>,
        /// TDLib file used to request a download when needed.
        file_id: Option<i32>,
        /// Stable remote identity for the account disk cache.
        unique_id: Option<String>,
        /// Starting playhead in seconds.
        start: f64,
        /// Playback rate from 0.5 to 2.0.
        rate: f32,
        /// Audio volume from 0 to 1.
        volume: f32,
        /// Whether audio output is muted.
        muted: bool,
    },
    /// Pause the active video decoder at its current frame.
    PauseVideo,
    /// Resume the active video decoder.
    ResumeVideo,
    /// Seek the active video.
    SeekVideo {
        /// Message owning the player.
        message_id: i64,
        /// Target playhead in seconds.
        position: f64,
    },
    /// Change video playback speed.
    VideoRate {
        /// Message owning the player.
        message_id: i64,
        /// Playback rate.
        rate: f32,
    },
    /// Mute or unmute video audio.
    VideoMute {
        /// Message owning the player.
        message_id: i64,
        /// Whether audio is muted.
        muted: bool,
    },
    /// Change video audio volume.
    VideoVolume {
        /// Message owning the player.
        message_id: i64,
        /// Volume from 0 to 1.
        volume: f32,
    },
    /// Stop decoding the active video and release its last frame.
    StopVideo,
    /// Play a decoded voice note through the native audio backend.
    PlayVoice {
        /// Account owning the message.
        account: i64,
        /// Message carrying the voice note.
        message_id: i64,
        /// Local OGG/Opus file if already available.
        path: Option<PathBuf>,
        /// TDLib file identifier for a pending download.
        file_id: Option<i32>,
        /// Stable remote identity for the account disk cache.
        unique_id: Option<String>,
        /// Starting playhead in seconds.
        start: f64,
        /// Playback rate from 1.0 to 2.0.
        rate: f32,
        /// Audio volume from 0 to 1.
        volume: f32,
    },
    /// Pause the active voice note.
    PauseVoice,
    /// Resume the active voice note.
    ResumeVoice,
    /// Seek the active voice note.
    SeekVoice {
        /// Message owning the voice note.
        message_id: i64,
        /// Target playhead in seconds.
        position: f64,
    },
    /// Change voice playback speed.
    VoiceRate {
        /// Message owning the voice note.
        message_id: i64,
        /// Playback rate.
        rate: f32,
    },
    /// Stop and release the native audio player.
    StopVoice,
    /// Stop every active decode and playback task.
    StopAll,
}

/// A request to copy one downloaded media file into a user directory.
#[derive(Debug, Clone)]
pub struct MediaSave {
    /// Account owning the message.
    pub account: i64,
    /// Message whose file should be saved.
    pub message_id: i64,
    /// Known local source path.
    pub source: Option<PathBuf>,
    /// Preferred file name.
    pub file_name: String,
}

/// A decoded immutable payload shared between the service and the window.
#[derive(Clone)]
pub enum MediaData {
    /// One still image or a short bounded animation.
    Image(Arc<ImageSource>),
    /// A retained NV12 CoreVideo frame.
    Frame(Arc<NativeFrame>),
    /// Decoded Opus PCM and a waveform envelope.
    Voice(Arc<Voice>),
}

impl MediaData {
    /// Exact owned decoded bytes charged to the RAM cache.
    pub fn bytes(&self) -> usize {
        match self {
            Self::Image(source) => source.bytes(),
            Self::Frame(frame) => usize::try_from(frame.info.bytes).unwrap_or(usize::MAX),
            Self::Voice(voice) => voice.bytes(),
        }
    }

    /// Native decoded dimensions, if the payload has a raster size.
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Image(source) => {
                let first = source.frame(0);
                (first.width, first.height)
            }
            Self::Frame(frame) => (frame.info.width, frame.info.height),
            Self::Voice(_) => (0, 0),
        }
    }
}

/// One asynchronously decoded media payload delivered to the window.
#[derive(Clone)]
pub struct MediaAsset {
    /// Active account.
    pub account: i64,
    /// Message owning this payload.
    pub message_id: i64,
    /// Rendition or decoded role.
    pub role: MediaRole,
    /// Decoded immutable payload.
    pub data: MediaData,
    /// Native width after decoding.
    pub width: u32,
    /// Native height after decoding.
    pub height: u32,
    /// Bytes charged to the RAM cache.
    pub bytes: usize,
}

/// Current cache and playback counters exported for diagnostics.
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaStatsReport {
    /// Resident decoded bytes currently held by the LRU.
    pub bytes: usize,
    /// Highest resident decoded bytes observed.
    pub peak: usize,
    /// Configured RAM budget in bytes.
    pub limit: usize,
    /// Number of entries evicted under byte pressure.
    pub evictions: u64,
    /// Account-local encoded bytes on disk.
    pub disk_bytes: u64,
    /// Active video decoders.
    pub active_video: u8,
    /// Whether a native voice player is alive.
    pub active_audio: bool,
    /// Whether media decoding is suspended for a background window.
    pub background: bool,
}

/// Playback and transport state of one video.
#[derive(Debug, Clone)]
pub struct VideoState {
    /// Account owning the video.
    pub account: i64,
    /// Message being played.
    pub message_id: i64,
    /// Decoder is running.
    pub playing: bool,
    /// Current playhead in seconds.
    pub position: f64,
    /// Media duration in seconds.
    pub duration: f64,
    /// Playback rate.
    pub rate: f32,
    /// Audio volume.
    pub volume: f32,
    /// Audio is muted.
    pub muted: bool,
}

/// Playback and transport state of one voice note.
#[derive(Debug, Clone)]
pub struct AudioState {
    /// Account owning the voice note.
    pub account: i64,
    /// Message being played.
    pub message_id: i64,
    /// Native player is producing audio.
    pub playing: bool,
    /// Current playhead in seconds.
    pub position: f64,
    /// Decoded duration in seconds.
    pub duration: f64,
    /// Playback rate.
    pub rate: f32,
}

/// One externally authorized chat mutation for the bound account actor.
pub struct HostChatRequest {
    /// Revocable active chat identity.
    pub context: HostContext,
    /// Requested mutation.
    pub mutation: ChatMutation,
    /// Completion channel with a redacted result.
    pub reply: tokio::sync::oneshot::Sender<HostOutcome>,
}

/// One desktop operation that must run through the window.
#[derive(Clone)]
pub enum HostUiAction {
    /// Read the macOS clipboard through the window backend.
    ReadClipboard,
    /// Write approved text to the clipboard.
    WriteClipboard(String),
    /// Present a link to the user for confirmation.
    ConfirmLink(String),
}

/// Completion for a single window operation, shared only to carry cloneable updates.
#[derive(Clone)]
pub struct HostUiReply(Arc<Mutex<Option<tokio::sync::oneshot::Sender<HostOutcome>>>>);

impl HostUiReply {
    /// Wrap a single-use sender for the window operation.
    pub fn new(sender: tokio::sync::oneshot::Sender<HostOutcome>) -> Self {
        Self(Arc::new(Mutex::new(Some(sender))))
    }

    /// Whether the adapter is still waiting for the result.
    pub fn pending(&self) -> bool {
        self.0
            .lock()
            .is_ok_and(|sender| sender.as_ref().is_some_and(|sender| !sender.is_closed()))
    }

    /// Send a result at most once.
    pub fn complete(&self, outcome: HostOutcome) {
        if let Ok(mut sender) = self.0.lock()
            && let Some(sender) = sender.take()
        {
            let _ = sender.send(outcome);
        }
    }
}

/// A user action sent to the background runtime.
pub enum Request {
    /// Save changed settings and apply them to all sessions.
    SaveConfig(Box<AppConfig>),
    /// Activate a stored account, or start a new account.
    SelectAccount(i64),
    /// Supply application credentials for this process.
    Credentials(i64, ApiCredentials),
    /// Send a login form action to the account.
    Authorize(i64, Login),
    /// Switch an unauthenticated QR session back to phone number login.
    UsePhoneLogin(i64),
    /// Load more conversations in one folder.
    LoadChats(i64, ChatList),
    /// Open chat and fetch its latest history and details.
    Open(i64, i64),
    /// Close the native information subscription on the current conversation.
    CloseChat(i64, i64),
    /// Resolve and open the active account's Saved Messages.
    SavedMessages(i64),
    /// Search the account's Telegram contact list.
    Contacts(i64, u64, String),
    /// Resolve the private chat with a selected contact.
    OpenContact(i64, i64),
    /// Create a group with selected contacts.
    CreateGroup(i64, String, Vec<i64>),
    /// Create a channel with a title.
    CreateChannel(i64, String),
    /// Fetch earlier history around the oldest currently loaded message.
    Earlier(i64, i64, i64),
    /// Send a text message or reply.
    Send(i64, SendText),
    /// Forward one existing message to another chat.
    Forward {
        /// Active account.
        account: i64,
        /// Source chat.
        from: i64,
        /// Source message.
        id: i64,
        /// Destination chat.
        to: i64,
    },
    /// Report composing activity.
    Typing(i64, i64),
    /// Mark a displayed message read. True indicates an explicit action.
    Read(i64, i64, i64, bool),
    /// Check the pasted text, then return a warning without the text.
    CheckPaste(i64, u64, Arc<String>),
    /// Query saved versions of a message.
    Edits(i64, i64, i64),
    /// Purge one or all retained deletions in the current chat.
    Purge(i64, i64, Option<i64>),
    /// Clear all retained deleted messages of the selected account.
    PurgeAll(i64),
    /// Change whether one forum topic is locally hidden.
    SetTopicHidden(i64, i64, i64, bool),
    /// Set the account's keyword radar rules.
    SetRadar(i64, Vec<RadarRule>),
    /// Open an HTTP(S) URL after the user confirmed its warnings.
    OpenLink(String),
    /// Replace the visible media set and foreground state.
    MediaSync(MediaSync),
    /// Control active video or voice playback.
    MediaControl(MediaControl),
    /// Copy one decoded source file to the configured save folder.
    MediaSave(MediaSave),
    /// Request a TDLib download for a file that is not local yet.
    DownloadMedia(i64, i32),
    /// Manage local plugins or invoke a bounded hook on the background worker.
    Plugin(PluginRequest),
    /// Route a plugin mutation through an already selected account.
    HostChat(HostChatRequest),
    /// Stop proxy and close all sessions.
    Shutdown,
}

/// A user-selected permission decision and its explicit scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginGrant {
    /// Capability requested by the manifest.
    pub permission: Permission,
    /// Exact declared HTTPS domain or authorized directory, when applicable.
    pub scope: String,
    /// Explicit authorization.
    pub grant: PermissionGrant,
}

/// Commands supported by the plugin actor.
pub enum PluginRequest {
    /// Fetch the current plugin catalog and runtime configuration.
    Refresh,
    /// Change the engine master switch.
    SetEngineEnabled(bool),
    /// Change protection tier after required risk confirmation.
    SetSecurityLevel(PluginSecurityLevel, bool),
    /// Enable or disable a plugin.
    SetEnabled(String, bool),
    /// Pin or unpin a plugin.
    SetPinned(String, bool),
    /// Read and statically review a user-selected local package.
    Inspect(u64, PathBuf),
    /// Confirm installation of the package previously reviewed under the given request ID.
    Install(u64, Vec<PluginGrant>),
    /// Abandon a pending local installation.
    Discard(u64),
    /// Set a user-selected permission decision.
    SetPermissions(String, Vec<PluginGrant>),
    /// Update validated settings for the specified plugin.
    SetConfig(String, BTreeMap<String, serde_json::Value>),
    /// Read the persisted, sanitized activity journal with optional filters.
    Audit(u64, Option<String>, Option<String>),
    /// Transform a composer draft without blocking the window.
    Input(i64, u64, InputContext),
    /// Prepare the send through command and before-send hooks.
    PrepareSend(i64, u64, SendText),
    /// Compute lightweight badges for a bounded batch of visible messages.
    Decorate(i64, i64, u64, Vec<MessageContext>),
    /// Fetch plugin actions for a selected message.
    Menu(i64, u64, MessageContext),
    /// Invoke a selected message action.
    MenuClick(i64, MessageContext, MenuAction),
}

/// Asynchronous plugin worker responses. Request IDs reject stale chat and dialog updates.
#[derive(Clone)]
pub enum PluginUpdate {
    /// Current catalog and engine preferences.
    Catalog(PluginsConfig, Arc<Vec<PluginSnapshot>>),
    /// A parsed, statically reviewed package awaiting user permission choices.
    Preview(u64, Arc<InstallPreview>),
    /// Local installation completed or was denied.
    Installed(u64, bool),
    /// Sanitized activity journal.
    Audit(u64, Arc<Vec<PluginAuditEntry>>),
    /// Current draft transformation result.
    Input(i64, i64, u64, String),
    /// A prepared send, or a canceled/consumed command with a user-facing notice.
    PreparedSend(i64, u64, Option<SendText>, Option<String>),
    /// Decorations keyed by message ID for the requested visible batch.
    Decorations(i64, i64, u64, Arc<Vec<(i64, Vec<MessageDecoration>)>>),
    /// Menu actions for the requested message.
    Menu(i64, i64, i64, u64, Arc<Vec<MenuAction>>),
    /// Short, user-facing status. Contains no raw sensitive content.
    Notice(String),
}

/// The active login form action. Sensitive inputs are excluded from debug formatting.
pub enum Login {
    /// Request phone authentication.
    Phone(String),
    /// Request a login link for another device.
    Qr,
    /// Submit phone verification code.
    Code(String),
    /// Submit verification email.
    Email(String),
    /// Submit email verification code.
    EmailCode(String),
    /// Submit the two-factor password.
    Password(String),
}

/// A complete chronological page with local deletion and folding metadata.
#[derive(Clone)]
pub struct HistoryPage {
    /// Account this page belongs to.
    pub account: i64,
    /// Conversation ID.
    pub chat: i64,
    /// Rows ready for virtualization.
    pub rows: Vec<HistoryEntry>,
    /// Fold metadata for the contained rows.
    pub folds: Vec<Fold>,
    /// True for an older page or an incremental update.
    pub append: bool,
    /// TDLib returned no previous page.
    pub end_reached: bool,
}

/// Right pane data for a chat.
#[derive(Clone)]
pub struct Details {
    /// Server topics in the current page.
    pub topics: Vec<ForumTopic>,
    /// Locally hidden topic IDs.
    pub hidden: Vec<i64>,
    /// Recent radar matches.
    pub radar: Vec<RadarHit>,
}

/// A background result visible in the window.
#[derive(Clone)]
pub enum Update {
    /// Registered accounts and selected account.
    Accounts(Vec<AccountInfo>, i64),
    /// The account requires application credentials to initialize.
    NeedsCredentials(i64),
    /// Native authentication state.
    Authorization(i64, AuthState),
    /// Current account profile.
    Profile(i64, Arc<Profile>),
    /// Initial chat metadata snapshots for already loaded IDs.
    Chats(i64, Arc<Vec<Chat>>),
    /// Chat resolved by a navigation action.
    OpenChat(i64, Arc<Chat>),
    /// Contact search results for the corresponding picker request.
    Contacts(i64, u64, Arc<Vec<Profile>>),
    /// Telegram rejected the requested group or channel creation.
    CreateFailed(i64),
    /// One live typed TDLib update.
    Native(i64, Arc<Event>),
    /// Timeline page.
    History(Arc<HistoryPage>),
    /// Extra chat information.
    Details(i64, i64, Arc<Details>),
    /// Revisions selected in the UI.
    Edits(i64, i64, i64, Arc<Vec<Snapshot>>),
    /// Deleted snapshots removed by the user.
    Purged(i64, i64, Option<i64>),
    /// The active account's retained deleted messages were cleared.
    PurgedAll(i64),
    /// Confirmation result for one paste operation.
    Paste(i64, u64, Option<PasteWarning>),
    /// Proxy state, represented as a listen address without credentials.
    Proxy(Option<String>),
    /// Configuration written successfully.
    Saved,
    /// Status or error message with no secrets.
    Status(String),
    /// A capture completed in the account directory.
    SavedMedia(PathBuf),
    /// One decoded media payload became available.
    MediaAsset(MediaAsset),
    /// Download progress for a remote media file.
    MediaProgress {
        /// Account owning the file.
        account: i64,
        /// Message requiring the file.
        message_id: i64,
        /// Role being downloaded.
        role: MediaRole,
        /// Bytes received.
        downloaded: i64,
        /// Expected total bytes.
        total: i64,
        /// Download is complete.
        done: bool,
    },
    /// One media rendition could not be decoded or exceeded the budget.
    MediaError {
        /// Account owning the message.
        account: i64,
        /// Message carrying the medium.
        message_id: i64,
        /// Rendition that failed.
        role: MediaRole,
        /// Short user-facing reason.
        reason: String,
    },
    /// Current memory cache and playback counters.
    MediaStats(MediaStatsReport),
    /// A new hardware-decoded video frame.
    VideoFrame {
        /// Account owning the video.
        account: i64,
        /// Message being decoded.
        message_id: i64,
        /// Retained NV12 frame.
        frame: Arc<NativeFrame>,
    },
    /// Video transport state changed.
    VideoState(VideoState),
    /// Voice transport state changed.
    AudioState(AudioState),
    /// Plugin worker response.
    Plugin(PluginUpdate),
    /// Run a clipboard action or offer a link confirmation in the window.
    HostUi(HostContext, HostUiAction, HostUiReply),
    /// Shutdown completed.
    Stopped,
}
