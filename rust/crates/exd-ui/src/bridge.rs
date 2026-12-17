//! Owned data carried between the window and its asynchronous account actors.
use std::{path::PathBuf, sync::Arc};

use exd_core::AppConfig;
use exd_privacy::{Fold, HistoryEntry, PasteWarning, RadarRule};
use exd_proto::{ApiCredentials, AuthState, Chat, ChatList, Event, ForumTopic, Profile, SendText};
use exd_store::{AccountInfo, RadarHit, Snapshot};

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
    /// Stop proxy and close all sessions.
    Shutdown,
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
    /// Shutdown completed.
    Stopped,
}
