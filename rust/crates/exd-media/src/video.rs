//! Native media and GPU surface ownership. The decoder has one active owner.

use std::path::Path;

use crate::Error;

/// Dimensions, matrix and actual backing bytes of an NV12 video frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameInfo {
    /// Luma width in pixels.
    pub width: u32,
    /// Luma height in pixels.
    pub height: u32,
    /// Chroma plane width in texels.
    pub uv_width: u32,
    /// Chroma plane height in texels.
    pub uv_height: u32,
    /// CoreVideo FourCC, either 420v or 420f.
    pub pixel_format: u32,
    /// Nonzero when tagged BT.709.
    pub bt709: u32,
    /// CoreVideo allocation size, including row alignment.
    pub bytes: u64,
    /// Presentation time in seconds.
    pub pts: f64,
}

impl FrameInfo {
    /// Whether the YUV levels use the full sample range.
    pub fn full_range(self) -> bool {
        self.pixel_format == u32::from_be_bytes(*b"420f")
    }
}

/// Process resident and CPU usage on the current platform.
#[derive(Debug, Clone, Copy, Default)]
pub struct Usage {
    /// Current resident size in bytes.
    pub rss: u64,
    /// Maximum resident size in bytes.
    pub peak: u64,
    /// Cumulative user and system CPU time in seconds.
    pub cpu_seconds: f64,
}

/// Read macOS process counters. Unavailable counters are zero.
pub fn usage() -> Usage {
    let mut snapshot = Usage::default();
    #[cfg(target_os = "macos")]
    // SAFETY: Each out-pointer references a distinct initialized field for
    // the duration of this synchronous query.
    unsafe {
        ffi::exd_usage(
            &mut snapshot.rss,
            &mut snapshot.peak,
            &mut snapshot.cpu_seconds,
        );
    }
    #[cfg(not(target_os = "macos"))]
    let _ = &mut snapshot;
    snapshot
}

#[cfg(target_os = "macos")]
mod ffi {
    use super::FrameInfo;
    use std::ffi::{c_char, c_void};
    unsafe extern "C" {
        pub fn exd_video_open(path: *const c_char, seconds: f64, error: *mut i32) -> *mut c_void;
        pub fn exd_video_next(
            handle: *mut c_void,
            minimum: f64,
            info: *mut FrameInfo,
            error: *mut i32,
        ) -> *mut c_void;
        pub fn exd_video_codec(handle: *mut c_void) -> u32;
        pub fn exd_video_hardware(handle: *mut c_void) -> bool;
        pub fn exd_native_release(handle: *mut c_void);
        pub fn exd_texture_cache(device: *mut c_void) -> *mut c_void;
        pub fn exd_texture_plane(
            cache: *mut c_void,
            pixel: *mut c_void,
            plane: usize,
        ) -> *mut c_void;
        pub fn exd_texture_retain_metal(plane: *mut c_void) -> *mut c_void;
        pub fn exd_texture_flush(cache: *mut c_void);
        pub fn exd_audio_open(path: *const c_char, data: *const u8, size: usize) -> *mut c_void;
        pub fn exd_audio_apply(
            handle: *mut c_void,
            play: bool,
            position: f64,
            rate: f32,
            volume: f32,
        ) -> bool;
        pub fn exd_audio_duration(handle: *mut c_void) -> f64;
        pub fn exd_usage(rss: *mut u64, peak: *mut u64, cpu: *mut f64);
        pub fn exd_release_memory();
    }
}

/// Ask the platform allocator to return freed decoded pages to the system.
pub fn release_memory() {
    #[cfg(target_os = "macos")]
    // SAFETY: This function takes no pointers and may be called at any time.
    unsafe {
        ffi::exd_release_memory();
    }
}

#[cfg(target_os = "macos")]
struct Owned(std::ptr::NonNull<std::ffi::c_void>);

#[cfg(target_os = "macos")]
impl Owned {
    fn new(raw: *mut std::ffi::c_void) -> Option<Self> {
        std::ptr::NonNull::new(raw).map(Self)
    }

    fn ptr(&self) -> *mut std::ffi::c_void {
        self.0.as_ptr()
    }
}

#[cfg(target_os = "macos")]
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: Only +1 references returned by the bridge enter Owned.
        unsafe { ffi::exd_native_release(self.ptr()) }
    }
}

#[cfg(target_os = "macos")]
fn path_c(path: &Path) -> Result<std::ffi::CString, Error> {
    std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| Error::Decode("invalid local media path".into()))
}

/// One VideoToolbox decoder for a local H.264 or HEVC movie.
pub struct VideoDecoder {
    #[cfg(target_os = "macos")]
    raw: Owned,
}

// SAFETY: The reader is moved between blocking workers only with exclusive
// ownership. All native decode callbacks are drained before returning.
#[cfg(target_os = "macos")]
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    /// Open a local movie at the given seek position.
    pub fn open(path: &Path, seek: f64) -> Result<Self, Error> {
        #[cfg(target_os = "macos")]
        {
            let path = path_c(path)?;
            let mut status = 0;
            // SAFETY: The C string and status pointer live through this synchronous open.
            let raw = unsafe { ffi::exd_video_open(path.as_ptr(), seek.max(0.), &mut status) };
            Owned::new(raw)
                .map(|raw| Self { raw })
                .ok_or(Error::Native {
                    operation: "AVAssetReader",
                    status,
                })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (path, seek);
            Err(Error::Unsupported)
        }
    }

    /// Read a decoded frame at or immediately before the requested playhead.
    /// Call on a blocking worker. The decoder stops cleanly at end of stream.
    pub fn next(&mut self, minimum: f64) -> Result<Option<NativeFrame>, Error> {
        #[cfg(target_os = "macos")]
        {
            let mut status = 0;
            let mut info = FrameInfo::default();
            // SAFETY: We exclusively own the reader; both out-pointers remain valid.
            let raw =
                unsafe { ffi::exd_video_next(self.raw.ptr(), minimum, &mut info, &mut status) };
            if let Some(raw) = Owned::new(raw) {
                return Ok(Some(NativeFrame { raw, info }));
            }
            if status != 0 {
                Err(Error::Native {
                    operation: "VideoToolbox decode",
                    status,
                })
            } else {
                Ok(None)
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = minimum;
            Err(Error::Unsupported)
        }
    }

    /// Codec FourCC and the hardware-decoder property of a started session.
    pub fn decoder_info(&self) -> ([u8; 4], bool) {
        #[cfg(target_os = "macos")]
        // SAFETY: These calls synchronously inspect the retained reader.
        unsafe {
            (
                ffi::exd_video_codec(self.raw.ptr()).to_be_bytes(),
                ffi::exd_video_hardware(self.raw.ptr()),
            )
        }
        #[cfg(not(target_os = "macos"))]
        ([0; 4], false)
    }
}

/// An immutable, retained CoreVideo image. Decoding and display share this surface.
pub struct NativeFrame {
    #[cfg(target_os = "macos")]
    raw: Owned,
    /// Physical planes and presentation metadata.
    pub info: FrameInfo,
}

// SAFETY: CVPixelBuffer lifetime is reference counted. The decoder's output is
// immutable to Rust and may be sampled from a different thread.
#[cfg(target_os = "macos")]
unsafe impl Send for NativeFrame {}
// SAFETY: Shared readers do not mutate the pixel buffer or its attachments.
#[cfg(target_os = "macos")]
unsafe impl Sync for NativeFrame {}

#[cfg(target_os = "macos")]
/// A CoreVideo texture cache associated with a Metal device.
pub struct MetalCache(Owned);

// SAFETY: The cache is transferred while idle and used by one render pipeline.
#[cfg(target_os = "macos")]
unsafe impl Send for MetalCache {}

#[cfg(target_os = "macos")]
impl MetalCache {
    /// Create a cache from the Metal device used by the compositor.
    ///
    /// # Safety
    /// The pointer must be a live `id<MTLDevice>` for the duration of this call.
    pub unsafe fn from_device(device: *mut std::ffi::c_void) -> Result<Self, Error> {
        // SAFETY: The caller guarantees the Metal device pointer is valid.
        let raw = unsafe { ffi::exd_texture_cache(device) };
        Owned::new(raw).map(Self).ok_or(Error::Native {
            operation: "CVMetalTextureCacheCreate",
            status: -1,
        })
    }

    /// Import one of the two NV12 planes with no pixel copy.
    pub fn plane(&self, frame: &NativeFrame, index: usize) -> Result<MetalPlane, Error> {
        if index > 1 {
            return Err(Error::Decode("invalid NV12 plane".into()));
        }
        // SAFETY: Both owners keep the cache and pixel buffer alive and the plane exists.
        let raw = unsafe { ffi::exd_texture_plane(self.0.ptr(), frame.raw.ptr(), index) };
        Owned::new(raw).map(MetalPlane).ok_or(Error::Native {
            operation: "CVMetalTextureCacheCreateTextureFromImage",
            status: -1,
        })
    }

    /// Flush idle entries in the system texture cache.
    pub fn flush(&self) {
        // SAFETY: The retained cache remains alive for this call.
        unsafe { ffi::exd_texture_flush(self.0.ptr()) }
    }
}

#[cfg(target_os = "macos")]
/// Retained CoreVideo texture wrapper. Hold it until the GPU finishes sampling.
pub struct MetalPlane(Owned);

// SAFETY: The CoreVideo texture's retain count is thread-safe, and the
// wrapper exposes only a retained read-only Metal texture for GPU sampling.
#[cfg(target_os = "macos")]
unsafe impl Send for MetalPlane {}
// SAFETY: Shared accesses retain the same immutable Metal plane.
#[cfg(target_os = "macos")]
unsafe impl Sync for MetalPlane {}

#[cfg(target_os = "macos")]
impl MetalPlane {
    /// Return a +1 `id<MTLTexture>`; the caller must release or transfer it.
    pub fn retain_metal(&self) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
        // SAFETY: The system texture wrapper is retained by self.
        std::ptr::NonNull::new(unsafe { ffi::exd_texture_retain_metal(self.0.ptr()) })
    }
}

/// Native audio output with playback speed and volume.
pub struct AudioPlayer {
    #[cfg(target_os = "macos")]
    raw: Owned,
}

// SAFETY: All AVAudioPlayer use is restricted to one mutable owner. Playback
// threads in AVFoundation do not call into Rust.
#[cfg(target_os = "macos")]
unsafe impl Send for AudioPlayer {}

impl AudioPlayer {
    /// Open AAC, MP3, WAV, or another system-supported local audio file.
    pub fn open(path: &Path) -> Result<Self, Error> {
        #[cfg(target_os = "macos")]
        {
            let path = path_c(path)?;
            // SAFETY: The valid path is used synchronously and the bytes pointer is null.
            let raw = unsafe { ffi::exd_audio_open(path.as_ptr(), std::ptr::null(), 0) };
            Self::initialized(raw)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = path;
            Err(Error::Unsupported)
        }
    }

    /// Play the PCM output of the Opus decoder through CoreAudio.
    pub fn from_voice(voice: &crate::Voice) -> Result<Self, Error> {
        #[cfg(target_os = "macos")]
        {
            let pcm = voice.wave_file();
            // SAFETY: AVFoundation copies the WAV data before this call returns.
            let raw = unsafe { ffi::exd_audio_open(std::ptr::null(), pcm.as_ptr(), pcm.len()) };
            Self::initialized(raw)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = voice;
            Err(Error::Unsupported)
        }
    }

    #[cfg(target_os = "macos")]
    fn initialized(raw: *mut std::ffi::c_void) -> Result<Self, Error> {
        Owned::new(raw)
            .map(|raw| Self { raw })
            .ok_or(Error::Native {
                operation: "AVAudioPlayer",
                status: -1,
            })
    }

    /// Set transport controls, optionally seeking to a position in seconds.
    pub fn apply(&mut self, playing: bool, seek: Option<f64>, rate: f32, volume: f32) -> bool {
        #[cfg(target_os = "macos")]
        // SAFETY: All mutation requires exclusive access to the live player.
        unsafe {
            ffi::exd_audio_apply(
                self.raw.ptr(),
                playing,
                seek.unwrap_or(-1.),
                rate.clamp(0.5, 2.),
                volume.clamp(0., 1.),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (playing, seek, rate, volume);
            false
        }
    }

    /// Total duration in seconds reported by the native audio decoder.
    pub fn duration(&self) -> f64 {
        #[cfg(target_os = "macos")]
        // SAFETY: The player's retained handle remains valid for the query.
        unsafe {
            ffi::exd_audio_duration(self.raw.ptr())
        }
        #[cfg(not(target_os = "macos"))]
        0.
    }
}
