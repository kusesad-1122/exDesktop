//! Account directories, typed dispatch and correlated responses.
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::router::RequestSlot;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    AddedProxy, ApiCredentials, AuthState, Chat, ChatFolder, ChatPosition, ClientError,
    CloseReport, Command, Content, File, ForumTopics, Message, Profile, TdClient, TdRouter,
    TelegramBackend, check_error, command::parameters,
};

/// A response to a typed command.
#[derive(Debug)]
#[non_exhaustive]
pub enum Reply {
    /// Command succeeded without a payload.
    Ok,
    /// Snapshot of authorization state.
    Authorization(AuthState),
    /// Native TDLib version.
    Version(String),
    /// Newly created proxy entry.
    Proxy(AddedProxy),
    /// Current account profile.
    Profile(Profile),
    /// Result of a contact search.
    Users(Vec<i64>),
    /// Created group and the number of invitations TDLib could not complete.
    CreatedGroup {
        /// New Telegram chat.
        chat_id: i64,
        /// Invitations not accepted by TDLib.
        failed_invitations: usize,
    },
    /// Conversation.
    Chat(Chat),
    /// First page of chat identifiers.
    Chats(Vec<i64>),
    /// Sent message with local ID.
    Message(Message),
    /// Page of history or a batch of sent messages.
    Messages(Vec<Message>),
    /// Forum topics page.
    ForumTopics(ForumTopics),
    /// Current state of a file download.
    File(File),
    /// List of sponsored entries, typed to allow policy to filter it.
    SponsoredMessages(Vec<SponsoredMessage>),
}

/// A sponsored result from TDLib. Contents are unnecessary for filtering.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SponsoredMessage {
    /// Identifier used to report ad interactions.
    pub message_id: i64,
}

/// A server acknowledgement tied to the initial local message ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendReceipt {
    /// Definitive message or failed local message.
    pub message: Message,
    /// Temporary message ID returned by sendMessage or forwardMessages.
    pub old_message_id: i64,
    /// TDLib status code when the send failed.
    pub error_code: Option<i64>,
}
impl SendReceipt {
    /// Match a receipt with the message returned from the send call.
    pub fn matches(&self, pending: &Message) -> bool {
        self.message.chat_id == pending.chat_id && self.old_message_id == pending.id
    }
}

/// A typed unsolicited TDLib update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "@type")]
#[non_exhaustive]
pub enum Event {
    /// Current authorization state.
    #[serde(rename = "updateAuthorizationState")]
    Authorization {
        /// New state.
        authorization_state: AuthState,
    },
    /// Newly available conversation.
    #[serde(rename = "updateNewChat")]
    NewChat {
        /// Chat data and its initial positions.
        chat: Chat,
    },
    /// Updated position in a single list.
    #[serde(rename = "updateChatPosition")]
    ChatPosition {
        /// Chat being moved.
        chat_id: i64,
        /// New position.
        position: ChatPosition,
    },
    /// Latest message and revised ordering.
    #[serde(rename = "updateChatLastMessage")]
    ChatLastMessage {
        /// Updated chat.
        chat_id: i64,
        /// Latest message if any.
        last_message: Option<Message>,
        /// Current positions.
        positions: Vec<ChatPosition>,
    },
    /// Inbox read boundary and count changed.
    #[serde(rename = "updateChatReadInbox")]
    ChatReadInbox {
        /// Conversation identifier.
        chat_id: i64,
        /// Last read inbox message.
        last_read_inbox_message_id: i64,
        /// Remaining unread messages.
        unread_count: i32,
    },
    /// Number of unread mentions changed.
    #[serde(rename = "updateChatUnreadMentionCount")]
    ChatUnreadMentions {
        /// Conversation identifier.
        chat_id: i64,
        /// Remaining unread mentions.
        unread_mention_count: i32,
    },
    /// Online member count of an open group chat.
    #[serde(rename = "updateChatOnlineMemberCount")]
    ChatOnlineMembers {
        /// Conversation identifier.
        chat_id: i64,
        /// Online members reported by TDLib.
        online_member_count: i32,
    },
    /// Custom folders were changed.
    #[serde(rename = "updateChatFolders")]
    ChatFolders {
        /// Current folders.
        chat_folders: Vec<ChatFolder>,
        /// Position of the main chat list among the folders.
        main_chat_list_position: i32,
    },
    /// Newly observed message.
    #[serde(rename = "updateNewMessage")]
    NewMessage {
        /// Full message.
        message: Message,
    },
    /// Server confirmed that a local send finished.
    #[serde(rename = "updateMessageSendSucceeded")]
    MessageSendSucceeded {
        /// Message returned by the server.
        message: Message,
        /// ID of the temporary local message.
        old_message_id: i64,
    },
    /// Server or transport rejected a local send.
    #[serde(rename = "updateMessageSendFailed")]
    MessageSendFailed {
        /// Message in its failed state.
        message: Message,
        /// ID of the temporary local message.
        old_message_id: i64,
        /// TDLib failure.
        error: SendError,
    },
    /// Body or media changed.
    #[serde(rename = "updateMessageContent")]
    MessageContent {
        /// Owning conversation.
        chat_id: i64,
        /// Updated message ID.
        message_id: i64,
        /// New message content.
        new_content: Content,
    },
    /// Edited message metadata changed.
    #[serde(rename = "updateMessageEdited")]
    MessageEdited {
        /// Owning conversation.
        chat_id: i64,
        /// Updated message ID.
        message_id: i64,
        /// Server's edit date in Unix seconds.
        edit_date: i64,
    },
    /// Messages were removed from cache or Telegram.
    #[serde(rename = "updateDeleteMessages")]
    DeleteMessages {
        /// Owning conversation.
        chat_id: i64,
        /// IDs reported together in this update.
        message_ids: Vec<i64>,
        /// True when TDLib considers the messages permanently removed.
        is_permanent: bool,
        /// True when only local data was affected.
        from_cache: bool,
    },
    /// File progress or final path.
    #[serde(rename = "updateFile")]
    File {
        /// Updated download information.
        file: File,
    },
    /// Unused or future update. The async stream remains readable.
    #[serde(other)]
    Other,
}

/// Error attached to a send receipt.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SendError {
    /// Native status code.
    pub code: i64,
    /// Error detail supplied by TDLib.
    pub message: String,
}

impl Event {
    /// Extract a send receipt from either success or failure.
    pub fn receipt(&self) -> Option<SendReceipt> {
        match self {
            Self::MessageSendSucceeded {
                message,
                old_message_id,
            } => Some(SendReceipt {
                message: message.clone(),
                old_message_id: *old_message_id,
                error_code: None,
            }),
            Self::MessageSendFailed {
                message,
                old_message_id,
                error,
            } => Some(SendReceipt {
                message: message.clone(),
                old_message_id: *old_message_id,
                error_code: Some(error.code),
            }),
            _ => None,
        }
    }
}

impl Reply {
    fn decode(mut value: Value) -> Result<Self, ClientError> {
        check_error(&value)?;
        let kind = value["@type"]
            .as_str()
            .ok_or(ClientError::InvalidResponse)?;
        Ok(match kind {
            "ok" => Self::Ok,
            "optionValueString" => Self::Version(serde_json::from_value(value["value"].take())?),
            "addedProxy" => Self::Proxy(serde_json::from_value(value)?),
            "user" => Self::Profile(serde_json::from_value(value)?),
            "users" => Self::Users(serde_json::from_value(value["user_ids"].take())?),
            "createdBasicGroupChat" => Self::CreatedGroup {
                chat_id: serde_json::from_value(value["chat_id"].take())?,
                failed_invitations: value["failed_to_add_members"]["failed_to_add_members"]
                    .as_array()
                    .map_or(0, Vec::len),
            },
            "chat" => Self::Chat(serde_json::from_value(value)?),
            "chats" => Self::Chats(serde_json::from_value(value["chat_ids"].take())?),
            "message" => Self::Message(serde_json::from_value(value)?),
            "messages" => {
                let messages: Vec<Option<Message>> =
                    serde_json::from_value(value["messages"].take())?;
                Self::Messages(messages.into_iter().flatten().collect())
            }
            "forumTopics" => Self::ForumTopics(serde_json::from_value(value)?),
            "file" => Self::File(serde_json::from_value(value)?),
            "sponsoredMessages" => {
                Self::SponsoredMessages(serde_json::from_value(value["messages"].take())?)
            }
            ty if ty.starts_with("authorizationState") => {
                Self::Authorization(serde_json::from_value(value)?)
            }
            _ => return Err(ClientError::InvalidResponse),
        })
    }
}

/// Cloneable call handle. It can submit a command while the session's single
/// consumer continues processing updates. It does not delay session shutdown.
#[derive(Clone)]
pub struct TdRequests(RequestSlot, Option<PathBuf>);

impl TdRequests {
    /// Issue a typed, cancellable call without taking the event receiver.
    pub async fn call(&self, command: Command, timeout: Duration) -> Result<Reply, ClientError> {
        Reply::decode(self.0.call(command.encode(), timeout).await?)
    }
    /// Initialize an account while its independent event consumer runs.
    pub async fn initialize(
        &self,
        credentials: ApiCredentials,
        timeout: Duration,
    ) -> Result<(), ClientError> {
        let dir = self.1.clone().ok_or(ClientError::InvalidRequest)?;
        match Reply::decode(self.0.call(parameters(dir, credentials), timeout).await?)? {
            Reply::Ok => Ok(()),
            _ => Err(ClientError::InvalidResponse),
        }
    }
}

/// One typed Telegram session.
pub struct TdSession<B: TelegramBackend = TdClient> {
    backend: B,
    dir: Option<PathBuf>,
    receipts: VecDeque<SendReceipt>,
}

impl TdSession<TdClient> {
    /// Reserve an account's private TDLib directory and a native client handle.
    pub async fn open_account(root: &Path, account_id: i64) -> Result<Self, ClientError> {
        if account_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let root = root.to_owned();
        let dir = tokio::task::spawn_blocking(move || account_path(root, account_id))
            .await
            .map_err(io::Error::other)??;
        let backend = TdRouter::global()?.open_account(dir.clone())?;
        Ok(Self {
            backend,
            dir: Some(dir),
            receipts: VecDeque::new(),
        })
    }

    /// Obtain a request handle that can be used alongside the update consumer.
    pub fn requests(&self) -> TdRequests {
        TdRequests(self.backend.requests(), self.dir.clone())
    }

    /// Native identifier after the first request.
    pub fn id(&self) -> Option<i32> {
        self.backend.id()
    }

    /// Borrow the account-specific native directory.
    pub fn tdlib_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Supply TDLib parameters for the previously reserved account directory.
    pub async fn initialize(
        &self,
        credentials: ApiCredentials,
        timeout: Duration,
    ) -> Result<(), ClientError> {
        let dir = self.dir.clone().ok_or(ClientError::InvalidRequest)?;
        match Reply::decode(
            self.backend
                .call(parameters(dir, credentials), timeout)
                .await?,
        )? {
            Reply::Ok => Ok(()),
            _ => Err(ClientError::InvalidResponse),
        }
    }
}

impl<B: TelegramBackend> TdSession<B> {
    /// Wrap an existing backend for typed, directory-independent calls.
    pub fn from_backend(backend: B) -> Self {
        Self {
            backend,
            dir: None,
            receipts: VecDeque::new(),
        }
    }

    /// Submit a typed call with a deadline for the corresponding reply.
    pub async fn call(&self, command: Command, timeout: Duration) -> Result<Reply, ClientError> {
        Reply::decode(self.backend.call(command.encode(), timeout).await?)
    }

    /// Deliver the next unsolicited update independently of command replies.
    pub async fn receive(&mut self) -> Result<Option<Event>, ClientError> {
        while let Some(value) = self.backend.receive().await {
            if value.get("@extra").is_none()
                && value["@type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("update"))
            {
                let event: Event = serde_json::from_value(value)?;
                if let Some(receipt) = event.receipt() {
                    if self.receipts.len() == 256 {
                        self.receipts.pop_front();
                    }
                    self.receipts.push_back(receipt);
                }
                return Ok(Some(event));
            }
        }
        Ok(None)
    }

    /// Take the receipt for a local send. The last 256 receipts are kept so
    /// a server update may arrive before the caller handles the send reply.
    pub fn take_receipt(&mut self, pending: &Message) -> Option<SendReceipt> {
        let index = self
            .receipts
            .iter()
            .position(|receipt| receipt.matches(pending))?;
        self.receipts.remove(index)
    }

    /// Wait for shutdown and return the native closure receipt.
    pub async fn close(self) -> Result<CloseReport, ClientError> {
        self.backend.close().await
    }
}

fn account_path(root: PathBuf, account_id: i64) -> io::Result<PathBuf> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if !root.is_dir() {
        let mut recursive = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            recursive.mode(0o700);
        }
        recursive.recursive(true).create(&root)?;
    }
    let mut dir = root.canonicalize()?;
    for part in ["accounts", &account_id.to_string(), "tdlib", "files"] {
        dir.push(part);
        match builder.create(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            result => result?,
        }
        if !std::fs::symlink_metadata(&dir)?.file_type().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "account data path is not a private directory",
            ));
        }
    }
    dir.pop();
    Ok(dir)
}
