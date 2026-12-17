//! Typed asynchronous TDLib sessions over a single process-wide receiver.
mod chat_index;
mod command;
mod ffi;
mod model;
mod probe;
mod router;
mod session;

pub use chat_index::ChatIndex;
pub use command::*;
pub use ffi::{set_log_stream_file, set_log_verbosity};
pub use model::*;
pub use probe::{ProbeError, ProbeReport, probe, probe_report};
pub use router::{CloseReport, TdClient, TdRouter};
pub use serde_json::Value;
pub use session::{Event, Reply, SendError, SendReceipt, SponsoredMessage, TdRequests, TdSession};
use std::time::Duration;
use thiserror::Error;

/// Ordered TDLib updates and correlated calls for one client.
pub trait TelegramBackend: Send + Sync {
    /// Submit a raw request. Unmanaged responses appear in the raw inbox.
    ///
    /// # Errors
    /// A malformed request or a closed client rejects submission.
    fn send(&self, request: &Value) -> Result<(), ClientError>;

    /// Read the next update or unmanaged response.
    fn receive(&mut self) -> impl Future<Output = Option<Value>> + Send;

    /// Submit a correlated request. Dropping the future removes its waiter.
    fn call(
        &self,
        request: Value,
        timeout: Duration,
    ) -> impl Future<Output = Result<Value, ClientError>> + Send;

    /// Shut down the backend and await native resource release.
    fn close(self) -> impl Future<Output = Result<CloseReport, ClientError>> + Send;
}

/// Failures at the TDLib boundary.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClientError {
    /// The router could not create its process-wide receiver.
    #[error("TDLib router could not start: {0}")]
    RouterStart(String),
    /// The account directory is already leased to a live session.
    #[error("account already has a session")]
    AccountInUse,
    /// Missing or invalid request fields.
    #[error("invalid TDLib request")]
    InvalidRequest,
    /// Reply was missing or had an unexpected type.
    #[error("invalid TDLib response")]
    InvalidResponse,
    /// The client is no longer accepting requests.
    #[error("TDLib event stream closed")]
    Stopped,
    /// The client exceeded its limit of in-flight correlated requests.
    #[error("too many pending TDLib requests")]
    PendingLimit,
    /// The client's consumer could not keep up with its event stream.
    #[error("TDLib account event queue overflowed")]
    EventOverflow,
    /// An account-specific request timed out.
    #[error("timed out waiting for TDLib response")]
    CallTimeout,
    /// Native TDLib rejected a request.
    #[error("TDLib error {code}: {message}")]
    Td {
        /// Native status code.
        code: i64,
        /// Native error description.
        message: String,
    },
    /// A TDLib object could not be decoded.
    #[error("invalid TDLib JSON")]
    Json(#[from] serde_json::Error),
    /// An account directory could not be opened.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// TDLib never confirmed destruction.
    #[error("timed out waiting for authorizationStateClosed")]
    CloseTimeout,
}

/// Check for an application-level error response.
pub fn check_error(value: &Value) -> Result<(), ClientError> {
    if value["@type"] == "error" {
        return Err(ClientError::Td {
            code: value["code"].as_i64().unwrap_or_default(),
            message: value["message"]
                .as_str()
                .unwrap_or("unknown error")
                .to_owned(),
        });
    }
    Ok(())
}
