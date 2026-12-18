//! Reuse exDesktop's folder and symbolic icons in the native renderer.
use std::sync::LazyLock;

use iced::{
    Color,
    Length::Fill,
    widget::{button, container, svg, tooltip},
};

use crate::{
    Msg, View,
    theme::{Emphasis, Palette},
};

macro_rules! icon {
    ($name:ident, file $file:literal) => {
        pub(super) static $name: LazyLock<svg::Handle> = LazyLock::new(|| {
            svg::Handle::from_memory(include_bytes!(concat!(
                "../../../../../Telegram/Resources/icons/", $file
            )).as_slice())
        });
    };
    ($name:ident, $path:literal) => {
        pub(super) static $name: LazyLock<svg::Handle> = LazyLock::new(|| {
            svg::Handle::from_memory(concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="none" stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path, r#""/></svg>"#
            ).as_bytes())
        });
    };
}

icon!(ALL, file "mg/folders/folders_all.svg");
icon!(PERSON, file "mg/folders/folders_private.svg");
icon!(GROUPS, file "mg/folders/folders_airplane.svg");
icon!(CHANNELS, file "mg/folders/folders_channels.svg");
icon!(EDIT, file "mg/folders/folders_edit.svg");
icon!(FOLDER, file "mg/folders/folders_custom.svg");
icon!(DELETE, file "exd/msg_deleted.svg");
icon!(AI, file "menu/exd_ai.svg");
icon!(PLUGINS, file "menu/exd_puzzle.svg");
icon!(CHAT, file "menu/exd_chat.svg");
icon!(FEED, file "menu/exd_feed.svg");
icon!(CHANNEL, file "mg/menu/channel.svg");
icon!(SETTINGS, file "folders/svg/section_settings.svg");
icon!(PRIVACY, file "folders/svg/section_privacy.svg");
icon!(LANGUAGE, file "folders/svg/section_language.svg");
icon!(MENU, "M4 6h16 M4 12h16 M4 18h16");
icon!(
    SEARCH,
    "M20.5 20.5l-5-5 M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 1 1 13 0"
);
icon!(BACK, "M20 12H4 M11 5l-7 7 7 7");
icon!(CLOSE, "M6 6l12 12 M18 6L6 18");
icon!(DOWN, "M12 4v16 M5 13l7 7 7-7");
icon!(NEXT, "M9 6l6 6-6 6");
icon!(PIN, "M12 16v6 M7 3h10 M9 3v6l-3 4v2h12v-2l-3-4V3");
icon!(BOOKMARK, "M6 3h12v18l-6-4-6 4z");
icon!(ARCHIVE, "M4 8v12h16V8 M3 4h18v4H3z M9 12h6");
icon!(INFO, "M3 5h18v14H3z M15 5v14 M18 9h1 M18 13h1");
icon!(
    GRID,
    "M4 4h6v6H4z M14 4h6v6h-6z M4 14h6v6H4z M14 14h6v6h-6z"
);
icon!(LIST, "M4 6h16 M4 12h16 M4 18h16");
icon!(CHECK, "M21 12a9 9 0 1 1-3-6.7 M8 12l3 3 6-7");
icon!(DISABLED, "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z M6 18 18 6");
icon!(FLAG, "M5 21V4h10l1 3h4v8h-9l-1-3H5");
icon!(
    SHIELD,
    "M12 3 4 6v7c0 4 4 7 8 9 4-2 8-5 8-9V6z M8 12l3 3 5-6"
);
icon!(CODE, "M8 6 3 12l5 6 M16 6l5 6-5 6 M14 4l-4 16");
icon!(DOWNLOAD, "M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4");
icon!(SAVE, "M5 3h11l3 3v15H5z M8 3v6h8V3 M8 21v-7h8v7");
icon!(PLAY, "M8 5l11 7-11 7z");
icon!(PAUSE, "M8 5v14 M16 5v14");
icon!(
    VOLUME,
    "M4 9h4l5-4v14l-5-4H4z M16 8a5 5 0 0 1 0 8 M19 5a9 9 0 0 1 0 14"
);
icon!(MUTE, "M4 9h4l5-4v14l-5-4H4z M17 9l4 6 M21 9l-4 6");
icon!(EXPAND, "M4 9V4h5 M20 9V4h-5 M4 15v5h5 M20 15v5h-5");
icon!(FIT, "M9 4H4v5 M15 4h5v5 M9 20H4v-5 M15 20h5v-5");
icon!(SEND, "M3 11 21 4l-5 17-4-7-9-3z M12 14l9-10");
icon!(
    GHOST,
    "M3 12s4-7 9-7 9 7 9 7-4 7-9 7-9-7-9-7z M10 10a3 3 0 0 0 4 4 M3 3l18 18"
);
icon!(NIGHT, "M20 15A8.5 8.5 0 0 1 9 4a8.5 8.5 0 1 0 11 11z");
icon!(
    WIFI,
    "M3 8a14 14 0 0 1 18 0 M6 12a9 9 0 0 1 12 0 M9 16a4 4 0 0 1 6 0 M12 20h.01"
);
icon!(
    UPDATE,
    "M20 7v5h-5 M20 12a8 8 0 1 1-2.4-5.7L20 9 M12 8v4l3 2"
);
icon!(
    HEART,
    "M12 20 4.8 13a4.5 4.5 0 0 1 6.4-6.4l.8.8.8-.8a4.5 4.5 0 0 1 6.4 6.4z"
);
icon!(
    STAR,
    "M12 3l3 6 6.5 1-4.7 4.6 1.1 6.5-5.9-3.1-5.9 3.1 1.1-6.5L2.5 10 9 9z"
);
icon!(
    PALETTE,
    "M12 3a9 9 0 1 0 0 18h1a2 2 0 0 0 1-3.7 1.2 1.2 0 0 1 .7-2.2H17a4 4 0 0 0 4-4c0-4.5-4-8.1-9-8.1z M7 10h.01 M10 7h.01 M15 7h.01 M18 11h.01"
);
icon!(MENTION, "M19 8V5H4v15l4-4h11v-4 M19 2v4 M17 4h4");

pub(super) static MARK: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="white" d="M6 5h3v6H3V8a3 3 0 0 1 3-3zm4 0h8a3 3 0 0 1 3 3v3H10zm-7 7h18v4a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3z"/></svg>"#.as_slice(),
    )
});

static BRAND: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="72" height="72" viewBox="0 0 72 72">
    <defs><linearGradient id="blue" x2="1" y2="0.2"><stop stop-color="#1551dc"/><stop offset="1" stop-color="#8f92fa"/></linearGradient></defs>
    <circle cx="36" cy="36" r="36" fill="#fff"/>
    <path d="M23 22h6v12H18v-7a5 5 0 0 1 5-5zm8 0h17a6 6 0 0 1 6 6v6H31zm-13 14h36v9a5 5 0 0 1-5 5H23a5 5 0 0 1-5-5z" fill="url(#blue)"/>
    </svg>"##.as_slice(),
)
});

pub(super) fn glyph<'a>(icon: &svg::Handle, size: f32, color: Color) -> View<'a> {
    svg(icon.clone())
        .width(size)
        .height(size)
        .style(move |_, _| svg::Style { color: Some(color) })
        .into()
}

pub(super) fn brand<'a>() -> View<'a> {
    svg(BRAND.clone()).width(72).height(72).into()
}

pub(super) fn button_icon<'a>(
    icon: &svg::Handle,
    title: &'a str,
    msg: Msg,
    p: Palette,
    selected: bool,
) -> View<'a> {
    let control = button(
        container(glyph(icon, 20., if selected { p.ink } else { p.muted }))
            .center_x(34)
            .center_y(34),
    )
    .padding(0)
    .on_press(msg)
    .style(move |_, status| {
        p.button(
            if selected {
                Emphasis::Selected
            } else {
                Emphasis::Quiet
            },
            status,
        )
    });
    tooltip(
        control,
        container(iced::widget::text(title).size(12))
            .padding([4, 8])
            .style(move |_| p.solid(p.field, 6.)),
        tooltip::Position::FollowCursor,
    )
    .into()
}

pub(super) fn tonal<'a>(icon: &svg::Handle, p: Palette, size: f32) -> View<'a> {
    container(glyph(icon, 20., p.accent))
        .center_x(size)
        .center_y(size)
        .style(move |_| p.solid(p.elevated, size / 3.))
        .into()
}

pub(super) fn divider<'a>(p: Palette) -> View<'a> {
    container(iced::widget::space::horizontal())
        .width(1)
        .height(Fill)
        .style(move |_| p.solid(p.border, 0.))
        .into()
}
