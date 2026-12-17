//! Dashboard dimensions follow exdHome* in the upstream settings style.
use iced::{
    Alignment, Border,
    Length::Fill,
    Padding,
    widget::{button, column, container, row, scrollable, space, svg, text},
};

use super::{icons, label};
use crate::{
    Msg, View,
    state::{DialogFilter, SettingsPage, State},
    theme::Palette,
};

const VERSION: &str = concat!("exDesktop-rs ", env!("CARGO_PKG_VERSION"));

pub(super) fn view(s: &State, p: Palette) -> View<'_> {
    let appearance = &s.cfg.settings.appearance;
    if !appearance.md3 || !appearance.home_screen {
        return container(
            container(text("选择会话开始聊天").size(13).color(p.muted))
                .padding([6, 14])
                .style(move |_| p.solid(p.card, 14.)),
        )
        .center(Fill)
        .into();
    }
    let (unread, mentions) = s.unread;
    let masked = s.streamer().active;
    let icon_size = 36.;
    let stats = row![
        card(
            p,
            column![
                icons::tonal(&icons::CHAT, p, icon_size),
                space::vertical().height(6),
                label(
                    if masked {
                        "•••".to_owned()
                    } else {
                        unread.to_string()
                    },
                    24
                ),
                label("未读会话", 13).color(p.muted),
            ]
            .spacing(3)
            .into(),
            132.,
            Msg::Filter(DialogFilter::Unread)
        ),
        card(
            p,
            column![
                icons::tonal(&icons::MENTION, p, icon_size),
                space::vertical().height(6),
                label(
                    if masked {
                        "•••".to_owned()
                    } else {
                        mentions.to_string()
                    },
                    24
                ),
                label("提及", 13).color(p.muted),
            ]
            .spacing(3)
            .into(),
            132.,
            Msg::Filter(DialogFilter::Mentions)
        ),
    ]
    .spacing(8);
    let recommendations = row![
        recommendation(
            p,
            &icons::CHANNEL,
            "资讯",
            "在一处查看频道发布的内容。",
            Msg::Filter(DialogFilter::Channels)
        ),
        recommendation(
            p,
            &icons::DOWNLOAD,
            "exDesktop 目录",
            "为 exDesktop 优化的插件。",
            Msg::ShowSettings(SettingsPage::Plugins)
        ),
        recommendation(
            p,
            &icons::AI,
            "AI 聊天",
            "提问或起草文本。",
            Msg::ShowSettings(SettingsPage::Ai)
        ),
    ]
    .spacing(8);
    let cards = column![
        text(&s.home_clock.0)
            .size(64)
            .line_height(1.03)
            .font(iced::Font {
                weight: iced::font::Weight::Bold,
                ..s.faces.sans
            }),
        label(&s.home_clock.1, 17).color(p.muted),
        space::vertical().height(24),
        stats,
        space::vertical().height(24),
        label("推荐", 13),
        space::vertical().height(10),
        recommendations,
    ]
    .width(Fill);
    let content = column![
        scrollable(cards).width(Fill).height(Fill),
        label(VERSION, 13).color(p.muted),
    ]
    .width(Fill)
    .height(Fill);
    let pad = if s.size.width < 1030. { 24. } else { 48. };
    container(container(content).width(Fill).height(Fill).max_width(760.))
        .width(Fill)
        .height(Fill)
        .align_x(Alignment::Center)
        .padding(pad)
        .style(move |_| p.solid(p.canvas, 0.))
        .into()
}

fn recommendation<'a>(
    p: Palette,
    icon: &svg::Handle,
    title: &'static str,
    subtitle: &'static str,
    msg: Msg,
) -> View<'a> {
    card(
        p,
        column![
            icons::tonal(icon, p, 36.),
            space::vertical().height(7),
            label(title, 13),
            label(subtitle, 12).color(p.muted).line_height(1.26),
        ]
        .spacing(3)
        .into(),
        128.,
        msg,
    )
}

fn card<'a>(p: Palette, contents: View<'a>, height: f32, msg: Msg) -> View<'a> {
    button(contents)
        .padding(Padding {
            top: 16.,
            right: 16.,
            bottom: 14.,
            left: 16.,
        })
        .width(Fill)
        .height(height)
        .on_press(msg)
        .style(move |_, status| button::Style {
            background: Some(
                p.card_bg(matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                ))
                .into(),
            ),
            text_color: p.ink,
            border: Border::default().rounded(24.),
            ..Default::default()
        })
        .clip(true)
        .into()
}
