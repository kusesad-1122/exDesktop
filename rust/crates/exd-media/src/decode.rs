//! Limited raster decoding outside the desktop and render threads.
use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
    sync::Arc,
};

use image::{AnimationDecoder, ImageDecoder, ImageFormat, ImageReader};
use tokio::{sync::Semaphore, task::JoinHandle};

use crate::Error;

const MAX_ENCODED: u64 = 48 * 1024 * 1024;
const MAX_TGS_JSON: u64 = 1024 * 1024;
const MAX_ANIMATION_BYTES: usize = 6 * 1024 * 1024;
const MAX_FRAMES: usize = 32;

/// Source format used by the image decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Detect JPEG, PNG, GIF or WebP from the bitstream.
    Raster,
    /// Telegram's gzip-compressed Lottie animation.
    Tgs,
}

/// Upper dimensions and total decoded pixels checked before allocation.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Largest permitted encoded width or height.
    pub side: u32,
    /// Largest permitted product of source dimensions.
    pub pixels: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            side: 8192,
            pixels: 14_000_000,
        }
    }
}

impl Limits {
    fn check(self, width: u32, height: u32) -> Result<(), Error> {
        if width == 0
            || height == 0
            || width.max(height) > self.side
            || u64::from(width) * u64::from(height) > self.pixels
        {
            Err(Error::Limit("image dimensions or pixel count"))
        } else {
            Ok(())
        }
    }

    fn image(self) -> image::Limits {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(self.side);
        limits.max_image_height = Some(self.side);
        limits.max_alloc = Some(self.pixels.saturating_mul(4));
        limits
    }
}

/// A tightly packed RGBA8 raster at the requested display size.
#[derive(Debug)]
pub struct Bitmap {
    /// Horizontal pixel count.
    pub width: u32,
    /// Vertical pixel count.
    pub height: u32,
    /// Packed, straight-alpha RGBA8 samples.
    pub pixels: Vec<u8>,
}

struct TimedFrame {
    bitmap: Arc<Bitmap>,
    until_ms: u32,
}

/// One decoded image or a small, memory-bounded animation.
pub struct ImageSource {
    frames: Vec<TimedFrame>,
}

impl ImageSource {
    /// Decode the source with the given maximum displayed side in pixels.
    /// Multi-frame sources are sampled into a bounded short loop.
    pub fn decode(path: &Path, format: Format, size: u32, limits: Limits) -> Result<Self, Error> {
        if size == 0 || size > 2560 {
            return Err(Error::Limit("display dimensions"));
        }
        let file = File::open(path)?;
        if file.metadata()?.len() > MAX_ENCODED {
            return Err(Error::Limit("encoded image bytes"));
        }
        let input = BufReader::new(file);
        if format == Format::Tgs {
            return Self::tgs(input, size.min(256), limits);
        }

        let mut reader = ImageReader::new(input).with_guessed_format()?;
        let format = reader
            .format()
            .ok_or_else(|| Error::Decode("unrecognized image".into()))?;
        reader.limits(limits.image());
        match format {
            ImageFormat::Gif | ImageFormat::WebP => {
                Self::raster_animation(path, format, size, limits)
            }
            ImageFormat::Jpeg | ImageFormat::Png => {
                let preflight =
                    ImageReader::new(BufReader::new(File::open(path)?)).with_guessed_format()?;
                let (width, height) = preflight.into_dimensions().map_err(decode_error)?;
                limits.check(width, height)?;
                let decoder = reader.into_decoder().map_err(decode_error)?;
                let image = image::DynamicImage::from_decoder(decoder).map_err(decode_error)?;
                Ok(Self {
                    frames: vec![timed(bitmap(image, size), 100)],
                })
            }
            _ => Err(Error::Decode("unsupported raster format".into())),
        }
    }

    fn raster_animation(
        path: &Path,
        format: ImageFormat,
        size: u32,
        limits: Limits,
    ) -> Result<Self, Error> {
        let input = BufReader::new(File::open(path)?);
        let mut frames = match format {
            ImageFormat::Gif => {
                let mut decoder =
                    image::codecs::gif::GifDecoder::new(input).map_err(decode_error)?;
                let (width, height) = decoder.dimensions();
                limits.check(width, height)?;
                decoder.set_limits(limits.image()).map_err(decode_error)?;
                decoder.into_frames()
            }
            ImageFormat::WebP => {
                let decoder = image::codecs::webp::WebPDecoder::new(input).map_err(decode_error)?;
                let (width, height) = decoder.dimensions();
                limits.check(width, height)?;
                if !decoder.has_animation() {
                    let image = image::DynamicImage::from_decoder(decoder).map_err(decode_error)?;
                    return Ok(Self {
                        frames: vec![timed(bitmap(image, size), 100)],
                    });
                }
                decoder.into_frames()
            }
            _ => return Err(Error::Decode("expected GIF or WebP".into())),
        };
        let mut budget = MAX_ANIMATION_BYTES;
        let mut until = 0u32;
        let mut output = Vec::new();
        while budget > 0 && output.len() < MAX_FRAMES && until < 7000 {
            let Some(frame) = frames.next() else { break };
            let frame = frame.map_err(decode_error)?;
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            until += (numerator / denominator.max(1)).clamp(25, 7000);
            let decoded = bitmap(
                image::DynamicImage::ImageRgba8(frame.into_buffer()),
                size.min(256),
            );
            let bytes = decoded.pixels.len();
            if bytes > budget {
                break;
            }
            budget -= bytes;
            output.push(timed(decoded, until));
        }
        if output.is_empty() {
            Err(Error::Decode("empty raster animation".into()))
        } else {
            Ok(Self { frames: output })
        }
    }

    fn tgs(input: impl Read, size: u32, limits: Limits) -> Result<Self, Error> {
        let mut bytes = String::new();
        flate2::read::GzDecoder::new(input)
            .take(MAX_TGS_JSON + 1)
            .read_to_string(&mut bytes)?;
        if bytes.len() as u64 > MAX_TGS_JSON {
            return Err(Error::Limit("TGS inflated bytes"));
        }
        let animation = rasterlottie::Animation::from_json_str(&bytes).map_err(decode_error)?;
        limits.check(animation.width, animation.height)?;
        let duration = (animation.out_point - animation.in_point) / animation.frame_rate;
        if !duration.is_finite()
            || duration <= 0.
            || duration > 7.
            || animation.layers.len() > 128
            || animation.assets.len() > 128
        {
            return Err(Error::Limit("TGS composition complexity"));
        }
        let prepared = rasterlottie::Renderer::default()
            .prepare(&animation)
            .map_err(decode_error)?;
        let mut config = rasterlottie::RenderConfig::default();
        config.scale = size as f32 / animation.width.max(animation.height) as f32;
        let count = ((duration * 15.).ceil() as usize).clamp(1, 24);
        let mut budget = MAX_ANIMATION_BYTES;
        let mut frames = Vec::with_capacity(count);
        for i in 0..count {
            let frame = animation.in_point
                + (animation.out_point - animation.in_point) * i as f32 / count as f32;
            let mut result = prepared.render_frame(frame, config).map_err(decode_error)?;
            if result.pixels.len() > budget {
                break;
            }
            budget -= result.pixels.len();
            for p in result.pixels.as_chunks_mut::<4>().0 {
                let alpha = u16::from(p[3]);
                if alpha > 0 && alpha < 255 {
                    for channel in &mut p[..3] {
                        *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                    }
                }
            }
            frames.push(timed(
                Bitmap {
                    width: result.width,
                    height: result.height,
                    pixels: result.pixels,
                },
                (1000. * duration * (i + 1) as f32 / count as f32).ceil() as u32,
            ));
        }
        if frames.is_empty() {
            Err(Error::Limit("TGS decoded frame bytes"))
        } else {
            Ok(Self { frames })
        }
    }

    /// Return the frame at a monotonic time in milliseconds, wrapping its loop.
    pub fn frame(&self, ms: u32) -> Arc<Bitmap> {
        let total = self.frames.last().map_or(1, |image| image.until_ms.max(1));
        let phase = ms % total;
        let index = self.frames.partition_point(|frame| frame.until_ms <= phase);
        self.frames[index.min(self.frames.len() - 1)].bitmap.clone()
    }

    /// Total decoded frame bytes, including all animation frames.
    pub fn bytes(&self) -> usize {
        self.frames
            .iter()
            .map(|frame| frame.bitmap.pixels.len())
            .sum()
    }

    /// Number of decoded frames in the bounded loop.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// A constructed source always has at least one frame.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

fn bitmap(image: image::DynamicImage, size: u32) -> Bitmap {
    let rgba = if image.width().max(image.height()) > size {
        image.thumbnail(size, size).into_rgba8()
    } else {
        image.into_rgba8()
    };
    Bitmap {
        width: rgba.width(),
        height: rgba.height(),
        pixels: rgba.into_raw(),
    }
}

fn timed(bitmap: Bitmap, until_ms: u32) -> TimedFrame {
    TimedFrame {
        bitmap: Arc::new(bitmap),
        until_ms,
    }
}

fn decode_error(err: impl std::fmt::Display) -> Error {
    Error::Decode(err.to_string())
}

/// A strict concurrency bound over blocking decode jobs.
#[derive(Clone)]
pub struct DecodePool(Arc<Semaphore>);

impl DecodePool {
    /// Start a pool with the exact maximum of submitted jobs.
    pub fn new(workers: usize) -> Self {
        Self(Arc::new(Semaphore::new(workers)))
    }

    /// Whether a blocking worker slot is currently available.
    pub fn available(&self) -> bool {
        self.0.available_permits() > 0
    }

    /// Admit a job only if it can occupy one of the bounded worker slots.
    pub fn start<T: Send + 'static>(
        &self,
        task: impl FnOnce() -> T + Send + 'static,
    ) -> Option<JoinHandle<T>> {
        let permit = self.0.clone().try_acquire_owned().ok()?;
        Some(tokio::task::spawn_blocking(move || {
            let _permit = permit;
            task()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write as _;

    #[test]
    fn image_dimensions_are_checked_before_allocation() -> Result<(), Error> {
        let temp = tempfile::tempdir().map_err(Error::Io)?;
        let path = temp.path().join("sample.png");
        let image = image::RgbaImage::from_pixel(32, 32, image::Rgba([20, 40, 60, 255]));
        image
            .save_with_format(&path, ImageFormat::Png)
            .map_err(decode_error)?;
        let result = ImageSource::decode(
            &path,
            Format::Raster,
            32,
            Limits {
                side: 16,
                pixels: 256,
            },
        );
        assert!(matches!(result, Err(Error::Limit(_))));
        Ok(())
    }

    #[test]
    fn huge_gzip_tgs_is_rejected_while_inflating() -> Result<(), Error> {
        let temp = tempfile::tempdir().map_err(Error::Io)?;
        let path = temp.path().join("bomb.tgs");
        let file = File::create(&path).map_err(Error::Io)?;
        let mut gzip = GzEncoder::new(file, Compression::fast());
        let inflated = vec![b' '; MAX_TGS_JSON as usize + 1024];
        gzip.write_all(&inflated).map_err(Error::Io)?;
        gzip.finish().map_err(Error::Io)?;
        let result = ImageSource::decode(&path, Format::Tgs, 160, Limits::default());
        assert!(matches!(result, Err(Error::Limit("TGS inflated bytes"))));
        Ok(())
    }
}
