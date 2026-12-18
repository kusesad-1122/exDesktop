//! Deterministic media used only by the explicit diagnostic entry points.
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    process::Command,
    sync::Arc,
};

use exd_media::{Format, ImageSource, Limits, MediaCache, VideoDecoder, Voice};
use exd_proto::{
    Content, File, FormattedText, LocalFile, Message, Photo, PhotoSize, RemoteFile, Sender,
    Sticker, StickerFormat, Video, VideoNote, VoiceNote,
};
use flate2::{Compression, write::GzEncoder};
use image::{Delay, Frame, ImageBuffer, ImageFormat, Rgb, Rgba, codecs::gif::GifEncoder};
use serde_json::json;

use crate::Result;

pub(crate) const CHAT: i64 = -420;
pub(crate) const COUNT: usize = 240;
const PHOTOS: usize = 40;

pub(crate) struct Samples {
    pub root: PathBuf,
    pub photos: Vec<(PathBuf, u32, u32)>,
    _temporary: Option<tempfile::TempDir>,
}

impl Samples {
    pub fn prepare() -> Result<Self> {
        let (root, temporary) = match std::env::var_os("EXD_MEDIA_FIXTURE_DIR") {
            Some(path) => (PathBuf::from(path), None),
            None => {
                let directory = tempfile::tempdir()?;
                (directory.path().to_owned(), Some(directory))
            }
        };
        fs::create_dir_all(&root)?;
        let mut photos = Vec::with_capacity(PHOTOS);
        for i in 0..PHOTOS {
            let width = [480, 640, 960, 1280, 1600][i % 5];
            let height = width * 9 / 16;
            let path = root.join(format!("photo-{i:02}.jpg"));
            if !path.exists() {
                let source =
                    ImageBuffer::from_fn(width, height, |x, y| landscape(x, y, width, height, i));
                source.save(&path)?;
            }
            photos.push((path, width, height));
        }
        let result = Self {
            root,
            photos,
            _temporary: temporary,
        };
        result.stickers()?;
        result.movies()?;
        Ok(result)
    }

    fn stickers(&self) -> Result {
        let sticker = self.root.join("sticker.webp");
        if !sticker.exists() {
            let image = ImageBuffer::from_fn(192, 192, |x, y| {
                let x = x as f32 - 96.;
                let y = y as f32 - 96.;
                if x * x / 77f32.powi(2) + y * y / 68f32.powi(2) > 1. {
                    Rgba([0u8, 0, 0, 0])
                } else if ((y + 12.).abs() < 9. && (x.abs() - 23.).abs() < 7.)
                    || ((y - 23. - x * x / 150.).abs() < 4. && x.abs() < 25.)
                {
                    Rgba([43, 37, 27, 255])
                } else {
                    Rgba([238, (177. + 0.3 * y).clamp(0., 255.) as u8, 61, 255])
                }
            });
            image.save_with_format(sticker, ImageFormat::WebP)?;
            image.save_with_format(self.root.join("sticker.png"), ImageFormat::Png)?;
            let mut gif = GifEncoder::new(fs::File::create(self.root.join("sticker.gif"))?);
            let second = image::imageops::flip_vertical(&image);
            gif.encode_frame(Frame::from_parts(
                image,
                0,
                0,
                Delay::from_numer_denom_ms(90, 1),
            ))?;
            gif.encode_frame(Frame::from_parts(
                second,
                0,
                0,
                Delay::from_numer_denom_ms(120, 1),
            ))?;
        }
        self.encode(
            "sticker-anim.webp",
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=192x192:rate=8",
                "-t",
                "0.3",
                "-c:v",
                "libwebp_anim",
                "-lossless",
                "1",
                "-loop",
                "0",
            ],
        )?;
        let tgs = self.root.join("pulse.tgs");
        let make = |values: serde_json::Value| json!({"a":0,"k":values});
        let key = |at: i32, x: f32, y: f32| json!({"t":at,"s":[x,y,0],"i":{"x":0.42,"y":0.0},"o":{"x":0.58,"y":1.0}});
        let layer = |index: i32, name: &str, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]| {
            json!({
                "ddd":0, "ind":index, "ty":4, "nm":name, "sr":1, "ip":0, "op":60, "st":0, "bm":0,
                "ks":{"o":make(json!(100)),"r":make(json!(0)),
                    "p":{"a":1,"k":[
                        key(0, 76. + x, 98. + y),
                        key(30, 116. + x, 90. + y),
                        key(60, 76. + x, 98. + y)
                    ]},
                    "a":make(json!([0,0,0])),"s":make(json!([100,100,100]))},
                "shapes":[
                    {"ty":"el","nm":"Shape","p":make(json!([0,0])),"s":make(json!([w,h])),"d":1},
                    {"ty":"fl","nm":"Fill","c":make(json!(color)),"o":make(json!(100)),"r":1}
                ]
            })
        };
        let animation = json!({
            "v": "5.7.4", "fr": 30, "ip":0, "op":60, "w":192, "h":192, "assets":[],
            "layers":[
                layer(2, "Left eye", -16., -8., 12., 14., [0.15, 0.13, 0.11, 1.]),
                layer(3, "Right eye", 16., -8., 12., 14., [0.15, 0.13, 0.11, 1.]),
                layer(4, "Smile", 0., 22., 22., 8., [0.15, 0.13, 0.11, 1.]),
                layer(1, "Bouncing smile", 0., 0., 86., 86., [0.33, 0.69, 0.58, 1.])
            ]
        });
        let mut compressed = Vec::new();
        {
            let mut gzip = GzEncoder::new(&mut compressed, Compression::fast());
            gzip.write_all(serde_json::to_string(&animation)?.as_bytes())?;
            gzip.finish()?;
        }
        if fs::read(&tgs).ok().as_deref() != Some(compressed.as_slice()) {
            fs::write(&tgs, compressed)?;
        }
        Ok(())
    }

    fn movies(&self) -> Result {
        self.encode(
            "wide.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                "smptebars=size=640x360:rate=24",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=520:sample_rate=48000",
                "-t",
                "3",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-profile:v",
                "baseline",
                "-g",
                "24",
                "-bf",
                "0",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-c:a",
                "aac",
            ],
        )?;
        self.encode(
            "round.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x320:rate=24",
                "-t",
                "3",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-profile:v",
                "baseline",
                "-g",
                "24",
                "-bf",
                "0",
                "-colorspace",
                "smpte170m",
            ],
        )?;
        self.encode(
            "hevc.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x192:rate=24",
                "-t",
                "1",
                "-c:v",
                "libx265",
                "-pix_fmt",
                "yuv420p",
                "-x265-params",
                "pools=1:frame-threads=1:log-level=error:bframes=0",
                "-tag:v",
                "hvc1",
            ],
        )?;
        self.encode(
            "voice.ogg",
            &[
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=0.5*sin(2*PI*440*t)*(0.3+0.7*sin(2*PI*2.1*t)*sin(2*PI*2.1*t)):s=48000",
                "-t",
                "2.8",
                "-c:a",
                "libopus",
                "-application",
                "voip",
            ],
        )?;
        Ok(())
    }

    fn encode(&self, name: &str, options: &[&str]) -> Result {
        let path = self.root.join(name);
        if path.metadata().is_ok_and(|m| m.len() > 0) {
            return Ok(());
        }
        let temp = tempfile::tempdir_in(&self.root)?;
        let output = temp.path().join(name);
        let command = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-threads",
                "2",
            ])
            .args(options)
            .arg(&output)
            .output()?;
        if !command.status.success() {
            return Err(io::Error::other(format!(
                "fixture encoder {name}: {}",
                String::from_utf8_lossy(&command.stderr)
            ))
            .into());
        }
        fs::rename(output, path)?;
        println!("fixture encoded {name} with system ffmpeg CLI");
        Ok(())
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Build 240 chronological messages mixing every required medium.
    pub(crate) fn messages(&self) -> Vec<Message> {
        let mut messages = Vec::with_capacity(COUNT);
        let mut photo_cursor = 0usize;
        for id in 1..=COUNT as i64 {
            let slot = match id {
                1 | 239 => Some(MessageSlot::Round),
                2 | 240 => Some(MessageSlot::Voice),
                3 | 237 => Some(MessageSlot::Photo(0)),
                4 | 238 => Some(MessageSlot::Tgs),
                _ => match id % 10 {
                    0 | 2 | 5 | 7 => {
                        let index = photo_cursor % PHOTOS;
                        photo_cursor += 1;
                        Some(MessageSlot::Photo(index))
                    }
                    1 => Some(MessageSlot::Webp),
                    3 => Some(MessageSlot::Tgs),
                    4 | 6 => Some(MessageSlot::Voice),
                    8 => Some(MessageSlot::Round),
                    _ => Some(MessageSlot::Wide),
                },
            };
            let Some(slot) = slot else { continue };
            messages.push(self.message(id, slot));
        }
        messages
    }

    fn message(&self, id: i64, slot: MessageSlot) -> Message {
        let outgoing = (238..=240).contains(&id) || id % 2 == 0;
        let (content, date_offset) = match slot {
            MessageSlot::Photo(index) => {
                let (path, width, height) = &self.photos[index % self.photos.len()];
                let file = fixture_file(
                    path,
                    4_000 + i32::try_from(index).unwrap_or(0),
                    &format!("fixture-photo-{index:02}"),
                );
                (
                    Content::Photo {
                        photo: Photo {
                            sizes: vec![PhotoSize {
                                photo: file,
                                width: i32::try_from(*width).unwrap_or(640),
                                height: i32::try_from(*height).unwrap_or(360),
                            }],
                        },
                        caption: FormattedText::default(),
                    },
                    0,
                )
            }
            MessageSlot::Webp => (
                Content::Sticker {
                    sticker: Box::new(Sticker {
                        format: StickerFormat::Webp,
                        width: 192,
                        height: 192,
                        thumbnail: None,
                        sticker: fixture_file(
                            &self.path("sticker.webp"),
                            3_001,
                            "fixture-sticker-webp",
                        ),
                    }),
                },
                1,
            ),
            MessageSlot::Tgs => (
                Content::Sticker {
                    sticker: Box::new(Sticker {
                        format: StickerFormat::Tgs,
                        width: 192,
                        height: 192,
                        thumbnail: None,
                        sticker: fixture_file(
                            &self.path("pulse.tgs"),
                            3_002,
                            "fixture-sticker-tgs",
                        ),
                    }),
                },
                2,
            ),
            MessageSlot::Wide => (
                Content::Video {
                    video: Video {
                        video: fixture_file(&self.path("wide.mp4"), 3_003, "fixture-video-wide"),
                        mime_type: "video/mp4".into(),
                        file_name: "wide.mp4".into(),
                        duration: 3,
                        width: 640,
                        height: 360,
                        thumbnail: None,
                    },
                    caption: FormattedText::default(),
                },
                3,
            ),
            MessageSlot::Round => (
                Content::VideoNote {
                    video_note: Box::new(VideoNote {
                        duration: 3,
                        length: 320,
                        thumbnail: None,
                        video: fixture_file(&self.path("round.mp4"), 3_004, "fixture-video-round"),
                    }),
                },
                4,
            ),
            MessageSlot::Voice => (
                Content::VoiceNote {
                    voice_note: Box::new(VoiceNote {
                        duration: 3,
                        voice: fixture_file(&self.path("voice.ogg"), 3_005, "fixture-voice-opus"),
                    }),
                    caption: FormattedText::default(),
                },
                5,
            ),
        };
        Message {
            id,
            chat_id: CHAT,
            sender_id: Some(Sender::User {
                user_id: 701 + id % 4,
            }),
            topic_id: None,
            reply_to: None,
            date: 1_788_000_000 + id * 10 + date_offset,
            edit_date: 0,
            sending_state: None,
            is_outgoing: outgoing,
            can_be_saved: true,
            forward_info: None,
            has_reply_markup: false,
            self_destruct_type: None,
            content,
        }
    }
}

#[derive(Clone, Copy)]
enum MessageSlot {
    Photo(usize),
    Webp,
    Tgs,
    Wide,
    Round,
    Voice,
}

fn fixture_file(path: &std::path::Path, id: i32, unique_id: &str) -> File {
    let size = fs::metadata(path).map_or(0, |meta| meta.len() as i64);
    File {
        id,
        size,
        expected_size: size,
        local: LocalFile {
            path: path.to_string_lossy().into_owned(),
            can_be_downloaded: true,
            is_downloading_active: false,
            is_downloading_completed: true,
            downloaded_size: size,
        },
        remote: Some(RemoteFile {
            unique_id: unique_id.to_owned(),
        }),
    }
}

fn landscape(x: u32, y: u32, w: u32, h: u32, variant: usize) -> Rgb<u8> {
    let x = x as f32 / w as f32;
    let y = y as f32 / h as f32;
    let t = variant as f32 * 0.37;
    let ridge = 0.45 + 0.10 * (x * 10. + t).sin() + 0.065 * (x * 27. - t).sin();
    let second = 0.66 + 0.09 * (x * 5.9 - t).cos() + 0.03 * (x * 15. + t).sin();
    let light = ((x - 0.21 - 0.025 * (t % 7.)).powi(2) + ((y - 0.29) * 0.58).powi(2)).sqrt();
    let noise = ((x * 2931. + y * 1621.).sin() * 1.9).round() as i16;
    let base = if y > second {
        [31, 69 + (x * 16.) as i16, 65]
    } else if y > ridge {
        [52 + (y * 17.) as i16, 87, 96]
    } else if light < 0.062 {
        [247, 201, 140]
    } else {
        [
            93 + (y * 134.) as i16,
            145 + (y * 89.) as i16,
            186 + (y * 16.) as i16,
        ]
    };
    Rgb(base.map(|value| (value + noise).clamp(0, 255) as u8))
}

pub(crate) async fn check() -> Result {
    let samples = Samples::prepare()?;
    for (name, format) in [
        ("sticker.webp", Format::Raster),
        ("sticker.png", Format::Raster),
        ("sticker.gif", Format::Raster),
        ("sticker-anim.webp", Format::Raster),
        ("photo-00.jpg", Format::Raster),
        ("pulse.tgs", Format::Tgs),
    ] {
        let source = ImageSource::decode(&samples.path(name), format, 162, Limits::default())?;
        let first = source.frame(0);
        assert!(first.pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
        if matches!(name, "sticker.gif" | "sticker-anim.webp" | "pulse.tgs") {
            assert!(source.len() > 1 && first.pixels != source.frame(400).pixels);
        }
        println!(
            "decode {name} {}x{} frames={} bytes={}",
            first.width,
            first.height,
            source.len(),
            source.bytes()
        );
    }

    let voice = Voice::decode(&samples.path("voice.ogg"))?;
    assert!(voice.sample_count() > 50_000 && voice.waveform().iter().any(|&bar| bar > 20));
    println!(
        "OGG/Opus decoded PCM samples={} duration={:.3} waveform_bins={}",
        voice.sample_count(),
        voice.duration(),
        voice.waveform().len()
    );
    let mut player = exd_media::AudioPlayer::from_voice(&voice)?;
    if !player.apply(true, Some(0.3), 1.5, 0.) {
        return Err("CoreAudio rejected the decoded voice".into());
    }
    println!(
        "CoreAudio voice playback start=true paused={} volume=0.0 rate=1.5 duration={:.3}",
        player.apply(false, None, 1.5, 0.),
        player.duration()
    );
    let mut common = exd_media::AudioPlayer::open(&samples.path("wide.mp4"))?;
    let common_duration = common.duration();
    if common_duration < 0.5
        || !common.apply(true, Some(0.2), 1.0, 0.)
        || !common.apply(false, None, 1.0, 0.)
    {
        return Err("CoreAudio failed to open the AAC track".into());
    }
    println!("CoreAudio common AAC playback opened=true duration={common_duration:.3} paused=true");

    let mut cache = MediaCache::new(512 * 1024);
    for i in 0..48 {
        let bitmap = ImageSource::decode(
            &samples.photos[i % PHOTOS].0,
            Format::Raster,
            320,
            Limits::default(),
        )?;
        let bytes = bitmap.bytes();
        assert!(cache.insert(i, bitmap, bytes));
        assert!(cache.stats().bytes <= cache.stats().limit);
    }
    let stats = cache.stats();
    assert!(cache.get(&0).is_none() && cache.get(&47).is_some());
    assert!(stats.peak <= stats.limit && stats.evictions > 0);
    println!(
        "RAM LRU bytes={} peak_bytes={} limit_bytes={} evictions={} oldest_evicted=true",
        stats.bytes, stats.peak, stats.limit, stats.evictions
    );

    for sample in ["wide.mp4", "hevc.mp4"] {
        let mut decoder = VideoDecoder::open(&samples.path(sample), 0.)?;
        let frame = decoder.next(0.)?.ok_or("missing decoded video frame")?;
        let (codec, hardware) = decoder.decoder_info();
        if !hardware {
            return Err("VideoToolbox did not confirm hardware decoding".into());
        }
        println!(
            "VideoToolbox sample={sample} codec={} hardware=true CVPixelBuffer={} NV12={}x{} UV={}x{} bytes={} bt709={}",
            std::str::from_utf8(&codec)?,
            std::str::from_utf8(&frame.info.pixel_format.to_be_bytes())?,
            frame.info.width,
            frame.info.height,
            frame.info.uv_width,
            frame.info.uv_height,
            frame.info.bytes,
            frame.info.bt709
        );
        exd_ui::gpu::check_media_frame(Arc::new(frame)).await?;
    }
    Ok(())
}
