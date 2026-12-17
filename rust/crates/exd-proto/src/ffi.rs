//! Owned JSON at the TDLib C ABI boundary.
use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    time::Duration,
};

use serde_json::{Value, json};

use crate::ClientError;

mod raw {
    include!(concat!(env!("OUT_DIR"), "/tdjson.rs"));
}

pub(super) fn create() -> i32 {
    // SAFETY: This call has no arguments or caller-owned resources.
    unsafe { raw::td_create_client_id() }
}

pub(super) fn send(id: i32, request: &CStr) {
    // SAFETY: td_send accepts any thread, and copies the NUL-terminated request
    // synchronously. The router supplies an identifier obtained from TDLib.
    unsafe { raw::td_send(id, request.as_ptr()) }
}

// SAFETY contract: ptr is NULL or a TDLib JSON result from this thread. The
// caller must invoke this before the thread makes another receive/execute call.
unsafe fn owned_result(ptr: *const c_char) -> Result<Option<Value>, ClientError> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: A non-NULL TDLib result is NUL terminated and remains valid
    // during parsing. Value owns all parsed data, including string contents.
    let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes();
    Ok(Some(serde_json::from_slice(bytes)?))
}

// Only the process-wide router worker may call this function.
pub(super) fn receive(timeout: Duration) -> Result<Option<Value>, ClientError> {
    // SAFETY: TdRouter creates one worker for the process. Its polling timeout
    // is finite. Parse the result before returning to the receive loop.
    unsafe { owned_result(raw::td_receive(timeout.as_secs_f64())) }
}

pub(super) fn serialize(request: &Value) -> Result<CString, ClientError> {
    CString::new(serde_json::to_vec(request)?).map_err(|_| ClientError::InvalidRequest)
}

fn control(request: Value) -> Result<(), ClientError> {
    let request = serialize(&request)?;
    // SAFETY: control is only called with documented synchronous log commands.
    // The C string lives through td_execute and the result becomes owned
    // before another FFI call on this thread can invalidate the pointer.
    let result = unsafe { owned_result(raw::td_execute(request.as_ptr())) }?
        .ok_or(ClientError::InvalidResponse)?;
    super::check_error(&result)?;
    if result["@type"] != "ok" {
        return Err(ClientError::InvalidResponse);
    }
    Ok(())
}

/// Set the process-wide TDLib logging level using its synchronous API.
///
/// # Errors
/// TDLib may reject the level or return an invalid response.
pub fn set_log_verbosity(level: i32) -> Result<(), ClientError> {
    control(json!({"@type":"setLogVerbosityLevel","new_verbosity_level":level}))
}

/// Route TDLib logs into a file with a native size limit and rotation.
///
/// # Errors
/// TDLib may reject the path or size. The parent directory must exist.
pub fn set_log_stream_file(path: &Path, max_file_size: i64) -> Result<(), ClientError> {
    let path = path.to_str().ok_or(ClientError::InvalidRequest)?;
    control(json!({
        "@type":"setLogStream",
        "log_stream":{
            "@type":"logStreamFile",
            "path":path,
            "max_file_size":max_file_size,
            "redirect_stderr":false
        }
    }))
}
