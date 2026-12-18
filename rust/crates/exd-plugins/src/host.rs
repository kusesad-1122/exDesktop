//! Asynchronous operations issued only after plugin policy checks.
mod files;
mod https;

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use exd_proto::{MessageTopic, SendText};

use crate::{HostRequest, Permission};

pub use https::PluginHttps;

/// Maximum UTF-8 body for a host operation.
pub const HOST_BODY_LIMIT: usize = 256 * 1024;

/// Revocable identity of the account and chat that initiated a plugin hook.
#[derive(Clone)]
pub struct HostContext {
    /// Selected account.
    pub account: i64,
    /// Active chat for the operation.
    pub chat: i64,
    /// Topic in the outgoing composer, when present.
    pub topic: Option<MessageTopic>,
    /// Message selected for the menu hook, if any.
    pub message: Option<i64>,
    live: Arc<AtomicBool>,
    operation_live: Option<Arc<AtomicBool>>,
}

impl HostContext {
    /// Create a live binding for a trusted desktop event.
    pub fn new(account: i64, chat: i64, topic: Option<MessageTopic>, message: Option<i64>) -> Self {
        Self {
            account,
            chat,
            topic,
            message,
            live: Arc::new(AtomicBool::new(true)),
            operation_live: None,
        }
    }

    /// Derive a new hook binding from this chat's revocation token.
    pub fn for_hook(&self, topic: Option<MessageTopic>, message: Option<i64>) -> Self {
        Self {
            topic,
            message,
            ..self.clone()
        }
    }

    /// Revoke outstanding requests when the account, chat or privacy state changes.
    pub fn revoke(&self) {
        self.live.store(false, Ordering::Release);
    }

    /// Whether the operation still belongs to the active desktop context.
    pub fn is_current(&self) -> bool {
        self.session_is_current()
            && self
                .operation_live
                .as_ref()
                .is_none_or(|live| live.load(Ordering::Acquire))
    }

    pub(crate) fn session_is_current(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    pub(crate) fn for_operation(&self) -> Self {
        Self {
            operation_live: Some(Arc::new(AtomicBool::new(true))),
            ..self.clone()
        }
    }

    pub(crate) fn cancel_operation(&self) {
        if let Some(live) = &self.operation_live {
            live.store(false, Ordering::Release);
        }
    }
}

/// Redacted failure classes with stable audit tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostFailure {
    /// Invalid operation arguments.
    Invalid,
    /// A directory or file is outside the requested authorization.
    FileBoundary,
    /// HTTP destination or redirect was rejected.
    NetworkDestination,
    /// Link inspection rejected the destination or displayed label.
    LinkDestination,
    /// User context was revoked.
    StaleContext,
    /// I/O or session action failed.
    Failed,
    /// Operation exceeded its time or byte budget.
    Limit,
    /// Sensitive content was rejected.
    Secret,
}

impl HostFailure {
    pub(crate) const fn audit(self) -> (&'static str, &'static str) {
        match self {
            Self::Invalid => ("denied", "invalid_request"),
            Self::FileBoundary => ("blocked", "file_boundary"),
            Self::NetworkDestination => ("blocked", "network_destination"),
            Self::LinkDestination => ("blocked", "link_destination"),
            Self::StaleContext => ("denied", "stale_context"),
            Self::Failed => ("error", "host_operation_failed"),
            Self::Limit => ("blocked", "host_limit"),
            Self::Secret => ("blocked_secret", "payload_redacted"),
        }
    }
}

/// Success value or fixed error, with all text treated as private.
pub type HostOutcome = Result<Option<String>, HostFailure>;

/// A single session mutation. The plugin never chooses an account or chat.
pub enum ChatMutation {
    /// Send through the active chat's account.
    Send(SendText),
    /// Edit the outgoing message selected by the user.
    Edit {
        /// Selected message ID.
        message: i64,
        /// Replacement text.
        text: String,
    },
    /// Delete only the outgoing message selected by the user.
    Delete(i64),
}

/// An already scoped host operation. Adapters receive no Lua state.
pub enum HostOperation {
    /// Read or replace a file under a canonical grant root.
    File {
        /// Granted root.
        root: PathBuf,
        /// Protected application storage root.
        protected: PathBuf,
        /// Normalized path relative to the grant.
        relative: PathBuf,
        /// UTF-8 replacement, or none for a read.
        write: Option<String>,
    },
    /// One HTTPS GET or POST to an approved domain.
    Https {
        /// Validated URL.
        url: url::Url,
        /// Optional POST body. None denotes GET.
        post: Option<String>,
        /// Approved HTTP request headers.
        headers: Vec<(String, String)>,
    },
    /// Read plain text from the clipboard.
    ClipboardRead,
    /// Write approved plain text.
    ClipboardWrite(String),
    /// Present an already inspected URL for manual confirmation.
    OpenLink(String),
    /// Mutate the bound account and chat through its privacy layer.
    Chat(ChatMutation),
}

/// Future returned by a host adapter. Payloads must never be logged.
pub type HostFuture<'a> = Pin<Box<dyn Future<Output = HostOutcome> + Send + 'a>>;

/// Performs authorized operations asynchronously, outside the Lua VM.
pub trait HostAdapter: Send + Sync {
    /// Execute an operation while honoring the revocable user context.
    fn execute(&self, context: HostContext, operation: HostOperation) -> HostFuture<'_>;
}

/// Execute descriptor-relative file access away from the asynchronous workers.
pub async fn plugin_file(
    context: HostContext,
    root: PathBuf,
    protected: PathBuf,
    relative: PathBuf,
    write: Option<String>,
) -> HostOutcome {
    tokio::task::spawn_blocking(move || {
        files::access(&context, &root, &protected, &relative, write.as_deref())
    })
    .await
    .map_err(|_| HostFailure::Failed)?
}

pub(crate) fn action(
    request: &HostRequest,
    scope: &str,
    file: Option<PathBuf>,
    protected: &std::path::Path,
    context: &HostContext,
) -> Result<HostOperation, HostFailure> {
    let args = request.payload.as_slice();
    let target = request.target.as_str();
    match (request.permission, target, args) {
        (Permission::Files, _, args) => {
            let write = match args {
                [] => None,
                [verb] if verb == "read" => None,
                [verb, content] if verb == "write" => Some(content.clone()),
                _ => return Err(HostFailure::Invalid),
            };
            Ok(HostOperation::File {
                root: scope.into(),
                protected: protected.to_owned(),
                relative: file.ok_or(HostFailure::FileBoundary)?,
                write,
            })
        }
        (Permission::Network, _, args) => {
            let (post, headers) = match args {
                [] => (None, &[][..]),
                [method, headers @ ..] if method == "GET" => (None, headers),
                [method, body, headers @ ..] if method == "POST" => (Some(body.clone()), headers),
                _ => return Err(HostFailure::Invalid),
            };
            let url = url::Url::parse(target).map_err(|_| HostFailure::NetworkDestination)?;
            Ok(HostOperation::Https {
                url,
                post,
                headers: https::request_headers(headers)?,
            })
        }
        (Permission::ClipboardRead, "clipboard", []) => Ok(HostOperation::ClipboardRead),
        (Permission::ClipboardWrite, "clipboard", [text]) => {
            Ok(HostOperation::ClipboardWrite(text.clone()))
        }
        (Permission::OpenLink, _, [] | [_]) => {
            let label = args.first().map_or("", String::as_str);
            if !exd_privacy::inspect_link(label, target).is_empty() {
                return Err(HostFailure::LinkDestination);
            }
            Ok(HostOperation::OpenLink(target.into()))
        }
        (Permission::SendMessage, "current", [text]) if valid_message(text) => {
            Ok(HostOperation::Chat(ChatMutation::Send(SendText {
                chat_id: context.chat,
                topic: context.topic,
                reply_to: None,
                text: text.clone(),
            })))
        }
        (Permission::EditDeleteMessage, "edit", [text]) if valid_message(text) => {
            let message = context.message.ok_or(HostFailure::StaleContext)?;
            Ok(HostOperation::Chat(ChatMutation::Edit {
                message,
                text: text.clone(),
            }))
        }
        (Permission::EditDeleteMessage, "delete", []) => Ok(HostOperation::Chat(
            ChatMutation::Delete(context.message.ok_or(HostFailure::StaleContext)?),
        )),
        _ => Err(HostFailure::Invalid),
    }
}

fn valid_message(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 4096
}
