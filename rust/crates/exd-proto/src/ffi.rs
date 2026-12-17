//! The process-wide TDLib JSON receiver and its native pointer lifetime.
use std::ffi::{CStr, c_int};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{Semaphore, SemaphorePermit};

use super::ClientError;

mod raw {
    include!(concat!(env!("OUT_DIR"), "/tdjson.rs"));
}

// td_receive consumes one global stream. Hold this permit through the final
// authorizationStateClosed so another client cannot steal the shutdown event.
static STREAM: Semaphore = Semaphore::const_new(1);

pub(super) struct Receiver {
    _permit: SemaphorePermit<'static>,
    pub(super) id: c_int,
}

impl Receiver {
    pub(super) fn acquire() -> Result<Self, ClientError> {
        let permit = STREAM.try_acquire().map_err(|_| ClientError::Busy)?;
        // SAFETY: No arguments or caller-owned resources are required.
        let id = unsafe { raw::td_create_client_id() };
        Ok(Self {
            _permit: permit,
            id,
        })
    }

    pub(super) fn receive(&mut self, timeout: Duration) -> Result<Option<Value>, ClientError> {
        // SAFETY: The exclusive permit serializes td_receive. The timeout is finite.
        let ptr = unsafe { raw::td_receive(timeout.as_secs_f64()) };
        if ptr.is_null() {
            return Ok(None);
        }
        // SAFETY: TDLib owns this NUL-terminated string until the next receive
        // or execute. No execute binding exists and we parse into owned data here.
        let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes();
        let event: Value = serde_json::from_slice(bytes)?;
        if event["@client_id"] != self.id {
            return Err(ClientError::WrongClient);
        }
        Ok(Some(event))
    }
}

pub(super) fn send(id: c_int, request: &CStr) {
    // SAFETY: td_send accepts calls on any thread and consumes the string
    // during this call. The client identifier is passed by value.
    unsafe { raw::td_send(id, request.as_ptr()) }
}
