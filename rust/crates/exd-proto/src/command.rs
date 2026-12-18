//! Typed requests for the pinned TDLib JSON schema.
use std::{fmt, path::PathBuf};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ChatList, ClientError, ForumOffset, MessageTopic};

/// Telegram application credentials. Debug formatting omits the hash.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiCredentials {
    id: i32,
    hash: String,
}
impl ApiCredentials {
    /// Validate a positive ID and 32-digit hex API hash.
    pub fn new(id: i32, hash: String) -> Result<Self, ClientError> {
        if id <= 0 || hash.len() != 32 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(ClientError::InvalidRequest);
        }
        Ok(Self { id, hash })
    }

    /// Validated Telegram application identifier.
    #[must_use]
    pub fn id(&self) -> i32 {
        self.id
    }

    /// Validated 32-digit hexadecimal API hash. Never log this value.
    #[must_use]
    pub fn hash(&self) -> &str {
        &self.hash
    }
}
impl fmt::Debug for ApiCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiCredentials([redacted])")
    }
}

/// MTProto proxy endpoint. The secret is excluded from debug output.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct MtprotoProxy {
    /// IP literal or DNS host.
    pub server: String,
    /// TCP listen port.
    pub port: u16,
    #[serde(rename = "type")]
    kind: ProxyKind,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type", rename_all = "camelCase")]
enum ProxyKind {
    ProxyTypeMtproto {
        #[serde(deserialize_with = "deserialize_proxy_secret")]
        secret: String,
    },
}
impl fmt::Debug for MtprotoProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MtprotoProxy")
            .field("server", &self.server)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl MtprotoProxy {
    /// Create a proxy endpoint with a standard, dd, or ee hex secret.
    pub fn new(server: String, port: u16, secret: String) -> Result<Self, ClientError> {
        if server.is_empty()
            || server.len() > 253
            || port == 0
            || !server
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
            || secret.len() > 540
        {
            return Err(ClientError::InvalidRequest);
        }
        let secret = canonical_secret(&secret).ok_or(ClientError::InvalidRequest)?;
        Ok(Self {
            server,
            port,
            kind: ProxyKind::ProxyTypeMtproto { secret },
        })
    }

    fn td_json(self) -> Value {
        let ProxyKind::ProxyTypeMtproto { secret } = self.kind;
        json!({
            "@type": "proxy",
            "server": self.server,
            "port": self.port,
            "type": {"@type":"proxyTypeMtproto", "secret":secret},
        })
    }
}

// TDLib returns Fake-TLS secrets as Base64URL. Keep the canonical local
// representation hexadecimal so a round trip compares bytes, not encodings.
fn canonical_secret(secret: &str) -> Option<String> {
    if secret.len() > 540 {
        return None;
    }
    let bytes = hex::decode(secret)
        .or_else(|_| URL_SAFE_NO_PAD.decode(secret))
        .ok()?;
    let valid = match bytes.as_slice() {
        [..] if bytes.len() == 16 => true,
        [0xdd, ..] if bytes.len() == 17 => true,
        [0xee, ..] if bytes.len() > 17 => bytes[17..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(c)),
        _ => false,
    };
    valid.then(|| hex::encode(bytes))
}

fn deserialize_proxy_secret<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    canonical_secret(&String::deserialize(d)?)
        .ok_or_else(|| serde::de::Error::custom("invalid MTProto proxy secret"))
}

/// Proxy entry returned by a successful addProxy.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AddedProxy {
    /// Identifier for the stored entry.
    pub id: i32,
    /// Whether this proxy has been enabled.
    pub is_enabled: bool,
    /// Proxy parameters accepted by TDLib.
    pub proxy: MtprotoProxy,
}

/// A forced read action is explicitly authorized by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadMode {
    /// A visibility-triggered read.
    Normal,
    /// An explicit user action to mark the message read.
    ForceRead,
}

/// Common outgoing chat actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatAction {
    /// Compose text.
    Typing,
    /// Cancel a previous action.
    Cancel,
    /// Record voice.
    RecordingVoiceNote,
    /// Upload a document.
    UploadingDocument {
        /// Upload percent.
        progress: u8,
    },
}
impl ChatAction {
    fn td_json(self) -> Value {
        match self {
            Self::Typing => json!({"@type":"chatActionTyping"}),
            Self::Cancel => json!({"@type":"chatActionCancel"}),
            Self::RecordingVoiceNote => json!({"@type":"chatActionRecordingVoiceNote"}),
            Self::UploadingDocument { progress } => {
                json!({"@type":"chatActionUploadingDocument","progress":progress})
            }
        }
    }
}

/// Page of message history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryQuery {
    /// Chat to read.
    pub chat_id: i64,
    /// Message cursor, zero starts with the latest messages.
    pub from_message_id: i64,
    /// Relative result offset accepted by TDLib.
    pub offset: i32,
    /// Requested page size.
    pub limit: u8,
    /// Use only the existing local cache.
    pub only_local: bool,
}

/// Page of a forum topic list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumQuery {
    /// Group that owns the forum.
    pub chat_id: i64,
    /// Optional title search.
    pub query: String,
    /// Multi-part topic cursor.
    pub cursor: ForumOffset,
    /// Requested page size.
    pub limit: u8,
}

/// Quoted text in a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    /// Quoted portion of the original message.
    pub text: String,
    /// UTF-16 position of this quote in the original text.
    pub position: i32,
}

/// Target of a reply, with an optional quote in the same chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyTo {
    /// Original message ID.
    pub message_id: i64,
    /// Selected text, when replying with a quote.
    pub quote: Option<Quote>,
}

/// Text send request, optionally a reply or quote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendText {
    /// Destination chat.
    pub chat_id: i64,
    /// Destination topic, when replying inside a thread.
    pub topic: Option<MessageTopic>,
    /// Original message to reply to, if any.
    pub reply_to: Option<ReplyTo>,
    /// Text to send.
    pub text: String,
}

/// A batch forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    /// Destination chat.
    pub chat_id: i64,
    /// Destination thread or topic.
    pub topic: Option<MessageTopic>,
    /// Source chat.
    pub from_chat_id: i64,
    /// Message IDs in ascending order.
    pub message_ids: Vec<i64>,
    /// Send as copies.
    pub send_copy: bool,
    /// Omit captions when sending as copies.
    pub remove_caption: bool,
}

/// A cancellable TDLib file download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Download {
    /// The TDLib file ID.
    pub file_id: i32,
    /// Download priority from 1 through 32.
    pub priority: u8,
    /// Starting byte offset.
    pub offset: i64,
    /// Maximum byte count, zero requests the whole file.
    pub limit: i64,
}
impl Download {
    /// Request a full-file download at normal priority.
    pub fn whole(file_id: i32) -> Self {
        Self {
            file_id,
            priority: 16,
            offset: 0,
            limit: 0,
        }
    }
}

/// Commands common to the headless client and the desktop UI.
#[non_exhaustive]
pub enum Command {
    /// Obtain the current authorization state without starting login.
    GetAuthorizationState,
    /// Obtain the running native library version.
    GetVersion,
    /// Set the login phone number.
    SetPhoneNumber(String),
    /// Start login with another device.
    RequestQrCode,
    /// Submit the Telegram login code.
    CheckCode(String),
    /// Submit the two-factor password.
    CheckPassword(String),
    /// Submit an email address requested by Telegram.
    SetEmailAddress(String),
    /// Submit the login email code.
    CheckEmailCode(String),
    /// Reset an incomplete login flow or log out the active authorization state.
    LogOut,
    /// Add an MTProto proxy entry, optionally enabling it.
    AddProxy(MtprotoProxy, bool),
    /// Stop routing this account through its current proxy.
    DisableProxy,
    /// Read the current account profile.
    GetMe,
    /// Change local network availability. Useful for offline verification.
    SetNetworkAvailable(bool),
    /// Load more chats, causing ordering updates.
    LoadChats(ChatList, u8),
    /// Snapshot the first page of IDs in a chat list.
    GetChats(ChatList, u8),
    /// Fetch one chat's information.
    GetChat(i64),
    /// Create or load the private chat with one user.
    CreatePrivateChat(i64),
    /// Search locally known Telegram contacts.
    SearchContacts(String),
    /// Read a contact's Telegram profile.
    GetUser(i64),
    /// Create a basic group with the selected contacts.
    CreateGroup {
        /// Name of the group.
        title: String,
        /// Invited contacts.
        users: Vec<i64>,
    },
    /// Create a channel with public access configured separately.
    CreateChannel(String),
    /// Request online status updates for a visible chat.
    OpenChat(i64),
    /// Release the information subscription for a chat that is no longer visible.
    CloseChat(i64),
    /// Fetch message history.
    GetChatHistory(HistoryQuery),
    /// Fetch a page of forum topics.
    GetForumTopics(ForumQuery),
    /// Send text, including a reply or a quote.
    SendText(SendText),
    /// Edit an existing text message.
    EditText {
        /// Owning conversation.
        chat: i64,
        /// Existing message ID.
        message: i64,
        /// Replacement body.
        body: String,
    },
    /// Delete a message locally for this account.
    DeleteLocalMessage {
        /// Owning conversation.
        chat: i64,
        /// Existing message ID.
        message: i64,
    },
    /// Forward a batch of messages.
    ForwardMessages(Forward),
    /// Start a file download and receive progress through updateFile.
    DownloadFile(Download),
    /// Cancel a file download by file ID.
    CancelDownloadFile(i32),
    /// Mark messages as viewed.
    ViewMessages {
        /// Conversation identifier.
        chat_id: i64,
        /// IDs being marked.
        message_ids: Vec<i64>,
        /// Source is explicit or automatic.
        mode: ReadMode,
    },
    /// Send composing activity.
    SendChatAction {
        /// Destination chat.
        chat_id: i64,
        /// Target forum topic or thread.
        topic: Option<MessageTopic>,
        /// Activity to send.
        action: ChatAction,
    },
    /// Advertise whether the account is online.
    SetOnline(bool),
    /// Report a story as open and being viewed.
    OpenStory {
        /// Chat that posted this story.
        story_poster_chat_id: i64,
        /// Story identifier within the chat.
        story_id: i32,
    },
    /// Read sponsored messages for a chat. The privacy layer can block this.
    GetSponsoredMessages(i64),
}

fn text(content: String) -> Value {
    json!({"@type":"formattedText","text":content,"entities":[]})
}

impl Command {
    pub(crate) fn encode(self) -> Value {
        match self {
            Self::GetAuthorizationState => json!({"@type":"getAuthorizationState"}),
            Self::GetVersion => json!({"@type":"getOption","name":"version"}),
            Self::SetPhoneNumber(number) => {
                json!({"@type":"setAuthenticationPhoneNumber","phone_number":number})
            }
            Self::RequestQrCode => {
                json!({"@type":"requestQrCodeAuthentication","other_user_ids":[]})
            }
            Self::CheckCode(code) => json!({"@type":"checkAuthenticationCode","code":code}),
            Self::CheckPassword(password) => {
                json!({"@type":"checkAuthenticationPassword","password":password})
            }
            Self::SetEmailAddress(email) => {
                json!({"@type":"setAuthenticationEmailAddress","email_address":email})
            }
            Self::CheckEmailCode(code) => {
                json!({"@type":"checkAuthenticationEmailCode","code":{"@type":"emailAddressAuthenticationCode","code":code}})
            }
            Self::LogOut => json!({"@type":"logOut"}),
            Self::AddProxy(proxy, enable) => json!({
                "@type":"addProxy","proxy":proxy.td_json(),"enable":enable,"comment":"exDesktop-rs"
            }),
            Self::DisableProxy => json!({"@type":"disableProxy"}),
            Self::GetMe => json!({"@type":"getMe"}),
            Self::SetNetworkAvailable(available) => json!({
                "@type":"setNetworkType","type":{"@type":if available {"networkTypeOther"} else {"networkTypeNone"}}
            }),
            Self::LoadChats(list, limit) => {
                json!({"@type":"loadChats","chat_list":list,"limit":limit})
            }
            Self::GetChats(list, limit) => {
                json!({"@type":"getChats","chat_list":list,"limit":limit})
            }
            Self::GetChat(id) => json!({"@type":"getChat","chat_id":id}),
            Self::CreatePrivateChat(user_id) => {
                json!({"@type":"createPrivateChat","user_id":user_id,"force":false})
            }
            Self::SearchContacts(query) => {
                json!({"@type":"searchContacts","query":query,"limit":60})
            }
            Self::GetUser(user_id) => json!({"@type":"getUser","user_id":user_id}),
            Self::CreateGroup { title, users } => json!({
                "@type":"createNewBasicGroupChat","title":title,"user_ids":users,"message_auto_delete_time":0
            }),
            Self::CreateChannel(title) => json!({
                "@type":"createNewSupergroupChat","title":title,"is_channel":true,"is_forum":false,
                "description":"","message_auto_delete_time":0,"for_import":false
            }),
            Self::OpenChat(chat_id) => json!({"@type":"openChat","chat_id":chat_id}),
            Self::CloseChat(chat_id) => json!({"@type":"closeChat","chat_id":chat_id}),
            Self::GetChatHistory(q) => json!({
                "@type":"getChatHistory","chat_id":q.chat_id,"from_message_id":q.from_message_id,
                "offset":q.offset,"limit":q.limit,"only_local":q.only_local
            }),
            Self::GetForumTopics(q) => json!({
                "@type":"getForumTopics","chat_id":q.chat_id,"query":q.query,"offset_date":q.cursor.date,
                "offset_message_id":q.cursor.message_id,"offset_forum_topic_id":q.cursor.forum_topic_id,"limit":q.limit
            }),
            Self::SendText(s) => {
                let reply = s.reply_to.map(|r| {
                    let quote = r.quote.map(|q| json!({
                        "@type":"inputTextQuote","text":text(q.text),"rich_texts":[],"position":q.position
                    }));
                    json!({"@type":"inputMessageReplyToMessage","message_id":r.message_id,"quote":quote})
                });
                json!({
                    "@type":"sendMessage","chat_id":s.chat_id,"topic_id":s.topic,"reply_to":reply,
                    "input_message_content":{"@type":"inputMessageText","text":text(s.text),"clear_draft":true}
                })
            }
            Self::EditText {
                chat,
                message,
                body,
            } => json!({
                "@type":"editMessageText","chat_id":chat,"message_id":message,"reply_markup":null,
                "input_message_content":{"@type":"inputMessageText","text":text(body),"clear_draft":false}
            }),
            Self::DeleteLocalMessage { chat, message } => json!({
                "@type":"deleteMessages","chat_id":chat,"message_ids":[message],"revoke":false
            }),
            Self::ForwardMessages(f) => json!({
                "@type":"forwardMessages","chat_id":f.chat_id,"topic_id":f.topic,"from_chat_id":f.from_chat_id,
                "message_ids":f.message_ids,"send_copy":f.send_copy,"remove_caption":f.remove_caption
            }),
            Self::DownloadFile(d) => json!({
                "@type":"downloadFile","file_id":d.file_id,"priority":d.priority,"offset":d.offset,
                "limit":d.limit,"synchronous":false
            }),
            Self::CancelDownloadFile(id) => {
                json!({"@type":"cancelDownloadFile","file_id":id,"only_if_pending":false})
            }
            Self::ViewMessages {
                chat_id,
                message_ids,
                mode,
            } => json!({
                "@type":"viewMessages","chat_id":chat_id,"message_ids":message_ids,
                "source":{"@type":"messageSourceChatHistory"},"force_read":mode == ReadMode::ForceRead
            }),
            Self::SendChatAction {
                chat_id,
                topic,
                action,
            } => json!({
                "@type":"sendChatAction","chat_id":chat_id,"topic_id":topic,"action":action.td_json()
            }),
            Self::SetOnline(online) => json!({
                "@type":"setOption","name":"online","value":{"@type":"optionValueBoolean","value":online}
            }),
            Self::OpenStory {
                story_poster_chat_id,
                story_id,
            } => json!({
                "@type":"openStory","story_poster_chat_id":story_poster_chat_id,"story_id":story_id
            }),
            Self::GetSponsoredMessages(chat_id) => {
                json!({"@type":"getChatSponsoredMessages","chat_id":chat_id})
            }
        }
    }
}

pub(crate) fn parameters(root: PathBuf, credentials: ApiCredentials) -> Value {
    json!({
        "@type":"setTdlibParameters",
        "database_directory":root,
        "files_directory":root.join("files"),
        "use_file_database":true,
        "use_chat_info_database":true,
        "use_message_database":true,
        "use_secret_chats":true,
        "api_id":credentials.id,
        "api_hash":credentials.hash,
        "system_language_code":"en",
        "device_model":"exDesktop-rs",
        "application_version":env!("CARGO_PKG_VERSION")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_quote_forum_and_download_wire_fields() {
        let message = Command::SendText(SendText {
            chat_id: -42,
            topic: Some(MessageTopic::Forum { forum_topic_id: 7 }),
            reply_to: Some(ReplyTo {
                message_id: 11,
                quote: Some(Quote {
                    text: "text".into(),
                    position: 3,
                }),
            }),
            text: "reply".into(),
        })
        .encode();
        assert_eq!(message["@type"], "sendMessage");
        assert_eq!(message["topic_id"]["@type"], "messageTopicForum");
        assert_eq!(message["topic_id"]["forum_topic_id"], 7);
        assert_eq!(message["reply_to"]["quote"]["text"]["text"], "text");
        assert_eq!(message["reply_to"]["quote"]["position"], 3);

        let topics = Command::GetForumTopics(ForumQuery {
            chat_id: -42,
            query: String::new(),
            cursor: ForumOffset {
                date: 10,
                message_id: 11,
                forum_topic_id: 7,
            },
            limit: 20,
        })
        .encode();
        assert_eq!(topics["offset_forum_topic_id"], 7);
        assert_eq!(topics["offset_message_id"], 11);
        let view = Command::ViewMessages {
            chat_id: -42,
            message_ids: vec![11],
            mode: ReadMode::ForceRead,
        }
        .encode();
        assert_eq!(view["force_read"], true);
        let download = Command::DownloadFile(Download::whole(13)).encode();
        assert_eq!(download["file_id"], 13);
        assert_eq!(download["synchronous"], false);
    }

    #[test]
    fn fake_tls_proxy_response_uses_canonical_secret() -> Result<(), Box<dyn std::error::Error>> {
        let mut bytes = vec![0xee; 17];
        bytes.extend(b"example.test");
        let proxy = MtprotoProxy::new("127.0.0.1".into(), 1443, hex::encode(&bytes))?;
        let returned = json!({"server":"127.0.0.1","port":1443,"type":{"@type":"proxyTypeMtproto","secret":URL_SAFE_NO_PAD.encode(bytes)}});
        assert_eq!(serde_json::from_value::<MtprotoProxy>(returned)?, proxy);
        Ok(())
    }
}
