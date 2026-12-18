//! Media metadata projection and compact bubble layout.
use std::path::{Path, PathBuf};

use exd_proto::{Content, File, Message, StickerFormat};

use crate::bridge::{MediaAsk, MediaFile, MediaKind, MediaRole};

pub(crate) const PHOTO_MAX_WIDTH: f32 = 264.;
pub(crate) const PHOTO_MAX_HEIGHT: f32 = 176.;
pub(crate) const VIDEO_MAX_WIDTH: f32 = 280.;
pub(crate) const VIDEO_MAX_HEIGHT: f32 = 164.;
pub(crate) const ROUND_SIDE: f32 = 136.;
pub(crate) const VOICE_WIDTH: f32 = 238.;
pub(crate) const VOICE_HEIGHT: f32 = 48.;

/// Projected media data used by the viewport, layout and media worker.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub kind: MediaKind,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    pub primary: MediaFile,
    pub thumb: Option<MediaFile>,
    pub file_name: String,
}

/// Resolved media box inside one bubble.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BoxLayout {
    pub width: f32,
    pub height: f32,
}

fn project_file(file: &File) -> MediaFile {
    MediaFile {
        local_path: (!file.local.path.is_empty()).then(|| PathBuf::from(&file.local.path)),
        file_id: Some(file.id),
        unique_id: file.remote.as_ref().map(|remote| remote.unique_id.clone()),
        size: file.expected_size.max(file.size),
        downloaded: file.local.downloaded_size,
        downloadable: file.local.can_be_downloaded,
    }
}

fn name_from(path: Option<&PathBuf>, fallback: &str) -> String {
    path.and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| fallback.to_owned(), str::to_owned)
}

/// Extract the renderable source metadata from supported message content.
pub(crate) fn source(message: &Message) -> Option<Source> {
    match &message.content {
        Content::Photo { photo, .. } => {
            let largest = photo
                .sizes
                .iter()
                .max_by_key(|size| i64::from(size.width).saturating_mul(i64::from(size.height)))?;
            let smallest = photo
                .sizes
                .iter()
                .min_by_key(|size| i64::from(size.width).saturating_mul(i64::from(size.height)));
            let primary = project_file(&largest.photo);
            let thumb = smallest
                .filter(|size| size.photo.id != largest.photo.id)
                .map(|size| project_file(&size.photo));
            let file_name = name_from(primary.local_path.as_ref(), "photo.jpg");
            Some(Source {
                kind: MediaKind::Photo,
                width: largest.width.max(1) as u32,
                height: largest.height.max(1) as u32,
                duration: 0.,
                primary,
                thumb,
                file_name,
            })
        }
        Content::Video { video, .. } => {
            let primary = project_file(&video.video);
            let thumb = video
                .thumbnail
                .as_ref()
                .map(|thumb| project_file(&thumb.file));
            let file_name = if video.file_name.is_empty() {
                name_from(primary.local_path.as_ref(), "video.mp4")
            } else {
                video.file_name.clone()
            };
            Some(Source {
                kind: MediaKind::Video,
                width: video.width.max(1) as u32,
                height: video.height.max(1) as u32,
                duration: f64::from(video.duration.max(0)),
                primary,
                thumb,
                file_name,
            })
        }
        Content::Sticker { sticker } => {
            let primary = project_file(&sticker.sticker);
            let thumb = sticker
                .thumbnail
                .as_ref()
                .map(|thumb| project_file(&thumb.file));
            Some(Source {
                kind: MediaKind::Sticker(sticker.format),
                width: sticker.width.max(1) as u32,
                height: sticker.height.max(1) as u32,
                duration: 1.6,
                primary,
                thumb,
                file_name: name_from(None, "sticker.webp"),
            })
        }
        Content::Animation { animation, .. } => {
            let primary = project_file(&animation.animation);
            let thumb = animation
                .thumbnail
                .as_ref()
                .map(|thumb| project_file(&thumb.file));
            Some(Source {
                kind: MediaKind::Animation,
                width: animation.width.max(1) as u32,
                height: animation.height.max(1) as u32,
                duration: f64::from(animation.duration.max(0)),
                primary,
                thumb,
                file_name: if animation.file_name.is_empty() {
                    name_from(None, "animation.mp4")
                } else {
                    animation.file_name.clone()
                },
            })
        }
        Content::VideoNote { video_note } => {
            let primary = project_file(&video_note.video);
            let thumb = video_note
                .thumbnail
                .as_ref()
                .map(|thumb| project_file(&thumb.file));
            Some(Source {
                kind: MediaKind::RoundVideo,
                width: video_note.length.max(1) as u32,
                height: video_note.length.max(1) as u32,
                duration: f64::from(video_note.duration.max(0)),
                primary,
                thumb,
                file_name: name_from(None, "video-note.mp4"),
            })
        }
        Content::VoiceNote { voice_note, .. } => {
            let primary = project_file(&voice_note.voice);
            let file_name = name_from(primary.local_path.as_ref(), "voice.ogg");
            Some(Source {
                kind: MediaKind::Voice,
                width: 0,
                height: 0,
                duration: f64::from(voice_note.duration.max(0)),
                primary,
                thumb: None,
                file_name,
            })
        }
        Content::Audio { audio, .. } => {
            let primary = project_file(&audio.audio);
            Some(Source {
                kind: MediaKind::Voice,
                width: 0,
                height: 0,
                duration: f64::from(audio.duration.max(0)),
                primary,
                thumb: None,
                file_name: if audio.file_name.is_empty() {
                    "audio.ogg".into()
                } else {
                    audio.file_name.clone()
                },
            })
        }
        _ => None,
    }
}

/// Roles needed by a visible message at the current UI state.
pub(crate) fn roles_for(source: &Source, lightbox: bool) -> Vec<MediaRole> {
    match source.kind {
        MediaKind::Photo => {
            let mut roles = vec![MediaRole::Thumb, MediaRole::Full];
            if lightbox {
                roles.push(MediaRole::Original);
            }
            roles
        }
        MediaKind::Sticker(_) => vec![MediaRole::Sticker],
        MediaKind::Animation => vec![MediaRole::Full],
        MediaKind::Video | MediaKind::RoundVideo => vec![MediaRole::Poster],
        MediaKind::Voice => vec![MediaRole::Voice],
    }
}

/// Build an owned request for the asynchronous media service.
pub(crate) fn ask(message: &Message, sticker_size: u16, lightbox: bool) -> Option<MediaAsk> {
    let source = source(message)?;
    let roles = roles_for(&source, lightbox);
    Some(MediaAsk {
        message_id: message.id,
        kind: source.kind,
        width: source.width,
        height: source.height,
        duration: source.duration,
        primary: source.primary,
        thumb: source.thumb,
        roles,
        sticker_size: u32::from(sticker_size.clamp(64, 320)),
    })
}

/// Whether the content is a sticker or media-bearing message.
pub(crate) fn is_sticker(content: &Content) -> bool {
    matches!(content, Content::Sticker { .. })
}

/// Whether a message should allocate one of the eight animation slots.
pub(crate) fn animation_candidate(content: &Content) -> bool {
    match content {
        Content::Sticker { sticker } => {
            matches!(sticker.format, StickerFormat::Tgs | StickerFormat::Webm)
        }
        Content::Animation { .. } => true,
        _ => false,
    }
}

/// Metadata-only media box used by both layout and rendering.
pub(crate) fn layout(source: &Source, limit: f32, sticker_size: u16) -> BoxLayout {
    let max_width = limit.max(120.);
    match source.kind {
        MediaKind::Photo => {
            let ratio =
                (f64::from(source.width) / f64::from(source.height.max(1))).clamp(0.4, 3.2) as f32;
            fit(ratio, PHOTO_MAX_WIDTH.min(max_width), PHOTO_MAX_HEIGHT)
        }
        MediaKind::Video => {
            let ratio =
                (f64::from(source.width) / f64::from(source.height.max(1))).clamp(0.7, 2.6) as f32;
            fit(ratio, VIDEO_MAX_WIDTH.min(max_width), VIDEO_MAX_HEIGHT)
        }
        MediaKind::Animation => {
            let ratio =
                (f64::from(source.width) / f64::from(source.height.max(1))).clamp(0.6, 2.2) as f32;
            fit(ratio, VIDEO_MAX_WIDTH.min(max_width), VIDEO_MAX_HEIGHT)
        }
        MediaKind::Sticker(_) => {
            let side = f32::from(sticker_size.clamp(64, 320));
            let ratio = (f64::from(source.width) / f64::from(source.height.max(1)))
                .clamp(0.70, 1.43) as f32;
            let (width, height) = if ratio >= 1. {
                (side, side / ratio)
            } else {
                (side * ratio, side)
            };
            BoxLayout { width, height }
        }
        MediaKind::RoundVideo => BoxLayout {
            width: ROUND_SIDE,
            height: ROUND_SIDE,
        },
        MediaKind::Voice => BoxLayout {
            width: VOICE_WIDTH.min(max_width - 30.),
            height: VOICE_HEIGHT,
        },
    }
}

fn fit(ratio: f32, max_width: f32, max_height: f32) -> BoxLayout {
    let mut width = max_width;
    let mut height = width / ratio;
    if height > max_height {
        height = max_height;
        width = height * ratio;
    }
    BoxLayout { width, height }
}

/// Caption text height estimate in logical pixels.
pub(crate) fn caption_height(text: &str, width: f32) -> f32 {
    let body = text.trim();
    if body.is_empty() {
        return 0.;
    }
    let usable = (width - 24.).max(60.);
    let lines: usize = body
        .lines()
        .take(6)
        .map(|line| {
            let estimate: f32 = line
                .chars()
                .take(240)
                .map(|c| if c.is_ascii() { 7.3 } else { 14. })
                .sum();
            (estimate / usable).ceil().clamp(1., 6.) as usize
        })
        .sum();
    lines.min(6) as f32 * 18.
}
