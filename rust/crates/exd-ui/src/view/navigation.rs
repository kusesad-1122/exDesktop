//! Left navigation rail, native folders and the virtualized dialog column.
use exd_proto::{AuthState, Chat, ChatList};
use iced::{
    Alignment, Border, Color,
    Length::{Fill, Shrink},
    widget::{
        Column, Space, button, column, container, opaque, row, scrollable, space, stack, svg, text,
        text_input, tooltip,
    },
};

use super::{chat_preview, chat_title, excerpt, icons, label, scrim, thin_scrollbar};
use crate::{
    Mode, Msg, View,
    state::{DIALOG_WIDTH, DialogFilter, NAV_WIDTH, SettingsPage, State},
    theme::Palette,
    virtual_list::fixed_window,
};

const CELL: f32 = 62.;

pub(super) fn rail(s: &State, p: Palette) -> View<'_> {
    let (unread, _) = s.unread;
    let selected = |filter| s.folder == ChatList::Main && s.filter == filter;
    let mut folders = column![
        rail_item(
            p,
            &icons::ALL,
            "全部会话",
            Msg::Folder(ChatList::Main),
            selected(DialogFilter::All),
            unread
        ),
        rail_item(
            p,
            &icons::PERSON,
            "个人",
            Msg::Filter(DialogFilter::People),
            selected(DialogFilter::People),
            if selected(DialogFilter::People) {
                s.dialog_unread
            } else {
                0
            }
        ),
        rail_item(
            p,
            &icons::GROUPS,
            "群组",
            Msg::Filter(DialogFilter::Groups),
            selected(DialogFilter::Groups),
            if selected(DialogFilter::Groups) {
                s.dialog_unread
            } else {
                0
            }
        ),
        rail_item(
            p,
            &icons::CHANNELS,
            "频道",
            Msg::Filter(DialogFilter::Channels),
            selected(DialogFilter::Channels),
            if selected(DialogFilter::Channels) {
                s.dialog_unread
            } else {
                0
            }
        ),
    ];
    for folder in s.index.folders().0 {
        let list = ChatList::Folder {
            chat_folder_id: folder.id,
        };
        folders = folders.push(rail_item(
            p,
            &icons::FOLDER,
            if s.streamer().active {
                "已遮罩的文件夹"
            } else {
                &folder.name.text.text
            },
            Msg::Folder(list),
            s.folder == list,
            0,
        ));
    }
    if s.folder == ChatList::Archive {
        folders = folders.push(rail_item(
            p,
            &icons::ARCHIVE,
            "归档",
            Msg::Folder(ChatList::Archive),
            s.folder == ChatList::Archive,
            0,
        ));
    }
    container(
        column![
            rail_item(p, &icons::MENU, "主菜单", Msg::Menu(true), s.menu, 0),
            scrollable(folders.height(Shrink))
                .direction(thin_scrollbar())
                .height(Shrink),
            rail_item(
                p,
                &icons::EDIT,
                "新建消息",
                if s.auth == AuthState::Ready && s.mode == Mode::Live {
                    Msg::ContactPicker
                } else {
                    Msg::FocusDialogs
                },
                false,
                0
            ),
        ]
        .width(Fill)
        .align_x(Alignment::Center),
    )
    .width(NAV_WIDTH)
    .height(Fill)
    .style(move |_| p.solid(p.canvas, 0.))
    .into()
}

fn rail_item<'a>(
    p: Palette,
    icon: &svg::Handle,
    title: &'a str,
    msg: Msg,
    selected: bool,
    count: usize,
) -> View<'a> {
    let glyph = container(icons::glyph(
        icon,
        27.,
        if selected { p.ink } else { p.muted },
    ))
    .center_x(46)
    .center_y(34);
    let control = button(glyph)
        .padding(0)
        .on_press(msg)
        .style(move |_, state| button::Style {
            background: (selected
                || matches!(state, button::Status::Hovered | button::Status::Pressed))
            .then_some(p.selected.into()),
            border: Border::default().rounded(17.),
            ..Default::default()
        });
    let badge = (count != 0).then(|| {
        container(
            container(text(count.min(99).to_string()).size(10).color(p.on_accent))
                .padding([2, 4])
                .style(move |_| p.solid(p.muted, 8.)),
        )
        .align_x(Alignment::End)
        .width(47)
        .padding([0, 0])
    });
    let cell = container(stack![control, badge])
        .center_x(NAV_WIDTH)
        .center_y(53);
    tooltip(
        cell,
        container(text(title).size(12))
            .padding([4, 8])
            .style(move |_| p.solid(p.field, 6.)),
        tooltip::Position::Right,
    )
    .into()
}

pub(super) fn search<'a>(
    value: &str,
    on_input: impl Fn(String) -> Msg + 'a,
    id: &'static str,
    p: Palette,
    masked: bool,
) -> View<'a> {
    container(
        row![
            icons::glyph(&icons::SEARCH, 17., p.muted),
            text_input("搜索", value)
                .id(id)
                .on_input(on_input)
                .secure(masked)
                .padding([8, 0])
                .size(13)
                .style(move |_, _| text_input::Style {
                    background: Color::TRANSPARENT.into(),
                    border: Border::default(),
                    icon: p.muted,
                    placeholder: p.muted,
                    value: p.ink,
                    selection: p.selected,
                }),
        ]
        .align_y(Alignment::Center)
        .spacing(12)
        .padding([0, 12]),
    )
    .width(Fill)
    .height(36)
    .align_y(Alignment::Center)
    .style(move |_| p.solid(p.field, 18.))
    .into()
}

pub(super) fn dialogs(s: &State, p: Palette) -> View<'_> {
    let visible = fixed_window(s.dialog_ids.len(), s.dialog_offset, s.dialog_height, CELL);
    let mut body = Column::new()
        .width(Fill)
        .push(Space::new().height(visible.before));
    for index in visible.indices {
        let id = s.dialog_ids[index];
        if let Some(chat) = s.index.chat(id) {
            body = body.push(dialog(s, chat, p, index, s.dialog_ids.len()));
        }
    }
    body = body.push(Space::new().height(visible.after));
    if s.dialog_ids.is_empty() && s.auth == AuthState::Ready {
        body = body.push(
            container(text("没有会话").color(p.muted).size(13))
                .center_x(Fill)
                .padding(18),
        );
    }
    let list = scrollable(body)
        .id("dialogs")
        .direction(thin_scrollbar())
        .height(Fill)
        .on_scroll(|vp| Msg::DialogScroll(vp.absolute_offset().y, vp.bounds().height));
    let more = (s.mode == Mode::Live
        && s.auth == AuthState::Ready
        && s.search.is_empty()
        && s.dialog_ids.len() >= 50
        && s.dialog_offset + s.dialog_height >= s.dialog_ids.len() as f32 * CELL - 62.)
        .then(|| super::action(p, "加载更多", Msg::MoreChats, crate::theme::Emphasis::Quiet));
    container(
        column![
            container(search(
                &s.search,
                Msg::Search,
                "dialog-search",
                p,
                s.streamer().active
            ))
            .padding([8, 10]),
            list,
            more,
        ]
        .width(Fill),
    )
    .width(DIALOG_WIDTH)
    .height(Fill)
    .style(move |_| p.solid(p.rail, 0.))
    .clip(true)
    .into()
}

pub(super) fn avatar<'a>(s: &State, chat: &Chat, p: Palette, size: f32) -> View<'a> {
    let masked = s.streamer().active;
    let name = chat_title(s, chat, true);
    let initials: String = name
        .chars()
        .take(if name.is_ascii() { 1 } else { 2 })
        .collect();
    let is_fixture = s.mode != Mode::Live && matches!(chat.id, -410 | -411) && !masked;
    let tint = if is_fixture {
        Color::from_rgb8(0xf4, 0x72, 0x62)
    } else {
        p.elevated
    };
    let content = if is_fixture {
        let icon = if chat.id == -410 {
            &*icons::MARK
        } else {
            &*icons::PLUGINS
        };
        icons::glyph(icon, size * 0.70, Color::WHITE)
    } else {
        label(initials, (size * 0.34) as u32).color(p.ink).into()
    };
    let radius = f32::from(s.cfg.settings.appearance.avatar_radius.min(28)) * size / 56.;
    container(content)
        .center_x(size)
        .center_y(size)
        .style(move |_| p.solid(tint, radius))
        .into()
}

fn dialog<'a>(s: &'a State, chat: &'a Chat, p: Palette, index: usize, count: usize) -> View<'a> {
    let selected = s.chat == Some(chat.id);
    let pinned = chat
        .positions
        .iter()
        .any(|pos| pos.list == s.folder && pos.is_pinned);
    let when = chat
        .last_message
        .as_ref()
        .map(|m| super::message_time(m.date))
        .unwrap_or_default();
    let unread = (chat.unread_count > 0).then(|| {
        container(text(chat.unread_count.to_string()).size(10).color(p.ink))
            .padding([2, 5])
            .style(move |_| p.solid(p.elevated, 9.))
    });
    let pin = pinned.then(|| icons::glyph(&icons::PIN, 12., p.muted));
    let body = row![
        avatar(s, chat, p, 46.),
        column![
            row![
                label(excerpt(chat_title(s, chat, true), 15), 13).width(Fill),
                text(when).size(11).color(p.muted),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
            row![
                text(excerpt(chat_preview(s, chat), 28))
                    .width(Fill)
                    .color(p.muted)
                    .size(11)
                    .line_height(1.16),
                pin,
                unread,
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        ]
        .spacing(3)
        .width(Fill),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let first = if index == 0 { 17. } else { 4. };
    let last = if index + 1 == count { 17. } else { 4. };
    container(
        button(body)
            .padding([6, 8])
            .width(Fill)
            .height(CELL - 2.)
            .on_press(Msg::Open(chat.id))
            .clip(true)
            .style(move |_, status| {
                let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(
                        if selected {
                            p.selected
                        } else {
                            p.card_bg(over)
                        }
                        .into(),
                    ),
                    text_color: p.ink,
                    border: Border::default().rounded(iced::border::radius(first).bottom(last)),
                    ..Default::default()
                }
            }),
    )
    .padding([1, 8])
    .width(Fill)
    .height(CELL)
    .into()
}

pub(super) fn menu(s: &State, p: Palette) -> View<'_> {
    let name = s
        .profile
        .as_ref()
        .filter(|_| !s.streamer().active)
        .map_or_else(
            || "我的账号".into(),
            |profile| format!("{} {}", profile.first_name, profile.last_name),
        );
    let mut list = column![
        container(label(name, 16))
            .width(Fill)
            .padding([16, 12])
            .style(move |_| p.solid(p.card, 0.)),
    ]
    .spacing(2)
    .width(Fill);
    for (i, account) in s.accounts.iter().enumerate() {
        let title = if s.streamer().active {
            format!("账号 {}", i + 1)
        } else {
            account.label.clone()
        };
        list = list.push(menu_row(
            p,
            &icons::PERSON,
            title,
            Some(Msg::Select(account.id)),
            account.id == s.active,
        ));
    }
    if s.mode == Mode::Live {
        let next = s
            .accounts
            .iter()
            .map(|a| a.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        list = list.push(menu_row(
            p,
            &icons::PERSON,
            "添加账号",
            Some(Msg::Select(next)),
            false,
        ));
    }
    let ready = s.auth == AuthState::Ready;
    let live = ready && s.mode == Mode::Live;
    let privacy = &s.cfg.settings.privacy;
    list = list
        .push(menu_row(
            p,
            &icons::PERSON,
            "我的资料",
            ready.then_some(Msg::Profile),
            false,
        ))
        .push(menu_row(
            p,
            &icons::GROUPS,
            "新建群组",
            live.then_some(Msg::CreateGroup),
            false,
        ))
        .push(menu_row(
            p,
            &icons::CHANNELS,
            "新建频道",
            live.then_some(Msg::CreateChannel),
            false,
        ))
        .push(menu_row(
            p,
            &icons::PERSON,
            "联系人",
            live.then_some(Msg::ContactPicker),
            false,
        ))
        .push(menu_row(
            p,
            &icons::BOOKMARK,
            "收藏夹",
            ready.then_some(Msg::SavedMessages),
            false,
        ))
        .push(menu_row(
            p,
            &icons::FEED,
            "动态流",
            ready.then_some(Msg::Filter(DialogFilter::Channels)),
            false,
        ))
        .push(menu_row(
            p,
            &icons::PLUGINS,
            "插件",
            Some(Msg::ShowSettings(SettingsPage::Plugins)),
            false,
        ))
        .push(menu_row(
            p,
            &icons::ARCHIVE,
            "归档",
            ready.then_some(Msg::Folder(ChatList::Archive)),
            false,
        ))
        .push(menu_row(
            p,
            &icons::SETTINGS,
            "设置",
            Some(Msg::ShowSettings(SettingsPage::Index)),
            false,
        ))
        .push(menu_row(
            p,
            &icons::GHOST,
            "主播模式",
            Some(Msg::ToggleStreamer),
            privacy.streamer_mode,
        ))
        .push(menu_row(
            p,
            &icons::GHOST,
            "幽灵模式",
            privacy.ayu_features.then_some(Msg::ToggleGhost),
            privacy.ghost_active(),
        ))
        .push(menu_row(
            p,
            &icons::NIGHT,
            "夜间模式",
            Some(Msg::Set(
                crate::state::Setting::Dark,
                !s.cfg.settings.appearance.dark,
            )),
            s.cfg.settings.appearance.dark,
        ))
        .push(menu_row(
            p,
            &icons::ALL,
            "返回主页",
            Some(Msg::Home),
            s.chat.is_none(),
        ));
    let drawer = container(scrollable(list).direction(thin_scrollbar()).height(Fill))
        .width(252)
        .height(Fill)
        .style(move |_| p.solid(p.rail, 0.));
    stack![scrim(Msg::Menu(false)), opaque(drawer)]
        .width(Fill)
        .height(Fill)
        .into()
}

fn menu_row<'a>(
    p: Palette,
    icon: &svg::Handle,
    title: impl text::IntoFragment<'a>,
    msg: Option<Msg>,
    selected: bool,
) -> View<'a> {
    button(
        row![
            icons::glyph(icon, 20., p.muted),
            label(title, 13),
            space::horizontal(),
            selected.then(|| text("✓").size(13).color(p.muted)),
        ]
        .spacing(15)
        .align_y(Alignment::Center),
    )
    .width(Fill)
    .height(36)
    .padding([0, 14])
    .on_press_maybe(msg)
    .style(move |_, status| p.button(crate::theme::Emphasis::Quiet, status))
    .into()
}
