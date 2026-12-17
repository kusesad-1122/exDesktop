//! Asynchronous access to the TDLib JSON client.
mod ffi;
mod probe;

use std::ffi::{CString, c_int};
use std::time::{Duration, Instant};

pub use probe::{ProbeError, probe};
pub use serde_json::Value;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Ordered JSON requests and events for a single Telegram client.
pub trait TelegramBackend: Send {
    /// Submit a request. Responses are delivered in the event stream.
    ///
    /// # Errors
    /// Returns an error for a malformed request or a stopped worker.
    fn send(&self, request: &Value) -> Result<(), ClientError>;

    /// Read the next response or update. On end of stream, call `close` for the result.
    fn receive(&mut self) -> impl Future<Output = Option<Value>> + Send;

    /// Shut down the backend and wait for native resource release.
    ///
    /// # Errors
    /// Reports a failed worker or an unconfirmed shutdown.
    fn close(self) -> impl Future<Output = Result<(), ClientError>> + Send;
}

/// Failures at the boundary between the event loop and TDLib.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClientError {
    /// TDLib permits only one simultaneous receiver in a process.
    #[error("the TDLib event stream is in use")]
    Busy,
    /// The request must have a string type discriminator.
    #[error("missing or invalid TDLib request type")]
    InvalidRequest,
    /// The worker has already exited.
    #[error("TDLib event stream closed")]
    Stopped,
    /// Received a message addressed to a different client.
    #[error("unexpected TDLib client identifier")]
    WrongClient,
    /// The TDLib JSON stream could not be decoded.
    #[error("invalid TDLib JSON")]
    Json(#[from] serde_json::Error),
    /// The blocking receiver failed to complete.
    #[error("TDLib receiver failed")]
    Worker(#[from] tokio::task::JoinError),
    /// TDLib never confirmed that the client was destroyed.
    #[error("timed out waiting for authorizationStateClosed")]
    CloseTimeout,
}

/// One native TDLib client. Always await [`TelegramBackend::close`] before exit.
///
/// Dropping the handle disconnects the queue and starts best-effort shutdown.
#[derive(Debug)]
pub struct TdClient {
    id: c_int,
    events: mpsc::Receiver<Value>,
    worker: JoinHandle<Result<(), ClientError>>,
}

impl TdClient {
    /// Reserve the TDLib stream on the supplied runtime's blocking pool.
    /// TDLib emits updates after the first request.
    ///
    /// # Errors
    /// Returns [`ClientError::Busy`] if another receiver is active.
    pub fn open(runtime: &Handle) -> Result<Self, ClientError> {
        let receiver = ffi::Receiver::acquire()?;
        let id = receiver.id;
        // Bound the number of decoded updates held while the consumer is busy.
        let (tx, events) = mpsc::channel(64);
        let worker = runtime.spawn_blocking(move || run(receiver, tx));
        Ok(Self { id, events, worker })
    }

    /// Native identifier carried in the `@client_id` field of this client's updates.
    #[must_use]
    pub fn id(&self) -> i32 {
        self.id
    }
}

impl TelegramBackend for TdClient {
    fn send(&self, request: &Value) -> Result<(), ClientError> {
        if self.events.is_closed() {
            return Err(ClientError::Stopped);
        }
        if !request["@type"].is_string() {
            return Err(ClientError::InvalidRequest);
        }
        let json =
            CString::new(serde_json::to_vec(request)?).map_err(|_| ClientError::InvalidRequest)?;
        ffi::send(self.id, &json);
        Ok(())
    }

    async fn receive(&mut self) -> Option<Value> {
        self.events.recv().await
    }

    async fn close(mut self) -> Result<(), ClientError> {
        // Also wakes a worker blocked on a full queue.
        self.events.close();
        self.worker.await?
    }
}

// Limit the delay before the worker notices a dropped consumer.
const POLL: Duration = Duration::from_millis(200);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

fn is_closed(event: &Value) -> bool {
    event["@type"] == "updateAuthorizationState"
        && event["authorization_state"]["@type"] == "authorizationStateClosed"
}

fn run(mut receiver: ffi::Receiver, events: mpsc::Sender<Value>) -> Result<(), ClientError> {
    let mut outcome = Ok(());
    while !events.is_closed() {
        match receiver.receive(POLL) {
            Ok(None) => continue,
            Ok(Some(event)) => {
                if is_closed(&event) {
                    return Ok(());
                }
                if events.blocking_send(event).is_err() {
                    break;
                }
            }
            Err(error) => {
                outcome = Err(error);
                break;
            }
        }
    }

    ffi::send(receiver.id, cr#"{"@type":"close"}"#);
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    while Instant::now() < deadline {
        match receiver.receive(POLL) {
            Ok(Some(event)) if is_closed(&event) => return outcome,
            Err(error) if outcome.is_ok() => outcome = Err(error),
            _ => {}
        }
    }
    Err(ClientError::CloseTimeout)
}
