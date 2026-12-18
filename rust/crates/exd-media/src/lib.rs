//! Resource limits, asynchronous media decoding and native playback.
mod cache;
mod decode;
mod video;
mod voice;

pub use cache::{DiskCache, MediaCache, MediaStats};
pub use decode::{Bitmap, DecodePool, Format, ImageSource, Limits};
pub use video::{AudioPlayer, FrameInfo, NativeFrame, Usage, VideoDecoder, release_memory, usage};
#[cfg(target_os = "macos")]
pub use video::{MetalCache, MetalPlane};
pub use voice::Voice;

use std::io;

/// An unavailable format, corrupt source, or failed platform operation.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An operation on a local file failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The operation would exceed its input or decoded size limit.
    #[error("media exceeds the {0} limit")]
    Limit(&'static str),
    /// The input could not be decoded.
    #[error("media decoding: {0}")]
    Decode(String),
    /// The current platform does not expose this media backend.
    #[error("native media backend unavailable")]
    Unsupported,
    /// A system media operation failed with an OSStatus or a local bridge error.
    #[error("{operation} failed with status {status}")]
    Native {
        /// Failed operation.
        operation: &'static str,
        /// Platform status code.
        status: i32,
    },
}
