//! Native three-pane layout. The timeline and dialogs construct visible rows only.
mod home;
mod icons;
mod media;
mod navigation;
mod plugins;
mod settings;

use std::borrow::Cow;

use exd_privacy::{HistoryEntry, MatchMode, PeerKind, Scope, SecretKind, inspect_paste};
use exd_proto::{AuthState, Chat, ChatType, MessageOrigin, MessageReplyTo, SendState};
use iced::{
    Alignment, Color,
    Length::{self, Fill},
    Padding,
    widget::{
        Column, Row, Space, button, column, container, mouse_area, opaque, row, scrollable, shader,
        space, stack, text, text_editor, text_input,
    },
};

use crate::{
    Msg, View,
    gpu::Glass,
    media as media_layout, qr, rich,
    state::{DETAILS_WIDTH, HISTORY_TOP, Modal, PluginMsg, State, message_width, row_height},
    theme::{Emphasis, MEDIUM, Palette},
};

const OVERSCAN: f32 = 174.;

pub(crate) fn view(state: &State) -> View<'_> {
    let p = state.palette();
    let center = if state.auth != AuthState::Ready {
        auth(state, p)
    } else if state.chat.is_none() {
        home::view(state, p)
    } else {
        chat(state, p)
    };
    let mut panes = row![navigation::rail(state, p), icons::divider(p)]
        .height(Fill)
        .width(Fill);
    if state.dialogs_visible() {
        panes = panes
            .push(navigation::dialogs(state, p))
            .push(icons::divider(p));
    }
    panes = panes.push(center);
    if state.show_details && state.auth == AuthState::Ready && state.chat.is_some() {
        panes = panes.push(icons::divider(p)).push(details(state, p));
    }
    let mut shell: View<'_> = container(panes)
        .height(Fill)
        .width(Fill)
        .style(move |_| p.solid(p.canvas, 0.))
        .into();
    if state.menu {
        shell = stack![shell, navigation::menu(state, p)].into();
    }
    if let Some(page) = state.settings {
        shell = stack![shell, settings::overlay(state, p, page)].into();
    }
    if state.plugins.open {
        shell = stack![shell, plugins::overlay(state, p)].into();
    }
    if let Some(modal) = &state.modal {
        shell = stack![shell, overlay(state, modal, p)].into();
    }
    if let Some(lightbox) = media::lightbox(state, p) {
        shell = stack![shell, lightbox].into();
    }
    shell
}

fn scrim<'a>(close: Msg) -> View<'a> {
    button(Space::new())
        .width(Fill)
        .height(Fill)
        .padding(0)
        .on_press(close)
        .style(|_, _| button::Style {
            background: Some(Color::BLACK.scale_alpha(0.46).into()),
            ..Default::default()
        })
        .into()
}

fn message_time(date: i64) -> String {
    chrono::DateTime::from_timestamp(date, 0)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(3)
            .scroller_width(3)
            .margin(2),
    )
}

fn label<'a>(
    title: impl iced::widget::text::IntoFragment<'a>,
    size: u32,
) -> iced::widget::Text<'a, iced::Theme, crate::gpu::Renderer> {
    text(title).font(MEDIUM).size(size)
}
fn action<'a>(
    p: Palette,
    title: impl iced::widget::text::IntoFragment<'a>,
    msg: Msg,
    emphasis: Emphasis,
) -> View<'a> {
    button(label(title, 12))
        .padding([8, 12])
        .style(move |_, status| p.button(emphasis, status))
        .on_press(msg)
        .into()
}
fn pill<'a>(p: Palette, title: impl iced::widget::text::IntoFragment<'a>, tint: Color) -> View<'a> {
    container(text(title).size(11).color(tint))
        .padding([3, 7])
        .style(move |_: &iced::Theme| p.surface(p.elevated, 9.))
        .into()
}
fn panel<'a>(p: Palette, content: impl Into<View<'a>>, width: impl Into<Length>) -> View<'a> {
    container(content)
        .width(width)
        .height(Fill)
        .padding(14)
        .style(move |_| p.surface(p.rail, p.radius))
        .clip(true)
        .into()
}
fn section<'a>(p: Palette, title: &'static str, body: impl Into<View<'a>>) -> View<'a> {
    container(column![label(title, 13).color(p.accent), body.into()].spacing(11))
        .width(Fill)
        .padding(12)
        .style(move |_| p.surface(p.card, p.radius * 0.7))
        .into()
}
fn input<'a>(
    placeholder: &str,
    value: &str,
    change: impl Fn(String) -> Msg + 'a,
) -> iced::widget::TextInput<'a, Msg, iced::Theme, crate::gpu::Renderer> {
    text_input(placeholder, value)
        .on_input(change)
        .size(14)
        .padding([9, 11])
}
fn toolbar<'a>(
    _p: Palette,
    title: &'a str,
    buttons: Row<'a, Msg, iced::Theme, crate::gpu::Renderer>,
) -> View<'a> {
    row![label(title, 16), space::horizontal(), buttons]
        .align_y(Alignment::Center)
        .spacing(6)
        .into()
}
fn peer(chat: &Chat) -> PeerKind {
    match chat.kind {
        ChatType::Private | ChatType::Secret => PeerKind::Private,
        ChatType::Supergroup { is_channel: true } => PeerKind::Channel,
        _ => PeerKind::Group,
    }
}
fn chat_title<'a>(state: &State, chat: &'a Chat, list: bool) -> &'a str {
    if state.streamer().chat_mask(chat.id, peer(chat), list).name {
        "•••"
    } else {
        &chat.title
    }
}
fn chat_preview<'a>(state: &State, chat: &'a Chat) -> &'a str {
    if state.streamer().chat_mask(chat.id, peer(chat), true).text {
        "预览已遮罩"
    } else {
        chat.last_message
            .as_ref()
            .and_then(|m| m.content.formatted_text())
            .map_or("暂无消息", |t| {
                t.text.lines().next().unwrap_or_default()
            })
    }
}
fn excerpt(text: &str, len: usize) -> Cow<'_, str> {
    if let Some((end, _)) = text.char_indices().nth(len) {
        Cow::Owned(format!("{}…", &text[..end]))
    } else {
        Cow::Borrowed(text)
    }
}

fn auth(state: &State, p: Palette) -> View<'_> {
    let masked = state.streamer().active;
    let mut form = column![
        pill(p, "TELEGRAM", p.accent),
        label("连接你的账号", 29),
        text("登录后在这台设备上打开会话、历史与本地隐私设置。")
            .size(14)
            .color(p.muted),
    ]
    .spacing(15);
    if state.keys_needed {
        form = form
            .push(input("Telegram 应用 ID", &state.api_id, Msg::ApiId).secure(masked))
            .push(
                input("应用 API Hash", &state.api_hash, Msg::ApiHash)
                    .secure(true)
                    .on_submit(Msg::SubmitKeys),
            )
            .push(
                text("验证通过后将保存在本机隔离配置中（不随预设导出），之后启动免重填；也可通过环境变量或编译期注入提供。")
                    .size(12)
                    .color(p.muted),
            )
            .push(action(
                p,
                "保存并继续",
                Msg::SubmitKeys,
                Emphasis::Primary,
            ));
    } else if let AuthState::WaitOtherDeviceConfirmation { link } = &state.auth {
        form = form.push(if masked {
            text("主播模式下二维码已隐藏。").size(13).into()
        } else {
            qr::view(link)
        });
        form = form
            .push(
                text("在手机 Telegram「设置 → 设备 → 关联桌面设备」扫描二维码（过期会自动刷新）。")
                    .size(13)
                    .color(p.muted),
            )
            .push(action(
                p,
                "改用手机号登录",
                Msg::UsePhoneLogin,
                Emphasis::Quiet,
            ));
    } else {
        let field = match &state.auth {
            AuthState::WaitPhoneNumber => Some(("手机号码（含国际区号）", "发送验证码", false)),
            AuthState::WaitCode => Some(("Telegram 验证码", "确认验证码", true)),
            AuthState::WaitEmailAddress => Some(("验证邮箱地址", "发送验证邮件", false)),
            AuthState::WaitEmailCode => Some(("邮件验证码", "确认邮箱", true)),
            AuthState::WaitPassword { .. } => Some(("两步验证密码", "解锁账号", true)),
            _ => None,
        };
        if let Some((placeholder, caption, secure)) = field {
            form = form
                .push(
                    input(placeholder, &state.auth_input, Msg::AuthInput)
                        .secure(secure || masked)
                        .on_submit(Msg::SubmitAuth),
                )
                .push(action(p, caption, Msg::SubmitAuth, Emphasis::Primary));
            if state.auth == AuthState::WaitPhoneNumber {
                form = form.push(action(p, "使用二维码登录", Msg::Qr, Emphasis::Quiet));
            }
        } else {
            form = form.push(
                text(match state.auth {
                    AuthState::WaitTdlibParameters => "正在打开隔离的 TDLib 会话",
                    AuthState::WaitRegistration => "请先在 Telegram 完成账号注册",
                    AuthState::Closed => "会话已关闭",
                    _ => "正在等待 Telegram 返回授权状态",
                })
                .size(13)
                .color(p.muted),
            );
        }
    }
    if state.auth == AuthState::Closed {
        form = form.push(action(
            p,
            "重新连接",
            Msg::Select(state.active),
            Emphasis::Primary,
        ));
    }
    if state.status.starts_with("Telegram 请求未完成")
        || state.status.starts_with("请输入")
        || state.status.starts_with("无法")
    {
        form = form.push(text(&state.status).color(p.warning).size(12));
    }
    let card = container(form)
        .width(Fill)
        .max_width(446)
        .padding(26)
        .style(move |_| p.surface(p.card, p.radius));
    container(
        scrollable(container(card).center_x(Fill).padding([26, 16]))
            .width(Fill)
            .height(Fill),
    )
    .width(Fill)
    .height(Fill)
    .style(move |_| p.surface(p.canvas, p.radius))
    .into()
}

struct Blur(Glass);
impl shader::Program<Msg> for Blur {
    type State = ();
    type Primitive = Glass;
    fn draw(&self, _: &(), _: iced::mouse::Cursor, _: iced::Rectangle) -> Glass {
        self.0
    }
}
fn float<'a>(contents: View<'a>, p: Palette, blur: bool, index: usize, height: f32) -> View<'a> {
    let card = container(contents)
        .width(Fill)
        .height(Fill)
        .padding([9, 14])
        .style(move |_| p.floating(!blur));
    if blur {
        stack![
            shader(Blur(Glass::new(index, p.card, p.radius)))
                .width(Fill)
                .height(height),
            card
        ]
        .width(Fill)
        .height(height)
        .into()
    } else {
        card.height(height).into()
    }
}

fn chat(state: &State, p: Palette) -> View<'_> {
    let selected = state.chat.and_then(|id| state.index.chat(id));
    let ghost = &state.cfg.settings.privacy;
    let ghost_on = ghost.ghost_active();
    let masked = state.streamer().active;
    let subtitle = if masked {
        "主播模式".into()
    } else if let Some(online) = state.online_members {
        format!("{online} 位成员在线")
    } else {
        match selected.map(peer) {
            Some(PeerKind::Group) => "群组".into(),
            Some(PeerKind::Channel) => "频道".into(),
            _ => "会话".into(),
        }
    };
    let mut heading = row![
        (!state.dialogs_visible()).then(|| icons::button_icon(
            &icons::BACK,
            "返回会话列表",
            Msg::ToggleDetails,
            p,
            false
        )),
        selected.map(|chat| navigation::avatar(state, chat, p, 36.)),
        column![
            label(
                selected.map_or("会话", |chat| chat_title(state, chat, false)),
                15
            ),
            text(subtitle).size(12).color(p.muted),
        ]
        .spacing(2)
        .width(Fill),
        ghost_on.then(|| pill(p, "幽灵模式", p.muted)),
    ]
    .spacing(9)
    .align_y(Alignment::Center);
    if !masked {
        if let Some(query) = &state.chat_search {
            heading = heading.push(
                input("搜索已加载的消息", query, Msg::ChatSearch)
                    .id("chat-search")
                    .on_submit(Msg::FindNext)
                    .width(174.),
            );
        }
        heading = heading.push(icons::button_icon(
            &icons::SEARCH,
            "搜索消息",
            Msg::ToggleChatSearch,
            p,
            state.chat_search.is_some(),
        ));
    }
    heading = heading.push(icons::button_icon(
        &icons::INFO,
        "会话资料",
        Msg::ToggleDetails,
        p,
        state.show_details,
    ));
    let appearance = &state.cfg.settings.appearance;
    let blur = appearance.md3 && appearance.gpu_blur;
    let head = float(heading.into(), p, blur, 0, 56.);
    let context = state.reply.map(|id| {
        row![
            text(if masked {
                "引用已遮罩".into()
            } else {
                excerpt(state.message_body(id), 28)
            })
            .color(p.accent)
            .size(12),
            (!masked).then(|| input("可选引用片段", &state.quote, Msg::Quote).width(180)),
            space::horizontal(),
            action(p, "取消回复", Msg::ClearReply, Emphasis::Quiet),
        ]
        .align_y(Alignment::Center)
        .spacing(8)
    });
    let editor = text_editor(&state.editor)
        .placeholder("输入消息")
        .on_action(Msg::Editor)
        .size(14)
        .height(38)
        .style(move |theme, status| {
            let mut style = text_editor::default(theme, status);
            style.border = iced::Border::default().rounded(18.);
            style.background = p.field.into();
            style
        });
    let counter = state
        .cfg
        .settings
        .messages
        .character_counter
        .then(|| state.editor.text().trim_end().chars().count())
        .filter(|&count| count != 0)
        .map(|count| text(count.to_string()).size(11).color(p.muted));
    let compose = column![
        context,
        row![
            editor,
            counter,
            state
                .plugins
                .sending()
                .then(|| text("插件检查中").size(11).color(p.muted)),
            icons::button_icon(&icons::SEND, "发送 · ⌘↵", Msg::Send, p, false),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    ]
    .spacing(6)
    .width(Fill);
    let tail = float(compose.into(), p, blur, 1, state.composer_height());
    let bottom = (state.offset + state.viewport + 160. < state.heights.total()).then(|| {
        row![
            space::horizontal(),
            icons::button_icon(&icons::DOWN, "跳到未读", Msg::Unread, p, false),
            action(p, "到底部", Msg::Bottom, Emphasis::Selected),
        ]
        .spacing(4)
    });
    let mut stacked = column![head];
    if let Some(mini) = media::mini_player(state, p) {
        stacked = stacked.push(container(mini).padding([4, 0]));
    }
    stacked = stacked.push(space::vertical());
    if let Some(bottom) = bottom {
        stacked = stacked.push(bottom);
    }
    stacked = stacked.push(tail);
    let padded = container(stacked)
        .padding(Padding {
            top: 0.,
            bottom: 8.,
            left: 10.,
            right: 10.,
        })
        .height(Fill)
        .width(Fill);
    let top_mask = container(Space::new())
        .height(7.)
        .width(Fill)
        .style(move |_| p.solid(p.canvas, 0.));
    let overlays = column![top_mask, padded].height(Fill).width(Fill);
    let timeline = timeline(state, p);
    stack![timeline, overlays].height(Fill).width(Fill).into()
}

fn timeline(state: &State, p: Palette) -> View<'_> {
    let virtual_offset = (state.offset - HISTORY_TOP).max(0.);
    let visible = state
        .heights
        .window(virtual_offset, state.viewport, OVERSCAN);
    let mut list = Column::new()
        .width(Fill)
        .push(Space::new().height(HISTORY_TOP + visible.before));
    for row_index in visible.indices {
        let item = &state.history[state.row_indices[row_index]];
        list = list.push(bubble(state, item, p));
    }
    list = list.push(Space::new().height(visible.after + state.history_bottom()));
    let viewport: View<'_> = scrollable(list)
        .id("history")
        .direction(thin_scrollbar())
        .width(Fill)
        .height(Fill)
        .on_scroll(|vp| Msg::Scroll(vp.absolute_offset().y, vp.bounds().height))
        .into();
    crate::wheel::wrap(viewport, state.cfg.settings.appearance.smooth_scroll)
}

fn bubble<'a>(state: &'a State, item: &'a HistoryEntry, p: Palette) -> View<'a> {
    let id = item.message_id();
    let streamer = state.streamer();
    let masked = state
        .index
        .chat(item.chat_id())
        .is_some_and(|chat| streamer.chat_mask(chat.id, peer(chat), false).text);
    let (outgoing, deleted, sender, forward, reply, status) = match item {
        HistoryEntry::Live { message, .. } => {
            let status = match message.sending_state {
                Some(SendState::Pending | SendState::Other) => "…",
                Some(SendState::Failed) => "发送失败",
                None if message.is_outgoing => "✓",
                None => "",
            };
            let forward = message.forward_info.as_ref().map(|f| match &f.origin {
                MessageOrigin::Hidden { sender_name } => sender_name.clone(),
                MessageOrigin::User { sender_user_id } => {
                    format!("用户 {}", streamer.mask_id(&sender_user_id.to_string()))
                }
                MessageOrigin::Chat { sender_chat_id } => {
                    format!("会话 {}", streamer.mask_id(&sender_chat_id.to_string()))
                }
                MessageOrigin::Channel { chat_id, .. } => {
                    format!("频道 {}", streamer.mask_id(&chat_id.to_string()))
                }
                _ => "原始消息".into(),
            });
            let reply = match message.reply_to {
                Some(MessageReplyTo::Message {
                    chat_id,
                    message_id,
                }) if chat_id == message.chat_id => Some(message_id),
                _ => None,
            };
            (
                message.is_outgoing,
                false,
                message.sender_id.and_then(|s| s.id()),
                forward,
                reply,
                status,
            )
        }
        HistoryEntry::Deleted(m) => (false, true, m.metadata.sender_id, None, None, ""),
    };
    let media_source = match item {
        HistoryEntry::Live { message, .. } => media_layout::source(message),
        HistoryEntry::Deleted(_) => None,
    };
    let width = message_width(
        item,
        state.bubble_width(),
        state.cfg.settings.appearance.sticker_size,
    );
    let height = row_height(item, width, state.cfg.settings.appearance.sticker_size);
    let author = if masked {
        "•••".into()
    } else if state.cfg.settings.privacy.show_ids {
        sender.map_or("成员".into(), |n| format!("成员 {n}"))
    } else {
        "成员".into()
    };
    let mut content = Column::new().spacing(3);
    if !outgoing && !deleted {
        content = content.push(label(author, 12).color(p.accent));
    }
    if let Some(forward) = forward {
        content = content.push(
            text(if masked {
                "转发 · 来源已遮罩".into()
            } else {
                format!("转发自 {forward}")
            })
            .size(11)
            .color(p.muted),
        );
    }
    if let Some(reply) = reply {
        let summary = state.message_body(reply);
        content = content.push(
            text(if masked {
                "↳ 引用已遮罩".into()
            } else if summary.is_empty() {
                format!("↳ 回复 #{}", streamer.mask_id(&reply.to_string()))
            } else {
                format!(
                    "↳ {}",
                    excerpt(summary.lines().next().unwrap_or_default(), 30)
                )
            })
            .size(11)
            .color(p.muted),
        );
    }
    if let Some(source) = &media_source {
        let layout =
            media_layout::layout(source, width, state.cfg.settings.appearance.sticker_size);
        if masked {
            content = content.push(media::masked(source, layout, p));
        } else if let HistoryEntry::Live { message, .. } = item {
            content = content.push(media::bubble(state, message, source, layout, p));
            if let Some(caption) = message
                .content
                .formatted_text()
                .filter(|caption| !caption.text.trim().is_empty())
            {
                content = content.push(rich::body(
                    id,
                    caption,
                    p,
                    state.faces.mono,
                    state.revealed.contains(&id),
                ));
            }
        }
    } else {
        let message_body: View<'_> = if masked {
            text("•••• ••••• •••").color(p.muted).size(14).into()
        } else {
            match item {
                HistoryEntry::Live { message, .. } => message
                    .content
                    .formatted_text()
                    .filter(|text| !text.text.is_empty())
                    .map_or_else(
                        || {
                            text(message.content.media_kind().unwrap_or("消息"))
                                .size(14)
                                .into()
                        },
                        |t| rich::body(id, t, p, state.faces.mono, state.revealed.contains(&id)),
                    ),
                HistoryEntry::Deleted(m) => text(&m.snapshot.body)
                    .size(14)
                    .color(if state.cfg.settings.privacy.translucent_deleted {
                        p.muted
                    } else {
                        p.ink
                    })
                    .into(),
            }
        };
        content = content.push(container(message_body).width(Fill).height(Fill).clip(true));
    }
    let decoration = (!streamer.active && state.plugin_hooks_active())
        .then(|| {
            state
                .plugins
                .decorations
                .get(&id)
                .and_then(|items| items.first())
                .map(|item| text(&item.badge).size(10).color(p.muted))
        })
        .flatten();
    let mut controls = row![decoration, space::horizontal()]
        .align_y(Alignment::Center)
        .spacing(4);
    if deleted {
        controls = controls.push(
            button(icons::glyph(&icons::DELETE, 12., p.muted))
                .padding(2)
                .on_press(Msg::Purge(Some(id)))
                .style(move |_, st| p.button(Emphasis::Quiet, st)),
        );
    }
    if item.has_edits()
        && !masked
        && state.cfg.settings.privacy.ayu_features
        && state.cfg.settings.privacy.edit_history
    {
        controls = controls.push(
            button(text("已编辑").size(11).color(p.muted))
                .padding([1, 3])
                .on_press(Msg::Edits(id))
                .style(move |_, st| p.button(Emphasis::Quiet, st)),
        );
    }
    controls = controls
        .push(text(message_time(item.sent_at())).size(11).color(p.muted))
        .push((!status.is_empty()).then(|| text(status).size(11).color(p.muted)));
    if let Some(fold) = state
        .folds
        .get(&id)
        .filter(|_| state.cfg.settings.privacy.collapse_flood)
    {
        controls = controls.push(
            button(
                text(format!(
                    "{} {} 条",
                    if state.expanded.contains(&id) {
                        "收起"
                    } else {
                        "展开"
                    },
                    fold.hidden_count
                ))
                .size(11)
                .color(p.accent),
            )
            .padding([1, 4])
            .on_press(Msg::Fold(id))
            .style(move |_, s| p.button(Emphasis::Selected, s)),
        );
    }
    content = content.push(controls);
    let surface = if deleted && state.cfg.settings.privacy.translucent_deleted {
        p.incoming.scale_alpha(0.54)
    } else if outgoing {
        p.outgoing
    } else {
        p.incoming
    };
    let sticker = media_source.is_some()
        && !masked
        && matches!(item, HistoryEntry::Live { message, .. } if media_layout::is_sticker(&message.content));
    let padding = if sticker {
        Padding {
            top: 1.,
            bottom: 1.,
            left: 4.,
            right: 4.,
        }
    } else {
        Padding {
            top: 8.,
            bottom: 8.,
            left: 12.,
            right: 12.,
        }
    };
    let card = container(content)
        .padding(padding)
        .height(height - 8.)
        .width(width)
        .style(move |_| {
            if sticker {
                iced::widget::container::Style {
                    text_color: Some(p.ink),
                    ..Default::default()
                }
            } else {
                p.solid(surface, p.bubble)
            }
        })
        .clip(true);
    let card: View<'_> = if !masked && !deleted {
        mouse_area(card)
            .on_right_press(Msg::MessageActions(id))
            .into()
    } else {
        card.into()
    };
    let line = if outgoing {
        row![space::horizontal(), card, Space::new().width(16)]
    } else {
        row![Space::new().width(16), card, space::horizontal()]
    };
    container(line).height(height).width(Fill).into()
}

fn details(state: &State, p: Palette) -> View<'_> {
    let streamer = state.streamer();
    let mut data = Column::new().spacing(10);
    if state.profile.is_some() {
        data = data.push(profile_card(state, p));
    }
    if let Some(chat) = state.chat.and_then(|id| state.index.chat(id)) {
        data = data.push(section(
            p,
            "当前会话",
            column![
                label(chat_title(state, chat, false), 15),
                state.cfg.settings.privacy.show_ids.then(|| text(format!(
                    "会话 ID {}",
                    streamer.mask_id(&chat.id.to_string())
                ))
                .size(12)
                .color(p.muted)),
                action(p, "强制标记已读", Msg::Read, Emphasis::Quiet),
                action(p, "清理本会话留存", Msg::Purge(None), Emphasis::Quiet),
            ]
            .spacing(7),
        ));
    }
    if let Some(details) = &state.details {
        data = data.push(chat_tools(state, p, details));
    }
    panel(
        p,
        column![
            toolbar(
                p,
                "会话资料",
                row![icons::button_icon(
                    &icons::CLOSE,
                    "收起",
                    Msg::ToggleDetails,
                    p,
                    false
                )]
            ),
            scrollable(data).height(Fill),
        ]
        .spacing(11),
        DETAILS_WIDTH,
    )
}

fn profile_card(state: &State, p: Palette) -> View<'_> {
    let streamer = state.streamer();
    if let Some(profile) = &state.profile {
        let name = if streamer.self_mask().name {
            "•••".into()
        } else {
            format!("{} {}", profile.first_name, profile.last_name)
        };
        let phone = streamer
            .mask_phone(&profile.phone_number, state.cfg.settings.privacy.hide_phone)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "号码已隐藏".into());
        section(
            p,
            "当前账号",
            column![
                label(name, 15),
                text(phone).size(12).color(p.muted),
                state.cfg.settings.privacy.show_ids.then(|| text(format!(
                    "ID {}",
                    streamer.mask_id(&profile.id.to_string())
                ))
                .size(12)
                .color(p.muted))
            ]
            .spacing(6),
        )
    } else {
        text("正在载入账号资料").size(13).color(p.muted).into()
    }
}

fn chat_tools<'a>(state: &'a State, p: Palette, details: &'a crate::bridge::Details) -> View<'a> {
    let streamer = state.streamer();
    let mut topics = Column::new().spacing(6);
    for topic in &details.topics {
        let id = i64::from(topic.info.forum_topic_id);
        let hidden = details.hidden.contains(&id);
        topics = topics.push(
            row![
                text(if streamer.active {
                    "•••"
                } else {
                    &topic.info.name
                })
                .size(12)
                .width(Fill),
                action(
                    p,
                    if hidden { "恢复" } else { "隐藏" },
                    Msg::SetHidden(id, !hidden),
                    Emphasis::Quiet
                ),
            ]
            .align_y(Alignment::Center),
        );
    }
    if details.topics.is_empty() {
        topics = topics.push(text("当前会话没有可用话题").size(12).color(p.muted));
    }
    let mut radar = column![
        input("输入关键词或正则", &state.radar_text, Msg::RadarText)
            .secure(streamer.active)
            .on_submit(Msg::SaveRadar),
        row![
            choice(
                p,
                "普通",
                state.radar_mode == MatchMode::Literal,
                Msg::RadarMode(MatchMode::Literal)
            ),
            choice(
                p,
                "全词",
                state.radar_mode == MatchMode::WholeWord,
                Msg::RadarMode(MatchMode::WholeWord)
            ),
            choice(
                p,
                "正则",
                state.radar_mode == MatchMode::Regex,
                Msg::RadarMode(MatchMode::Regex)
            )
        ]
        .spacing(3),
        row![
            choice(
                p,
                "全部",
                state.radar_scope == Scope::Any,
                Msg::RadarScope(Scope::Any)
            ),
            choice(
                p,
                "私聊",
                state.radar_scope == Scope::Private,
                Msg::RadarScope(Scope::Private)
            ),
            choice(
                p,
                "群组",
                state.radar_scope == Scope::Group,
                Msg::RadarScope(Scope::Group)
            ),
            choice(
                p,
                "频道",
                state.radar_scope == Scope::Channel,
                Msg::RadarScope(Scope::Channel)
            )
        ]
        .spacing(2),
        action(p, "保存规则", Msg::SaveRadar, Emphasis::Selected),
    ]
    .spacing(5);
    for hit in details.radar.iter().take(14) {
        let keyword = if streamer.active {
            "•••"
        } else {
            &hit.keyword
        };
        radar = radar.push(action(
            p,
            format!(
                "{keyword} · {}",
                streamer.mask_id(&hit.message_id.to_string())
            ),
            Msg::OpenMessage(hit.message_id),
            Emphasis::Quiet,
        ));
    }
    if details.radar.is_empty() {
        radar = radar.push(text("暂无雷达记录").size(12).color(p.muted));
    }
    column![
        section(p, "论坛话题", topics),
        section(p, "关键词雷达", radar)
    ]
    .spacing(10)
    .into()
}
fn choice<'a>(p: Palette, title: &'static str, chosen: bool, msg: Msg) -> View<'a> {
    action(
        p,
        title,
        msg,
        if chosen {
            Emphasis::Selected
        } else {
            Emphasis::Quiet
        },
    )
}

fn overlay<'a>(state: &'a State, modal: &'a Modal, p: Palette) -> View<'a> {
    let dismiss = action(p, "关闭", Msg::Dismiss, Emphasis::Quiet);
    let body: View<'a> = match modal {
        Modal::Paste(kinds) => {
            let mut reasons = Column::new().spacing(6);
            for kind in kinds {
                reasons = reasons.push(
                    text(match kind {
                        SecretKind::Assignment => "密码或密钥赋值",
                        SecretKind::BotToken => "Telegram Bot Token",
                        SecretKind::ApiKey => "API Key",
                        SecretKind::PrivateKey => "PEM 私钥",
                        SecretKind::Jwt => "JWT",
                        SecretKind::Mnemonic => "BIP-39 风格助记词",
                    })
                    .color(p.warning)
                    .size(13),
                );
            }
            column![
                label("确认粘贴敏感内容", 21),
                text("检测到可能的凭据。确认前不会写入输入框。").size(13),
                reasons,
                row![
                    dismiss,
                    space::horizontal(),
                    action(p, "继续粘贴", Msg::Confirm, Emphasis::Primary)
                ]
            ]
            .spacing(11)
            .into()
        }
        Modal::Link(link) | Modal::PluginLink(link, _) => {
            let mut signals = Column::new().spacing(5);
            for &flag in &link.flags {
                signals = signals.push(text(rich::warning(flag)).size(13).color(p.warning));
            }
            let url = if !link.flags.is_empty() {
                "查看并确认链接后再复制"
            } else {
                "此链接将复制到剪贴板"
            };
            column![
                label("链接检查", 21),
                text(url).size(13).color(p.muted),
                text(&link.url).size(13),
                signals,
                row![
                    dismiss,
                    space::horizontal(),
                    action(p, "复制链接", Msg::CopyLink, Emphasis::Quiet),
                    (!link
                        .flags
                        .contains(&exd_privacy::LinkFlag::UnsupportedScheme))
                    .then(|| action(p, "确认并打开", Msg::OpenLink, Emphasis::Primary))
                ]
            ]
            .spacing(12)
            .into()
        }
        Modal::Versions(id, items) => {
            let streamer = state.streamer();
            let mut revisions = Column::new().spacing(10);
            for snapshot in items.iter() {
                revisions = revisions.push(section(
                    p,
                    "历史版本",
                    column![
                        text(format!("时间戳 {}", snapshot.at))
                            .size(11)
                            .color(p.muted),
                        text(
                            if streamer.active || inspect_paste(&snapshot.body).is_some() {
                                "内容已遮罩"
                            } else {
                                &snapshot.body
                            }
                        )
                        .size(14),
                        text(if streamer.active {
                            ""
                        } else {
                            snapshot.media.as_deref().unwrap_or_default()
                        })
                        .size(11)
                        .color(p.muted),
                    ]
                    .spacing(4),
                ));
            }
            column![
                toolbar(p, "编辑历史", row![dismiss]),
                text(format!("消息 {}", streamer.mask_id(&id.to_string())))
                    .size(12)
                    .color(p.muted),
                scrollable(revisions).height(258)
            ]
            .spacing(9)
            .into()
        }
        Modal::ReadMessage(id) => {
            let body = if state.cfg.settings.privacy.streamer_mode {
                "内容已遮罩"
            } else {
                state.message_body(*id)
            };
            column![
                toolbar(p, "消息全文", row![dismiss]),
                scrollable(text(body).size(15)).height(249)
            ]
            .spacing(9)
            .into()
        }
        Modal::MessageActions(id) => {
            let mut actions = column![
                toolbar(p, "消息操作", row![dismiss]),
                action(p, "读取全文", Msg::OpenMessage(*id), Emphasis::Quiet),
                action(p, "回复", Msg::SetReply(*id), Emphasis::Quiet),
                action(p, "转发", Msg::Forward(*id), Emphasis::Quiet),
            ]
            .spacing(6);
            if state.plugin_hooks_active() {
                for item in state.plugins.menu.iter() {
                    actions = actions.push(action(
                        p,
                        &item.title,
                        Msg::Plugin(PluginMsg::MenuClick(*id, item.clone())),
                        Emphasis::Quiet,
                    ));
                }
            }
            actions.into()
        }
        Modal::PluginNotice(message) => column![
            toolbar(p, "插件通知", row![dismiss]),
            text(if state.streamer().active {
                "内容已遮罩"
            } else {
                message
            })
            .size(13),
        ]
        .spacing(10)
        .into(),
        Modal::Profile => column![
            toolbar(p, "我的资料", row![dismiss]),
            profile_card(state, p),
        ]
        .spacing(8)
        .into(),
        Modal::Contacts | Modal::NewGroup | Modal::NewChannel => {
            contact_picker(state, modal, p, dismiss)
        }
        Modal::Purge(_) | Modal::PurgeAll => column![
            label(
                match modal {
                    Modal::Purge(Some(_)) => "永久清除这条留存？",
                    Modal::Purge(None) => "清理当前会话的留存？",
                    _ => "清理此账号的全部删除留存？",
                },
                20
            ),
            text("清除的快照与编辑记录将从本机索引移除。")
                .size(13)
                .color(p.muted),
            row![
                dismiss,
                space::horizontal(),
                action(p, "永久清除", Msg::Confirm, Emphasis::Primary)
            ],
        ]
        .spacing(12)
        .into(),
        Modal::Forward(_) => {
            let mut items = Column::new().spacing(5);
            for id in state.dialog_ids.iter().take(40) {
                if let Some(chat) = state.index.chat(*id) {
                    items = items.push(action(
                        p,
                        chat_title(state, chat, true),
                        Msg::ForwardTo(*id),
                        Emphasis::Selected,
                    ));
                }
            }
            column![
                toolbar(p, "转发到会话", row![dismiss]),
                scrollable(items).height(258)
            ]
            .spacing(10)
            .into()
        }
    };
    let layer = container(body)
        .padding(20)
        .width(Fill)
        .max_width(410.)
        .style(move |_| p.solid(p.rail, 16.));
    stack![scrim(Msg::Dismiss), container(opaque(layer)).center(Fill)]
        .width(Fill)
        .height(Fill)
        .into()
}

fn contact_picker<'a>(state: &'a State, modal: &Modal, p: Palette, dismiss: View<'a>) -> View<'a> {
    let masked = state.streamer().active;
    let (heading, create) = match modal {
        Modal::NewGroup => ("新建群组", true),
        Modal::NewChannel => ("新建频道", true),
        _ => ("联系人", false),
    };
    let mut form = column![toolbar(p, heading, row![dismiss])].spacing(10);
    if create {
        form = form.push(input("名称", &state.create_title, Msg::CreateTitle).secure(masked));
    }
    if !matches!(modal, Modal::NewChannel) {
        let mut contacts = Column::new().spacing(2);
        for profile in &*state.contacts {
            let chosen = state.create_members.contains(&profile.id);
            let name = if masked {
                "•••".into()
            } else {
                format!("{} {}", profile.first_name, profile.last_name)
            };
            contacts = contacts.push(action(
                p,
                name,
                Msg::PickContact(profile.id),
                if chosen {
                    Emphasis::Selected
                } else {
                    Emphasis::Quiet
                },
            ));
        }
        if state.contacts.is_empty() {
            contacts = contacts.push(text("没有匹配的联系人").size(12).color(p.muted));
        }
        form = form
            .push(
                input("搜索联系人", &state.contact_query, Msg::ContactQuery)
                    .secure(masked)
                    .on_submit(Msg::SearchContacts),
            )
            .push(scrollable(contacts).direction(thin_scrollbar()).height(196));
    }
    if create {
        let can_create = !state.create_pending
            && !state.create_title.trim().is_empty()
            && (!matches!(modal, Modal::NewGroup) || !state.create_members.is_empty());
        form = form.push(
            button(label(
                if state.create_pending {
                    "正在创建"
                } else {
                    "创建"
                },
                13,
            ))
            .padding([8, 14])
            .on_press_maybe(can_create.then_some(Msg::SubmitCreate))
            .style(move |_, st| p.button(Emphasis::Primary, st)),
        );
        if state.status.starts_with("创建") {
            form = form.push(text(&state.status).size(12).color(p.warning));
        }
    }
    form.into()
}
