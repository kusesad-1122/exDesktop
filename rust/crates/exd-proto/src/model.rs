//! TDLib data that the UI and privacy middleware can consume directly.
use serde::{Deserialize, Serialize};

/// Authentication states emitted by TDLib.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum AuthState {
    /// TDLib is waiting for its account-specific parameters.
    #[serde(rename = "authorizationStateWaitTdlibParameters")]
    WaitTdlibParameters,
    /// A phone number or QR request is needed.
    #[serde(rename = "authorizationStateWaitPhoneNumber")]
    WaitPhoneNumber,
    /// An email address is needed for login verification.
    #[serde(rename = "authorizationStateWaitEmailAddress")]
    WaitEmailAddress,
    /// Telegram sent an email verification code.
    #[serde(rename = "authorizationStateWaitEmailCode")]
    WaitEmailCode,
    /// Telegram is waiting for a login code.
    #[serde(rename = "authorizationStateWaitCode")]
    WaitCode,
    /// An existing Telegram client must scan the QR code.
    #[serde(rename = "authorizationStateWaitOtherDeviceConfirmation")]
    WaitOtherDeviceConfirmation {
        /// Link to encode in the QR code. Treat as short-lived login material.
        link: String,
    },
    /// Existing accounts may require a two-factor password.
    #[serde(rename = "authorizationStateWaitPassword")]
    WaitPassword {
        /// Password hint, if configured.
        #[serde(default)]
        password_hint: String,
    },
    /// The account needs to accept terms or register.
    #[serde(rename = "authorizationStateWaitRegistration")]
    WaitRegistration,
    /// Business calls are authorized.
    #[serde(rename = "authorizationStateReady")]
    Ready,
    /// Logout is in progress.
    #[serde(rename = "authorizationStateLoggingOut")]
    LoggingOut,
    /// TDLib is closing.
    #[serde(rename = "authorizationStateClosing")]
    Closing,
    /// Native shutdown has completed.
    #[serde(rename = "authorizationStateClosed")]
    Closed,
    /// A state this client does not handle yet.
    #[serde(other)]
    Other,
}

/// Chat list selection as used by TDLib.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "@type")]
pub enum ChatList {
    /// The regular unarchived list.
    #[serde(rename = "chatListMain")]
    Main,
    /// The archive list.
    #[serde(rename = "chatListArchive")]
    Archive,
    /// A custom folder.
    #[serde(rename = "chatListFolder")]
    Folder {
        /// Server-defined folder identifier.
        chat_folder_id: i32,
    },
}

/// A chat's position in one list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatPosition {
    /// List whose order changed.
    pub list: ChatList,
    /// Signed TDLib order. Zero removes the chat from this list.
    #[serde(deserialize_with = "deserialize_order")]
    pub order: i64,
    /// The chat is pinned.
    pub is_pinned: bool,
    /// Optional source for a sponsored proxy chat or a service announcement.
    pub source: Option<ChatSource>,
}

/// Origin of an extra chat list position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum ChatSource {
    /// A chat promoted by the selected MTProto proxy.
    #[serde(rename = "chatSourceMtprotoProxy")]
    MtprotoProxy,
    /// Public service announcement or another future source.
    #[serde(other)]
    Other,
}

fn deserialize_order<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Order {
        String(String),
        Integer(i64),
    }
    match Order::deserialize(d)? {
        Order::String(s) => s.parse().map_err(serde::de::Error::custom),
        Order::Integer(n) => Ok(n),
    }
}

/// Scope classification from TDLib's chat type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum ChatType {
    /// A direct chat.
    #[serde(rename = "chatTypePrivate")]
    Private,
    /// An encrypted direct chat.
    #[serde(rename = "chatTypeSecret")]
    Secret,
    /// A basic group.
    #[serde(rename = "chatTypeBasicGroup")]
    BasicGroup,
    /// A supergroup or broadcast channel.
    #[serde(rename = "chatTypeSupergroup")]
    Supergroup {
        /// True for broadcast channels.
        is_channel: bool,
    },
    /// A chat type introduced by a newer TDLib.
    #[serde(other)]
    Other,
}

/// Chat shown in a list or folder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Chat {
    /// TDLib chat ID.
    pub id: i64,
    /// Display title.
    pub title: String,
    /// Count of unread messages.
    #[serde(default)]
    pub unread_count: i32,
    /// Unread mentions in the conversation.
    #[serde(default, rename = "unread_mention_count")]
    pub unread_mentions: i32,
    /// Chat should be shown as a forum.
    #[serde(default)]
    pub view_as_topics: bool,
    /// Inbox read boundary used to position the unread anchor.
    #[serde(default)]
    pub last_read_inbox_message_id: i64,
    /// Chat classification.
    #[serde(rename = "type")]
    pub kind: ChatType,
    /// Last visible message, if any.
    pub last_message: Option<Message>,
    /// Positions in the resolved chat lists.
    #[serde(default)]
    pub positions: Vec<ChatPosition>,
}

/// TDLib custom folder label.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatFolderName {
    /// Display name and its entities.
    pub text: FormattedText,
}

/// Custom chat folder summary.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatFolder {
    /// Folder identifier.
    pub id: i32,
    /// Display name.
    pub name: ChatFolderName,
}

/// Message routing scope in a threaded or forum conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "@type")]
pub enum MessageTopic {
    /// Message thread.
    #[serde(rename = "messageTopicThread")]
    Thread {
        /// TDLib message thread ID.
        message_thread_id: i64,
    },
    /// Forum topic.
    #[serde(rename = "messageTopicForum")]
    Forum {
        /// Forum topic ID.
        forum_topic_id: i32,
    },
    /// Topic in a channel's direct messages.
    #[serde(rename = "messageTopicDirectMessages")]
    DirectMessages {
        /// Direct messages topic ID.
        direct_messages_chat_topic_id: i64,
    },
    /// Saved Messages topic.
    #[serde(rename = "messageTopicSavedMessages")]
    SavedMessages {
        /// Saved Messages topic ID.
        saved_messages_topic_id: i64,
    },
    /// A topic type this client does not recognize.
    #[serde(other)]
    Other,
}

impl MessageTopic {
    /// Identifier within the conversation.
    pub fn id(self) -> Option<i64> {
        match self {
            Self::Thread { message_thread_id } => Some(message_thread_id),
            Self::Forum { forum_topic_id } => Some(i64::from(forum_topic_id)),
            Self::DirectMessages {
                direct_messages_chat_topic_id,
            } => Some(direct_messages_chat_topic_id),
            Self::SavedMessages {
                saved_messages_topic_id,
            } => Some(saved_messages_topic_id),
            Self::Other => None,
        }
    }
}

/// Forum topic metadata.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ForumTopicInfo {
    /// Group or channel containing the topic.
    pub chat_id: i64,
    /// Topic ID.
    pub forum_topic_id: i32,
    /// Display title.
    pub name: String,
    /// Topic is closed.
    pub is_closed: bool,
    /// Topic is hidden in Telegram.
    pub is_hidden: bool,
}

/// Forum topic and last message.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ForumTopic {
    /// Topic attributes.
    pub info: ForumTopicInfo,
    /// Last visible message.
    pub last_message: Option<Message>,
}

/// Cursor for fetching another page of forum topics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ForumOffset {
    /// Last activity date in the previous page.
    pub date: i32,
    /// Last message ID in the previous page.
    pub message_id: i64,
    /// Last topic ID in the previous page.
    pub forum_topic_id: i32,
}

/// Forum topics page from TDLib.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ForumTopics {
    /// Approximate matching topic count.
    pub total_count: i32,
    /// Topics on this page.
    pub topics: Vec<ForumTopic>,
    /// Next page's date.
    pub next_offset_date: i32,
    /// Next page's message cursor.
    pub next_offset_message_id: i64,
    /// Next page's forum topic cursor.
    pub next_offset_forum_topic_id: i32,
}

impl ForumTopics {
    /// Construct the next cursor.
    pub fn next_offset(&self) -> ForumOffset {
        ForumOffset {
            date: self.next_offset_date,
            message_id: self.next_offset_message_id,
            forum_topic_id: self.next_offset_forum_topic_id,
        }
    }
}

/// Rich text. Entity positions use UTF-16 code units.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct FormattedText {
    /// Plain text.
    pub text: String,
    /// Entities relevant to link analysis.
    #[serde(default)]
    pub entities: Vec<TextEntity>,
}

/// Span in a Telegram text object.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TextEntity {
    /// Starting UTF-16 code unit.
    pub offset: u32,
    /// Length in UTF-16 code units.
    pub length: u32,
    /// Span's semantic type.
    #[serde(rename = "type")]
    pub kind: TextEntityType,
}

/// Text entity classification used by the privacy layer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum TextEntityType {
    /// A URL contained within the visible span.
    #[serde(rename = "textEntityTypeUrl")]
    Url,
    /// A hyperlink whose displayed text can differ from its destination.
    #[serde(rename = "textEntityTypeTextUrl")]
    TextUrl {
        /// Actual target of the link.
        url: String,
    },
    /// Bold text.
    #[serde(rename = "textEntityTypeBold")]
    Bold,
    /// Italic text.
    #[serde(rename = "textEntityTypeItalic")]
    Italic,
    /// Inline code.
    #[serde(rename = "textEntityTypeCode")]
    Code,
    /// Preformatted code with an optional language label.
    #[serde(rename = "textEntityTypePreCode")]
    PreCode {
        /// Syntax language.
        language: String,
    },
    /// Preformatted text.
    #[serde(rename = "textEntityTypePre")]
    Pre,
    /// Text hidden until revealed.
    #[serde(rename = "textEntityTypeSpoiler")]
    Spoiler,
    /// Any other formatting or annotation.
    #[serde(other)]
    Other,
}

/// A user or chat that sent a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(tag = "@type")]
pub enum Sender {
    /// User identity.
    #[serde(rename = "messageSenderUser")]
    User {
        /// TDLib user ID.
        user_id: i64,
    },
    /// Chat identity, such as a post sent on behalf of a channel.
    #[serde(rename = "messageSenderChat")]
    Chat {
        /// TDLib chat ID.
        chat_id: i64,
    },
    /// Unrecognized sender.
    #[serde(other)]
    Other,
}

impl Sender {
    /// Native identifier for archival metadata.
    pub fn id(self) -> Option<i64> {
        match self {
            Self::User { user_id } => Some(user_id),
            Self::Chat { chat_id } => Some(chat_id),
            Self::Other => None,
        }
    }
}

/// A reply target in message history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum MessageReplyTo {
    /// Reply to a message.
    #[serde(rename = "messageReplyToMessage")]
    Message {
        /// Chat containing the referenced message.
        chat_id: i64,
        /// Target message ID.
        message_id: i64,
    },
    /// Story or a future target type.
    #[serde(other)]
    Other,
}

/// Time bomb attached to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum SelfDestruct {
    /// Ends after a viewing interval.
    #[serde(rename = "messageSelfDestructTypeTimer")]
    Timer {
        /// Viewing duration in seconds.
        self_destruct_time: i32,
    },
    /// Ends immediately after viewing.
    #[serde(rename = "messageSelfDestructTypeImmediately")]
    Immediately,
    /// A future TDLib type.
    #[serde(other)]
    Other,
}

/// File state reported by TDLib.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct File {
    /// File identifier for downloads and updates.
    pub id: i32,
    /// File length if known.
    pub size: i64,
    /// Reported expected length.
    pub expected_size: i64,
    /// Native cache status.
    pub local: LocalFile,
    /// Stable remote identity, when the native client has the remote file.
    #[serde(default)]
    pub remote: Option<RemoteFile>,
}

/// Stable remote file identity used for account-local cache keys.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteFile {
    /// A unique identifier for this encoded file rendition.
    pub unique_id: String,
}

/// Native cache and download progress.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LocalFile {
    /// Path of the downloaded data if available.
    pub path: String,
    /// File is eligible for downloading.
    pub can_be_downloaded: bool,
    /// File is actively downloading.
    pub is_downloading_active: bool,
    /// File is fully available at the path.
    pub is_downloading_completed: bool,
    /// Bytes currently downloaded.
    pub downloaded_size: i64,
}

/// File and dimensions of a photo rendition.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PhotoSize {
    /// Associated file.
    pub photo: File,
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
}

/// Photo renditions offered by Telegram.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Photo {
    /// Available sizes and associated file IDs.
    pub sizes: Vec<PhotoSize>,
}

/// Thumbnail rendition reported by TDLib.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Thumbnail {
    /// Thumbnail width in pixels.
    pub width: i32,
    /// Thumbnail height in pixels.
    pub height: i32,
    /// Downloadable thumbnail.
    pub file: File,
}

/// Video metadata and file state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Video {
    /// Associated file.
    pub video: File,
    /// Content type, if supplied.
    pub mime_type: String,
    /// Original filename.
    #[serde(default)]
    pub file_name: String,
    /// Runtime in seconds.
    #[serde(default)]
    pub duration: i32,
    /// Video pixels, horizontally.
    #[serde(default)]
    pub width: i32,
    /// Video pixels, vertically.
    #[serde(default)]
    pub height: i32,
    /// Low-resolution preview.
    #[serde(default)]
    pub thumbnail: Option<Thumbnail>,
}

/// Telegram sticker encoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum StickerFormat {
    /// Static WebP.
    #[default]
    #[serde(rename = "stickerFormatWebp")]
    Webp,
    /// Gzip Lottie animation.
    #[serde(rename = "stickerFormatTgs")]
    Tgs,
    /// Video sticker, typically VP9 with alpha.
    #[serde(rename = "stickerFormatWebm")]
    Webm,
    /// An encoding the client does not recognize.
    #[serde(other)]
    Other,
}

/// A sticker and its source file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Sticker {
    /// Encoded format.
    #[serde(default)]
    pub format: StickerFormat,
    /// Sticker width.
    #[serde(default)]
    pub width: i32,
    /// Sticker height.
    #[serde(default)]
    pub height: i32,
    /// Low-resolution preview.
    #[serde(default)]
    pub thumbnail: Option<Thumbnail>,
    /// Encoded sticker source.
    pub sticker: File,
}

/// Telegram's square video note.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VideoNote {
    /// Runtime in seconds.
    #[serde(default)]
    pub duration: i32,
    /// Side length in pixels.
    #[serde(default)]
    pub length: i32,
    /// Low-resolution preview.
    #[serde(default)]
    pub thumbnail: Option<Thumbnail>,
    /// Encoded video.
    pub video: File,
}

/// Voice note metadata and source.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VoiceNote {
    /// Runtime in seconds.
    #[serde(default)]
    pub duration: i32,
    /// Encoded voice file.
    pub voice: File,
}

/// A recorded or imported audio track.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Audio {
    /// Runtime in seconds.
    #[serde(default)]
    pub duration: i32,
    /// Track title, if any.
    #[serde(default)]
    pub title: String,
    /// Original filename.
    #[serde(default)]
    pub file_name: String,
    /// Encoded audio file.
    pub audio: File,
}

/// An animated GIF or video sent as an animation.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Animation {
    /// Animation runtime in seconds.
    #[serde(default)]
    pub duration: i32,
    /// Canvas width in pixels.
    #[serde(default)]
    pub width: i32,
    /// Canvas height in pixels.
    #[serde(default)]
    pub height: i32,
    /// MIME type from the native client.
    #[serde(default)]
    pub mime_type: String,
    /// Original filename.
    #[serde(default)]
    pub file_name: String,
    /// Preview rendition.
    #[serde(default)]
    pub thumbnail: Option<Thumbnail>,
    /// Encoded animated media.
    pub animation: File,
}

/// Document metadata and file state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Document {
    /// Associated file.
    pub document: File,
    /// Original filename.
    pub file_name: String,
}

/// Supported message content and summaries for other content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum Content {
    /// Plain text.
    #[serde(rename = "messageText")]
    Text {
        /// Text with entities.
        text: FormattedText,
    },
    /// Photo and optional caption.
    #[serde(rename = "messagePhoto")]
    Photo {
        /// Downloadable renditions.
        photo: Photo,
        /// Photo caption.
        caption: FormattedText,
    },
    /// Video file and optional caption.
    #[serde(rename = "messageVideo")]
    Video {
        /// Downloadable video.
        video: Video,
        /// Video caption.
        caption: FormattedText,
    },
    /// Document and optional caption.
    #[serde(rename = "messageDocument")]
    Document {
        /// Downloadable document.
        document: Document,
        /// Document caption.
        caption: FormattedText,
    },
    /// Sticker.
    #[serde(rename = "messageSticker")]
    Sticker {
        /// Native sticker.
        sticker: Box<Sticker>,
    },
    /// Animation.
    #[serde(rename = "messageAnimation")]
    Animation {
        /// Animation file and metadata.
        animation: Box<Animation>,
        /// Animation caption.
        caption: FormattedText,
    },
    /// Video note.
    #[serde(rename = "messageVideoNote")]
    VideoNote {
        /// Note file and metadata.
        video_note: Box<VideoNote>,
    },
    /// Voice message.
    #[serde(rename = "messageVoiceNote")]
    VoiceNote {
        /// Voice file and metadata.
        voice_note: Box<VoiceNote>,
        /// Voice caption.
        caption: FormattedText,
    },
    /// Audio track.
    #[serde(rename = "messageAudio")]
    Audio {
        /// Audio file and metadata.
        audio: Box<Audio>,
        /// Optional caption.
        caption: FormattedText,
    },
    /// Dice or similar animation.
    #[serde(rename = "messageDice")]
    Dice,
    /// Content outside this phase's supported model.
    #[serde(other)]
    Other,
}

impl Content {
    /// Text or caption, if known.
    pub fn formatted_text(&self) -> Option<&FormattedText> {
        match self {
            Self::Text { text } => Some(text),
            Self::Photo { caption, .. }
            | Self::Video { caption, .. }
            | Self::Document { caption, .. }
            | Self::Animation { caption, .. }
            | Self::VoiceNote { caption, .. }
            | Self::Audio { caption, .. } => Some(caption),
            _ => None,
        }
    }

    /// Short name for an attached medium, if any.
    pub fn media_kind(&self) -> Option<&'static str> {
        match self {
            Self::Photo { .. } => Some("photo"),
            Self::Video { .. } => Some("video"),
            Self::Document { .. } => Some("document"),
            Self::Sticker { .. } => Some("sticker"),
            Self::Animation { .. } => Some("animation"),
            Self::VideoNote { .. } => Some("video_note"),
            Self::VoiceNote { .. } => Some("voice_note"),
            Self::Audio { .. } => Some("audio"),
            Self::Dice => Some("dice"),
            Self::Text { .. } | Self::Other => None,
        }
    }

    /// Primary file for archival or downloading.
    pub fn file(&self) -> Option<&File> {
        match self {
            Self::Photo { photo, .. } => photo
                .sizes
                .iter()
                .max_by_key(|s| i64::from(s.width) * i64::from(s.height))
                .map(|size| &size.photo),
            Self::Video { video, .. } => Some(&video.video),
            Self::Document { document, .. } => Some(&document.document),
            Self::Sticker { sticker } => Some(&sticker.sticker),
            Self::VideoNote { video_note } => Some(&video_note.video),
            Self::VoiceNote { voice_note, .. } => Some(&voice_note.voice),
            Self::Audio { audio, .. } => Some(&audio.audio),
            Self::Animation { animation, .. } => Some(&animation.animation),
            _ => None,
        }
    }
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<serde::de::IgnoredAny>::deserialize(d)?.is_some())
}

/// Local send state before a final server receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum SendState {
    /// Waiting for a send receipt.
    #[serde(rename = "messageSendingStatePending")]
    Pending,
    /// Sending failed.
    #[serde(rename = "messageSendingStateFailed")]
    Failed,
    /// New state introduced by a future TDLib.
    #[serde(other)]
    Other,
}

/// Fields needed for a conversation, reply and local history.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Message {
    /// Message ID, temporary until a send receipt confirms it.
    pub id: i64,
    /// Owning chat.
    pub chat_id: i64,
    /// Author, when Telegram includes it.
    pub sender_id: Option<Sender>,
    /// Topic or thread, if any.
    pub topic_id: Option<MessageTopic>,
    /// Reply target.
    pub reply_to: Option<MessageReplyTo>,
    /// Creation timestamp in Unix seconds.
    pub date: i64,
    /// Latest edit timestamp, zero if unedited.
    #[serde(default)]
    pub edit_date: i64,
    /// Temporary state of a local send.
    pub sending_state: Option<SendState>,
    /// Sent from the current account.
    #[serde(default)]
    pub is_outgoing: bool,
    /// Sender requested protection against saving or forwarding.
    #[serde(default)]
    pub can_be_saved: bool,
    /// Whether this message was forwarded.
    pub forward_info: Option<ForwardInfo>,
    /// Whether this message includes a reply markup.
    #[serde(default, rename = "reply_markup", deserialize_with = "present")]
    pub has_reply_markup: bool,
    /// Auto-destruction behavior for view-once media.
    pub self_destruct_type: Option<SelfDestruct>,
    /// Current content or caption.
    pub content: Content,
}

/// Original author of a forwarded message.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ForwardInfo {
    /// Visible forwarding source.
    pub origin: MessageOrigin,
}

/// Telegram forwarding source.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
pub enum MessageOrigin {
    /// A user whose identifier can be shown.
    #[serde(rename = "messageOriginUser")]
    User {
        /// Original user ID.
        sender_user_id: i64,
    },
    /// Author who has hidden their account link.
    #[serde(rename = "messageOriginHiddenUser")]
    Hidden {
        /// Displayed name.
        sender_name: String,
    },
    /// Original group or profile chat.
    #[serde(rename = "messageOriginChat")]
    Chat {
        /// Chat identifier.
        sender_chat_id: i64,
    },
    /// Original broadcast channel.
    #[serde(rename = "messageOriginChannel")]
    Channel {
        /// Channel identifier.
        chat_id: i64,
    },
    /// Unrecognized source.
    #[serde(other)]
    Other,
}

/// The current account's public profile fields used by desktop.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Profile {
    /// Telegram user identifier.
    pub id: i64,
    /// Public first name.
    pub first_name: String,
    /// Public last name.
    pub last_name: String,
    /// Account phone number.
    pub phone_number: String,
}

impl std::fmt::Debug for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Profile { [redacted] }")
    }
}
