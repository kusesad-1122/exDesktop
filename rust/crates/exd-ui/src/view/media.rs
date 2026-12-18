//! Embedded media bubbles, the voice mini-player and the centered lightbox.
use exd_core::Appearance;
use exd_proto::Message;
use iced::{
    Alignment, Border, Color, Length,
    Length::{Fill, Shrink},
    Padding, Rectangle,
    widget::{
        Row, Space, button, column, container, mouse_area, opaque, row, shader, slider, space,
        stack, text,
    },
};

use crate::{
    Msg, View,
    bridge::{MediaAsset, MediaData, MediaKind, MediaRole},
    gpu::media::{Picture, PreparedPicture, Source as ShaderSource},
    media as media_layout,
    state::{Lightbox, State},
    theme::{Emphasis, Palette},
};

use super::{icons, label};

struct PictureProgram(Picture);

impl shader::Program<Msg> for PictureProgram {
    type State = ();
    type Primitive = PreparedPicture;
    fn draw(&self, _: &(), _: iced::mouse::Cursor, _: Rectangle) -> PreparedPicture {
        PreparedPicture::new(self.0.clone())
    }
}

fn picture<'a>(
    source: ShaderSource,
    width: f32,
    height: f32,
    radius: f32,
    progress: Option<f32>,
) -> View<'a> {
    shader(PictureProgram(Picture {
        source,
        radius,
        progress,
        cover: true,
    }))
    .width(width)
    .height(height)
    .into()
}

fn source_from_asset(asset: &MediaAsset, ms: u32, animate: bool) -> Option<ShaderSource> {
    match &asset.data {
        MediaData::Image(image) => Some(ShaderSource::Image(image.frame(if animate {
            ms
        } else {
            0
        }))),
        MediaData::Frame(frame) => Some(ShaderSource::Video(frame.clone())),
        MediaData::Voice(_) => None,
    }
}

fn fmt_time(seconds: f64) -> String {
    let total = seconds.max(0.).round() as u32;
    format!("{}:{:02}", total / 60, total % 60)
}

fn rate_label(rate: f32) -> &'static str {
    if rate < 0.75 {
        "0.5"
    } else if rate < 1.25 {
        "1"
    } else if rate < 1.75 {
        "1.5"
    } else {
        "2"
    }
}

fn round_icon_button<'a>(
    icon: &iced::widget::svg::Handle,
    icon_size: f32,
    diameter: f32,
    msg: Msg,
    p: Palette,
    filled: bool,
) -> View<'a> {
    let background = if filled {
        p.accent
    } else {
        Color::from_rgba(0.03, 0.03, 0.03, 0.58)
    };
    let ink = if filled { p.on_accent } else { Color::WHITE };
    button(
        container(icons::glyph(icon, icon_size, ink))
            .center_x(diameter)
            .center_y(diameter),
    )
    .padding(0)
    .on_press(msg)
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(
                background
                    .scale_alpha(if hovered { 0.85 } else { 1. })
                    .into(),
            ),
            text_color: ink,
            border: Border::default().rounded(diameter / 2.),
            ..Default::default()
        }
    })
    .into()
}

fn flat_icon_button<'a>(
    icon: &iced::widget::svg::Handle,
    msg: Msg,
    ink: Color,
    diameter: f32,
) -> View<'a> {
    button(
        container(icons::glyph(icon, 15., ink))
            .center_x(diameter)
            .center_y(diameter),
    )
    .padding(0)
    .on_press(msg)
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: hovered.then_some(Color::WHITE.scale_alpha(0.12).into()),
            text_color: ink,
            border: Border::default().rounded(diameter / 2.),
            ..Default::default()
        }
    })
    .into()
}

fn progress_slider<'a>(
    p: Palette,
    max: f64,
    value: f64,
    width: impl Into<Length>,
    change: impl Fn(f64) -> Msg + 'a,
) -> View<'a> {
    let max = max.max(0.05);
    slider(0.0..=max, value.clamp(0., max), change)
        .step(0.05)
        .height(12)
        .width(width)
        .style(move |_, _| slider::Style {
            rail: slider::Rail {
                backgrounds: (p.accent.into(), p.muted.scale_alpha(0.42).into()),
                width: 4.,
                border: Border::default().rounded(2.),
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: 5. },
                background: p.accent.into(),
                border_width: 0.,
                border_color: Color::TRANSPARENT,
            },
        })
        .into()
}

fn placeholder<'a>(title: String, width: f32, height: f32, p: Palette, radius: f32) -> View<'a> {
    container(
        column![
            icons::glyph(&icons::DOWNLOAD, 22., p.muted),
            text(title).size(11).color(p.muted),
        ]
        .align_x(Alignment::Center)
        .spacing(4),
    )
    .center_x(width)
    .center_y(height)
    .width(width)
    .height(height)
    .style(move |_| p.solid(p.field, radius))
    .into()
}

/// Neutral streamer-mode placeholder that renders no decoded media.
pub(super) fn masked<'a>(
    source: &media_layout::Source,
    layout: media_layout::BoxLayout,
    p: Palette,
) -> View<'a> {
    let label_text = match source.kind {
        MediaKind::Photo => "图片已遮罩",
        MediaKind::Video | MediaKind::RoundVideo | MediaKind::Animation => "视频已遮罩",
        MediaKind::Sticker(_) => "贴纸已遮罩",
        MediaKind::Voice => "语音已遮罩",
    };
    container(
        column![
            icons::glyph(&icons::GHOST, 20., p.muted),
            text(label_text).size(11).color(p.muted),
        ]
        .align_x(Alignment::Center)
        .spacing(4),
    )
    .center_x(layout.width)
    .center_y(layout.height)
    .width(layout.width)
    .height(layout.height)
    .style(move |_| p.solid(p.elevated, 12.))
    .into()
}

/// Render the media portion of one visible chat bubble.
pub(super) fn bubble<'a>(
    state: &'a State,
    message: &'a Message,
    source: &media_layout::Source,
    layout: media_layout::BoxLayout,
    p: Palette,
) -> View<'a> {
    match source.kind {
        MediaKind::Photo => photo_view(state, message, layout, p),
        MediaKind::Sticker(_) => sticker_view(state, message, layout, p),
        MediaKind::Video | MediaKind::Animation => {
            video_view(state, message, layout, p, false, false)
        }
        MediaKind::RoundVideo => video_view(state, message, layout, p, true, false),
        MediaKind::Voice => voice_view(state, message, layout, p),
    }
}

fn photo_view<'a>(
    state: &'a State,
    message: &Message,
    layout: media_layout::BoxLayout,
    p: Palette,
) -> View<'a> {
    let id = message.id;
    let full = state.media_assets.get(&(id, MediaRole::Full));
    let thumb = state.media_assets.get(&(id, MediaRole::Thumb));
    let asset = full.or(thumb);
    let mut layers: Vec<View<'a>> = Vec::new();
    if let Some(asset) = asset
        && let Some(source) = source_from_asset(asset, 0, false)
    {
        layers.push(picture(
            source,
            layout.width,
            layout.height,
            p.bubble.min(14.),
            None,
        ));
        let badge = if full.is_some() {
            format!("{}×{}", asset.width, asset.height)
        } else {
            "预览".into()
        };
        layers.push(
            container(text(badge).size(10).color(Color::WHITE))
                .padding([2, 6])
                .style(move |_| container::Style {
                    text_color: Some(Color::WHITE),
                    background: Some(Color::from_rgba(0.02, 0.02, 0.02, 0.56).into()),
                    border: Border::default().rounded(7.),
                    ..Default::default()
                })
                .align_x(Alignment::End)
                .align_y(Alignment::End)
                .width(Fill)
                .height(Fill)
                .padding(6.)
                .into(),
        );
        if full.is_none() {
            let loading = state
                .media_progress
                .get(&(id, MediaRole::Full))
                .filter(|(_, total)| *total > 0)
                .map_or_else(
                    || "正在加载清晰图".into(),
                    |(done, total)| format!("{}%", (*done * 100 / *total).clamp(0, 100)),
                );
            layers.push(
                container(text(loading).size(10).color(Color::WHITE))
                    .padding([2, 6])
                    .style(move |_| container::Style {
                        text_color: Some(Color::WHITE),
                        background: Some(Color::from_rgba(0.02, 0.02, 0.02, 0.48).into()),
                        border: Border::default().rounded(7.),
                        ..Default::default()
                    })
                    .align_x(Alignment::Start)
                    .align_y(Alignment::Start)
                    .width(Fill)
                    .height(Fill)
                    .padding(6.)
                    .into(),
            );
        }
    } else {
        let title = if let Some(error) = state.media_errors.get(&(id, MediaRole::Full)) {
            format!("无法加载：{error}")
        } else if let Some((done, total)) = state
            .media_progress
            .get(&(id, MediaRole::Thumb))
            .or_else(|| state.media_progress.get(&(id, MediaRole::Full)))
            .filter(|(_, total)| *total > 0)
        {
            format!("下载 {}%", (*done * 100 / *total).clamp(0, 100))
        } else {
            "正在加载照片".into()
        };
        layers.push(placeholder(
            title,
            layout.width,
            layout.height,
            p,
            p.bubble.min(14.),
        ));
    }
    mouse_area(stack(layers).width(layout.width).height(layout.height))
        .on_press(Msg::OpenLightbox(id))
        .into()
}

fn sticker_view<'a>(
    state: &'a State,
    message: &Message,
    layout: media_layout::BoxLayout,
    p: Palette,
) -> View<'a> {
    let id = message.id;
    let animate = state.foreground && state.active_animations.contains(&id);
    if let Some(asset) = state.media_assets.get(&(id, MediaRole::Sticker))
        && let Some(source) = source_from_asset(asset, state.animation_ms, animate)
    {
        return mouse_area(picture(source, layout.width, layout.height, 0., None))
            .on_press(Msg::OpenLightbox(id))
            .into();
    }
    if let Some(error) = state.media_errors.get(&(id, MediaRole::Sticker)) {
        return container(text(error).size(11).color(p.muted))
            .center_x(layout.width)
            .center_y(layout.height)
            .width(layout.width)
            .height(layout.height)
            .style(move |_| p.solid(p.field, 12.))
            .into();
    }
    container(icons::glyph(&icons::STAR, 26., p.muted.scale_alpha(0.7)))
        .center_x(layout.width)
        .center_y(layout.height)
        .width(layout.width)
        .height(layout.height)
        .into()
}

struct VideoStatus {
    playing: bool,
    position: f64,
    duration: f64,
    rate: f32,
    volume: f32,
    muted: bool,
    has_frame: bool,
}

fn video_status(state: &State, id: i64, fallback_duration: f64) -> VideoStatus {
    let mut status = VideoStatus {
        playing: false,
        position: 0.,
        duration: fallback_duration.max(0.1),
        rate: 1.,
        volume: 1.,
        muted: false,
        has_frame: state.video_frames.contains_key(&id),
    };
    if let Some(video) = &state.video
        && video.message_id == id
    {
        status.playing = video.playing;
        status.position = video.position;
        status.duration = video.duration.max(0.1);
        status.rate = video.rate;
        status.volume = video.volume;
        status.muted = video.muted;
        status.has_frame |= state.video_frames.contains_key(&id);
    }
    status
}

fn video_source_for(state: &State, id: i64) -> Option<ShaderSource> {
    if let Some(frame) = state.video_frames.get(&id) {
        return Some(ShaderSource::Video(frame.clone()));
    }
    let asset = state.media_assets.get(&(id, MediaRole::Poster))?;
    source_from_asset(asset, 0, false)
}

fn video_view<'a>(
    state: &'a State,
    message: &'a Message,
    layout: media_layout::BoxLayout,
    p: Palette,
    round: bool,
    large: bool,
) -> View<'a> {
    let id = message.id;
    let fallback_duration = media_layout::source(message).map_or(0.1, |source| source.duration);
    let status = video_status(state, id, fallback_duration);
    let fraction = (status.position / status.duration).clamp(0., 1.);
    let radius = if round {
        layout.width.min(layout.height) * 0.5
    } else {
        p.bubble.min(14.)
    };
    let picture_source = video_source_for(state, id);
    let mut layers: Vec<View<'a>> = Vec::new();
    if let Some(source) = picture_source {
        let visual = picture(
            source,
            layout.width,
            layout.height,
            radius,
            round.then_some(fraction as f32),
        );
        layers.push(mouse_area(visual).on_press(Msg::ToggleVideo(id)).into());
    } else {
        let title = if let Some(error) = state.media_errors.get(&(id, MediaRole::Poster)) {
            format!("无法加载：{error}")
        } else if let Some((done, total)) = state
            .media_progress
            .get(&(id, MediaRole::Poster))
            .filter(|(_, total)| *total > 0)
        {
            format!("视频下载 {}%", (*done * 100 / *total).clamp(0, 100))
        } else {
            format!("视频 · {}", fmt_time(status.duration))
        };
        layers.push(placeholder(title, layout.width, layout.height, p, radius));
    }
    let play_icon = if status.playing {
        &icons::PAUSE
    } else {
        &icons::PLAY
    };
    let button_size = if round { 34. } else { 40. };
    layers.push(
        container(round_icon_button(
            play_icon,
            if round { 15. } else { 18. },
            button_size,
            Msg::ToggleVideo(id),
            p,
            true,
        ))
        .center_x(Fill)
        .center_y(Fill)
        .width(Fill)
        .height(Fill)
        .into(),
    );
    if round {
        let mute_icon = if status.muted {
            &icons::MUTE
        } else {
            &icons::VOLUME
        };
        layers.push(
            container(round_icon_button(
                mute_icon,
                13.,
                24.,
                Msg::VideoMute(id),
                p,
                false,
            ))
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .width(Fill)
            .height(Fill)
            .padding(5.)
            .into(),
        );
        return stack(layers)
            .width(layout.width)
            .height(layout.height)
            .into();
    }
    let controls = video_controls(state, id, status, p, large);
    layers.push(
        container(controls)
            .align_y(Alignment::End)
            .width(Fill)
            .height(Fill)
            .into(),
    );
    stack(layers)
        .width(layout.width)
        .height(layout.height)
        .into()
}

fn video_controls<'a>(
    _state: &'a State,
    id: i64,
    status: VideoStatus,
    p: Palette,
    large: bool,
) -> View<'a> {
    let bar = progress_slider(p, status.duration, status.position, Fill, move |value| {
        Msg::VideoSeek(id, value)
    });
    let play_icon = if status.playing {
        &icons::PAUSE
    } else {
        &icons::PLAY
    };
    let mute_icon = if status.muted {
        &icons::MUTE
    } else {
        &icons::VOLUME
    };
    let mut controls: Row<'a, Msg, iced::Theme, crate::gpu::Renderer> = row![
        flat_icon_button(play_icon, Msg::ToggleVideo(id), Color::WHITE, 22.),
        text(format!(
            "{} / {}",
            fmt_time(status.position),
            fmt_time(status.duration)
        ))
        .size(10)
        .color(Color::WHITE),
        space::horizontal(),
        button(
            text(format!("{}×", rate_label(status.rate)))
                .size(11)
                .color(Color::WHITE)
        )
        .padding([2, 5])
        .on_press(Msg::VideoRate(id))
        .style(|_, _| button::Style {
            background: Some(Color::from_rgba(1., 1., 1., 0.12).into()),
            text_color: Color::WHITE,
            border: Border::default().rounded(6.),
            ..Default::default()
        }),
        flat_icon_button(mute_icon, Msg::VideoMute(id), Color::WHITE, 22.),
    ]
    .align_y(Alignment::Center)
    .spacing(4);
    if large {
        controls = controls.push(
            slider(0.0..=1.0, status.volume, move |value| {
                Msg::VideoVolume(id, value)
            })
            .step(0.05_f32)
            .height(12)
            .width(76.)
            .style(move |_, _| slider::Style {
                rail: slider::Rail {
                    backgrounds: (Color::WHITE.into(), Color::WHITE.scale_alpha(0.32).into()),
                    width: 3.,
                    border: Border::default().rounded(2.),
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 4. },
                    background: Color::WHITE.into(),
                    border_width: 0.,
                    border_color: Color::TRANSPARENT,
                },
            }),
        );
    }
    controls = controls.push(flat_icon_button(
        &icons::EXPAND,
        Msg::OpenLightbox(id),
        Color::WHITE,
        22.,
    ));
    container(column![bar, controls].spacing(1).width(Fill))
        .padding([3, 6])
        .width(Fill)
        .style(move |_| container::Style {
            text_color: Some(Color::WHITE),
            background: Some(Color::from_rgba(0.02, 0.02, 0.02, 0.62).into()),
            border: Border {
                radius: iced::border::Radius::default().bottom(10.),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn voice_view<'a>(
    state: &'a State,
    message: &Message,
    layout: media_layout::BoxLayout,
    p: Palette,
) -> View<'a> {
    let id = message.id;
    let fallback_duration = media_layout::source(message).map_or(0.1, |source| source.duration);
    let voice = state
        .media_assets
        .get(&(id, MediaRole::Voice))
        .and_then(|asset| match &asset.data {
            MediaData::Voice(voice) => Some(voice.clone()),
            _ => None,
        });
    let duration = voice
        .as_ref()
        .map_or(fallback_duration, |voice| voice.duration())
        .max(0.1);
    let audio = state.audio.as_ref().filter(|audio| audio.message_id == id);
    let playing = audio.is_some_and(|audio| audio.playing);
    let rate = audio.map_or(1., |audio| audio.rate);
    let position = audio.map_or(0., |audio| audio.position);
    let progress = (position / duration).clamp(0., 1.);
    let waveform: Vec<u8> = voice
        .as_ref()
        .map_or_else(placeholder_waveform, |voice| voice.waveform().to_vec());
    let mut bars: Row<'a, Msg, iced::Theme, crate::gpu::Renderer> =
        Row::new().height(26.).align_y(Alignment::End).spacing(1.);
    let bars_count = waveform.len().max(1);
    for (index, bar) in waveform.iter().enumerate() {
        let height = 4. + f32::from(*bar) / 255. * 22.;
        let played = (index as f64 + 0.5) / bars_count as f64 <= progress;
        let color = if played {
            p.accent
        } else {
            p.muted.scale_alpha(0.52)
        };
        let fraction = (index as f64 + 0.5) / bars_count as f64;
        let bar: View<'a> = container(Space::new())
            .width(2.5)
            .height(height)
            .style(move |_: &iced::Theme| p.solid(color, 1.))
            .into();
        let interaction: View<'a> = mouse_area(bar)
            .on_press(Msg::AudioSeek(id, fraction * duration))
            .into();
        bars = bars.push(interaction);
    }
    let play_icon = if playing { &icons::PAUSE } else { &icons::PLAY };
    let time = if voice.is_some() {
        format!("{} / {}", fmt_time(position), fmt_time(duration))
    } else if state.media_errors.contains_key(&(id, MediaRole::Voice)) {
        "语音解码失败".into()
    } else {
        "正在解码语音".into()
    };
    let row = row![
        round_icon_button(play_icon, 15., 32., Msg::ToggleVoice(id), p, true,),
        column![
            container(bars).width(Fill).height(26.),
            row![
                text(time).size(10).color(p.muted),
                space::horizontal(),
                button(
                    text(format!("{}×", rate_label(rate)))
                        .size(10)
                        .color(p.muted)
                )
                .padding([1, 4])
                .on_press(Msg::AudioRate(id))
                .style(move |_, status| p.button(Emphasis::Quiet, status)),
            ]
            .align_y(Alignment::Center)
            .spacing(4),
        ]
        .spacing(2)
        .width(Fill),
    ]
    .align_y(Alignment::Center)
    .spacing(8)
    .width(Fill);
    container(row)
        .width(layout.width)
        .height(layout.height)
        .into()
}

fn placeholder_waveform() -> Vec<u8> {
    (0..50)
        .map(|index| {
            let wave = (index as f32 * 0.55).sin().abs() * 0.55
                + (index as f32 * 0.23 + 1.2).cos().abs() * 0.35;
            (wave.clamp(0., 1.) * 180. + 20.) as u8
        })
        .collect()
}

/// Compact transport strip shown below the chat header when the playing voice scrolls away.
pub(super) fn mini_player<'a>(state: &'a State, p: Palette) -> Option<View<'a>> {
    let audio = state.audio.as_ref()?;
    if state.on_screen_ids().contains(&audio.message_id) {
        return None;
    }
    let id = audio.message_id;
    let play_icon = if audio.playing {
        &icons::PAUSE
    } else {
        &icons::PLAY
    };
    let row = row![
        flat_icon_button(play_icon, Msg::ToggleVoice(id), p.ink, 26.),
        column![
            text(if audio.playing {
                "语音播放中"
            } else {
                "语音已暂停"
            })
            .size(11)
            .color(p.ink),
            progress_slider(p, audio.duration, audio.position, 190., move |value| {
                Msg::AudioSeek(id, value)
            }),
        ]
        .spacing(1)
        .width(Shrink),
        text(format!(
            "{} / {}",
            fmt_time(audio.position),
            fmt_time(audio.duration)
        ))
        .size(11)
        .color(p.muted),
        space::horizontal(),
        flat_icon_button(&icons::CLOSE, Msg::AudioStop, p.muted, 26.),
    ]
    .align_y(Alignment::Center)
    .spacing(8)
    .width(Fill);
    Some(
        container(row)
            .padding([4, 8])
            .width(Fill)
            .style(move |_| p.surface(p.card, 12.))
            .into(),
    )
}

/// Centered high-resolution image or video lightbox.
pub(super) fn lightbox<'a>(state: &'a State, _p: Palette) -> Option<View<'a>> {
    let lightbox: &Lightbox = state.lightbox.as_ref()?;
    if state.streamer().active {
        return None;
    }
    let message = state.message(lightbox.message_id)?;
    let source = media_layout::source(message)?;
    let mut appearance: Appearance = state.cfg.settings.appearance.clone();
    appearance.dark = true;
    let dark = Palette::new(&appearance);
    let title = source.file_name.clone();
    let header = row![
        label(title, 14).color(dark.ink).width(Fill),
        lightbox_button(
            if lightbox.zoomed {
                &icons::FIT
            } else {
                &icons::EXPAND
            },
            if lightbox.zoomed {
                "适应窗口"
            } else {
                "放大"
            },
            Msg::ToggleLightboxZoom,
            dark,
        ),
        lightbox_button(&icons::SAVE, "保存到本地", Msg::SaveMedia(message.id), dark),
        lightbox_button(&icons::CLOSE, "关闭", Msg::CloseLightbox, dark),
    ]
    .align_y(Alignment::Center)
    .spacing(8)
    .width(Fill);
    let mut top: Vec<View<'a>> = vec![
        container(header)
            .padding([8, 12])
            .width(Fill)
            .max_width(1120.)
            .style(move |_| dark.surface(dark.rail, 12.))
            .into(),
    ];
    if (state.status.starts_with("已保存媒体") || state.status.contains("保存"))
        && !state.status.is_empty()
    {
        top.push(
            container(text(&state.status).size(11).color(dark.muted))
                .padding([3, 4])
                .into(),
        );
    }
    let ratio = f64::from(source.width) / f64::from(source.height.max(1));
    let base = if lightbox.zoomed {
        (
            (state.size.width - 48.).max(320.),
            (state.size.height - 150.).max(260.),
        )
    } else {
        (
            (state.size.width - 220.).max(320.),
            (state.size.height - 220.).max(260.),
        )
    };
    let (max_w, max_h) = if source.kind == MediaKind::Voice {
        (min_f32(430., state.size.width - 120.), 120.)
    } else {
        base
    };
    let (display_w, display_h) = fit_dims(ratio.clamp(0.25, 4.) as f32, max_w, max_h);
    let body: View<'a> = match source.kind {
        MediaKind::Photo | MediaKind::Sticker(_) | MediaKind::Animation => {
            let asset = state
                .media_assets
                .get(&(message.id, MediaRole::Original))
                .or_else(|| state.media_assets.get(&(message.id, MediaRole::Full)))
                .or_else(|| state.media_assets.get(&(message.id, MediaRole::Thumb)))
                .or_else(|| state.media_assets.get(&(message.id, MediaRole::Sticker)));
            if let Some(asset) = asset
                && let Some(shader_source) = source_from_asset(asset, 0, false)
            {
                stack([
                    picture(shader_source, display_w, display_h, 12., None),
                    container(
                        text(format!("{}×{}", asset.width, asset.height))
                            .size(11)
                            .color(dark.muted),
                    )
                    .align_x(Alignment::Start)
                    .align_y(Alignment::End)
                    .padding(10.)
                    .into(),
                ])
                .width(display_w)
                .height(display_h)
                .into()
            } else {
                placeholder("正在加载高清图片".into(), display_w, display_h, dark, 12.)
            }
        }
        MediaKind::Video | MediaKind::RoundVideo => video_view(
            state,
            message,
            media_layout::BoxLayout {
                width: display_w,
                height: display_h,
            },
            dark,
            source.kind == MediaKind::RoundVideo,
            true,
        ),
        MediaKind::Voice => {
            let body_w = min_f32(430., state.size.width - 120.).max(220.);
            voice_view(
                state,
                message,
                media_layout::BoxLayout {
                    width: body_w,
                    height: 60.,
                },
                dark,
            )
        }
    };
    let content = column![
        container(column(top).spacing(4).align_x(Alignment::Center))
            .padding(Padding {
                top: 18.,
                bottom: 10.,
                left: 16.,
                right: 16.,
            })
            .width(Fill),
        container(body)
            .center_x(Fill)
            .center_y(Fill)
            .width(Fill)
            .height(Fill)
            .padding(10.),
    ]
    .align_x(Alignment::Center)
    .width(Fill)
    .height(Fill);
    let card: View<'a> = opaque(content);
    let scrim = button(Space::new())
        .width(Fill)
        .height(Fill)
        .padding(0)
        .on_press(Msg::CloseLightbox)
        .style(move |_, _| button::Style {
            background: Some(Color::from_rgba(0.025, 0.025, 0.028, 0.86).into()),
            ..Default::default()
        });
    Some(stack([scrim.into(), card]).width(Fill).height(Fill).into())
}

fn lightbox_button<'a>(
    icon: &iced::widget::svg::Handle,
    title: &'a str,
    msg: Msg,
    p: Palette,
) -> View<'a> {
    button(
        row![
            icons::glyph(icon, 15., p.ink),
            text(title).size(12).color(p.ink)
        ]
        .align_y(Alignment::Center)
        .spacing(5),
    )
    .padding([7, 10])
    .on_press(msg)
    .style(move |_, status| p.button(Emphasis::Quiet, status))
    .into()
}

fn fit_dims(ratio: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let mut width = max_w.max(32.);
    let mut height = width / ratio.max(0.1);
    if height > max_h {
        height = max_h.max(32.);
        width = height * ratio.max(0.1);
    }
    (width, height)
}

fn min_f32(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}
