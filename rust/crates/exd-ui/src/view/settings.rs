//! The centered settings box and its searchable original sections.
use iced::{
    Alignment, Border, Color,
    Length::{Fill, Shrink},
    Padding,
    widget::{
        Column, Space, button, column, container, opaque, row, scrollable, slider, space, stack,
        svg, text, toggler,
    },
};

use super::{action, icons, input, label, navigation::search, scrim, thin_scrollbar};
use crate::{
    Msg, View,
    rich::Link,
    state::{Setting, SettingsPage as Page, State},
    theme::{Emphasis, Palette},
};

const BOX_WIDTH: f32 = 392.;
const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Category {
    page: Page,
    description: &'static str,
    icon: &'static std::sync::LazyLock<svg::Handle>,
}

const CATEGORIES: [Category; 9] = [
    Category {
        page: Page::Appearance,
        description: "图标、会话列表、\n文件夹与导航",
        icon: &icons::PALETTE,
    },
    Category {
        page: Page::Messages,
        description: "显示、手势、\n输入与媒体",
        icon: &icons::CHAT,
    },
    Category {
        page: Page::Translation,
        description: "服务、语言、\n消息翻译",
        icon: &icons::LANGUAGE,
    },
    Category {
        page: Page::Privacy,
        description: "号码、ID、\n主播模式",
        icon: &icons::PRIVACY,
    },
    Category {
        page: Page::Network,
        description: "tg-ws-proxy、\n下载与连接",
        icon: &icons::WIFI,
    },
    Category {
        page: Page::Plugins,
        description: "插件、引擎、\n检查",
        icon: &icons::PLUGINS,
    },
    Category {
        page: Page::Ai,
        description: "AI 助手、\n服务提供商",
        icon: &icons::AI,
    },
    Category {
        page: Page::Updates,
        description: "应用版本、\n更新与备份",
        icon: &icons::UPDATE,
    },
    Category {
        page: Page::Support,
        description: "徽章、捐助、链接",
        icon: &icons::HEART,
    },
];

fn title(page: Page) -> &'static str {
    match page {
        Page::Index => "exDesktop 设置",
        Page::Appearance => "外观",
        Page::Messages => "消息",
        Page::Translation => "翻译",
        Page::Privacy => "隐私",
        Page::Network => "网络",
        Page::Proxy => "TG WS Proxy 参数",
        Page::Storage => "自定义保存目录",
        Page::Plugins => "插件",
        Page::Ai => "AI 聊天",
        Page::Updates => "更新",
        Page::Support => "支持",
        Page::Other => "其他",
    }
}

pub(super) fn overlay(s: &State, p: Palette, page: Page) -> View<'_> {
    let header = row![
        icons::button_icon(&icons::BACK, "返回", Msg::SettingsBack, p, false),
        label(title(page), 17).width(Fill),
        icons::button_icon(&icons::CLOSE, "关闭", Msg::CloseSettings, p, false),
    ]
    .align_y(Alignment::Center)
    .spacing(14)
    .height(56)
    .padding([0, 10]);
    let index = page == Page::Index && s.settings_search.trim().is_empty();
    let body = if index {
        index_tiles(p)
    } else {
        search_results(s, p, page)
    };
    let hero = if index {
        brand_header(p)
    } else {
        Space::new().into()
    };
    let search_padding = if index {
        Padding::from([0, 10]).bottom(16.)
    } else {
        Padding::from([8, 12]).bottom(14.)
    };
    let search_box = container(search(
        &s.settings_search,
        Msg::SettingsSearch,
        "settings-search",
        p,
        false,
    ))
    .padding(search_padding);
    let results = scrollable(container(body).padding(Padding::from([0, 10]).bottom(16.)))
        .id("settings")
        .direction(thin_scrollbar())
        .width(Fill)
        .height(Fill);
    let card = container(column![header, hero, search_box, results])
        .width(BOX_WIDTH)
        .height((s.size.height * 0.85).round())
        .clip(true)
        .style(move |_| p.solid(p.rail, 16.));
    stack![
        scrim(Msg::CloseSettings),
        container(opaque(card)).center(Fill),
    ]
    .width(Fill)
    .height(Fill)
    .into()
}

fn brand_header<'a>(p: Palette) -> View<'a> {
    container(
        column![
            icons::brand(),
            space::vertical().height(7),
            label("exDesktop", 20),
            label(VERSION, 13).color(p.muted),
        ]
        .align_x(Alignment::Center)
        .spacing(5),
    )
    .center_x(Fill)
    .padding(Padding::new(0.).top(10.).bottom(15.))
    .into()
}

fn index_tiles<'a>(p: Palette) -> View<'a> {
    let mut list = Column::new().spacing(1);
    let (pairs, _) = CATEGORIES[..8].as_chunks::<2>();
    for (i, pair) in pairs.iter().enumerate() {
        let top = if i == 0 { 18. } else { 4. };
        list = list.push(
            row![
                tile(p, &pair[0], iced::border::radius(4.).top_left(top), 74.),
                tile(p, &pair[1], iced::border::radius(4.).top_right(top), 74.),
            ]
            .spacing(1),
        );
    }
    list = list
        .push(tile(p, &CATEGORIES[8], iced::border::radius(4.), 74.))
        .push(tile(
            p,
            &Category {
                page: Page::Other,
                description: "",
                icon: &icons::STAR,
            },
            iced::border::radius(4.).bottom(18.),
            39.,
        ));
    list.into()
}

fn tile<'a>(p: Palette, cat: &Category, radius: iced::border::Radius, height: f32) -> View<'a> {
    let icon = if cat.description.is_empty() {
        icons::glyph(cat.icon, 22., p.accent)
    } else {
        icons::tonal(cat.icon, p, 38.)
    };
    button(
        container(
            row![
                icon,
                column![
                    label(title(cat.page), 14),
                    (!cat.description.is_empty())
                        .then(|| label(cat.description, 12).color(p.muted).line_height(1.22)),
                ]
                .spacing(1)
            ]
            .align_y(Alignment::Center)
            .spacing(12),
        )
        .center_y(height),
    )
    .width(Fill)
    .height(height)
    .on_press(Msg::ShowSettings(cat.page))
    .padding([0, 12])
    .style(move |_, status| button::Style {
        background: Some(
            p.card_bg(matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            ))
            .into(),
        ),
        text_color: p.ink,
        border: Border::default().rounded(radius),
        ..Default::default()
    })
    .into()
}

fn search_results(s: &State, p: Palette, page: Page) -> View<'_> {
    let query = s.settings_search.trim().to_lowercase();
    let mut matches = Column::new().spacing(14).width(Fill);
    let mut found = false;
    if page == Page::Index {
        for category in &CATEGORIES {
            let section = sections(s, p, category.page, &query);
            if !section.is_empty() {
                found = true;
                matches = matches
                    .push(label(title(category.page), 14))
                    .extend(section);
            }
        }
        let other = sections(s, p, Page::Other, &query);
        if !other.is_empty() {
            found = true;
            matches = matches.push(label(title(Page::Other), 14)).extend(other);
        }
    } else {
        let section = sections(s, p, page, &query);
        found = !section.is_empty();
        matches = matches.extend(section);
    }
    if !found {
        matches = matches.push(text("没有匹配的设置").color(p.muted).size(13));
    }
    matches.into()
}

#[derive(Clone, Copy)]
struct Filter<'q> {
    query: &'q str,
    p: Palette,
}

impl Filter<'_> {
    fn group<'a>(
        self,
        heading: &'static str,
        rows: impl IntoIterator<Item = Option<View<'a>>>,
        about: &'static str,
    ) -> Option<View<'a>> {
        let p = self.p;
        let mut rows = rows.into_iter().flatten();
        let first = rows.next()?;
        let mut card = Column::new().push(first);
        for value in rows {
            card = card
                .push(
                    container(Space::new())
                        .height(1)
                        .width(Fill)
                        .style(move |_| p.solid(p.rail, 0.)),
                )
                .push(value);
        }
        Some(
            column![
                (!heading.is_empty()).then(|| container(label(heading, 14)).padding([0, 12])),
                container(card)
                    .width(Fill)
                    .style(move |_| p.solid(p.card, 18.)),
                (!about.is_empty()).then(|| container(
                    text(about).size(12).line_height(1.25).color(p.muted)
                )
                .padding([0, 12])),
            ]
            .spacing(8)
            .width(Fill)
            .into(),
        )
    }

    fn includes(self, haystack: &str) -> bool {
        self.query.is_empty() || haystack.to_lowercase().contains(self.query)
    }

    fn control<'a>(
        self,
        name: &'static str,
        tags: &'static str,
        on: bool,
        setting: Setting,
    ) -> Option<View<'a>> {
        self.switch(name, "", tags, on, Msg::Set(setting, !on))
    }

    fn switch<'a>(
        self,
        name: &'static str,
        subtitle: &'static str,
        tags: &'static str,
        on: bool,
        message: Msg,
    ) -> Option<View<'a>> {
        (self.includes(name) || self.includes(tags)).then(|| {
            line(
                column![
                    label(name, 14),
                    (!subtitle.is_empty()).then(|| text(subtitle).color(self.p.muted).size(12)),
                ]
                .spacing(2)
                .width(Fill)
                .into(),
                switch(self.p, on, message),
            )
        })
    }

    fn link<'a>(self, name: &'static str, tags: &'static str, msg: Msg) -> Option<View<'a>> {
        (self.includes(name) || self.includes(tags)).then(|| {
            item_button(
                self.p,
                name,
                icons::glyph(&icons::NEXT, 15., self.p.muted),
                msg,
            )
        })
    }
}

fn sections<'a>(s: &'a State, p: Palette, page: Page, query: &str) -> Vec<View<'a>> {
    let query = if title(page).to_lowercase().contains(query) {
        ""
    } else {
        query
    };
    let f = Filter { query, p };
    match page {
        Page::Appearance => appearance(s, f),
        Page::Privacy => privacy(s, f),
        Page::Messages => messages(s, f),
        Page::Network | Page::Proxy | Page::Storage => network(s, f, page),
        Page::Other => f
            .group(
                "",
                [
                    f.link("导出设置预设", "preset export", Msg::ExportPreset),
                    f.link("导入设置预设", "preset import", Msg::ImportPreset),
                ],
                "通过剪贴板导入或导出设置。导出的预设已去除应用凭据和代理密钥。",
            )
            .into_iter()
            .collect(),
        Page::Updates => f
            .group(
                "",
                [
                    f.includes("版本 version")
                        .then(|| value(p, "当前版本", VERSION)),
                    f.link(
                        "上游发布记录",
                        "release update",
                        project_link("https://github.com/metawka/exDesktop/releases"),
                    ),
                ],
                "",
            )
            .into_iter()
            .collect(),
        Page::Support => f
            .group(
                "",
                [
                    f.link(
                        "exDesktop 官网",
                        "support website",
                        project_link("https://exdesktop.xyz"),
                    ),
                    f.link(
                        "项目源码",
                        "source code",
                        project_link("https://github.com/metawka/exDesktop"),
                    ),
                ],
                "",
            )
            .into_iter()
            .collect(),
        Page::Plugins => f
            .group(
                "",
                [
                    f.includes("插件引擎 plugins catalog").then(|| {
                        value(
                            p,
                            "插件引擎",
                            if s.cfg.settings.plugins.enabled {
                                "运行中"
                            } else {
                                "已停止"
                            },
                        )
                    }),
                    f.link(
                        "exDesktop 目录",
                        "plugins catalog",
                        Msg::ShowSettings(Page::Plugins),
                    ),
                ],
                "",
            )
            .into_iter()
            .collect(),
        Page::Translation | Page::Ai => f
            .group(
                "",
                [f.includes(title(page)).then(|| value(p, "服务", "未接入"))],
                "",
            )
            .into_iter()
            .collect(),
        Page::Index => Vec::new(),
    }
}

fn project_link(url: &'static str) -> Msg {
    Msg::InspectLink(Link {
        url: url.into(),
        flags: Vec::new(),
    })
}

fn appearance<'a>(s: &'a State, f: Filter<'_>) -> Vec<View<'a>> {
    let a = &s.cfg.settings.appearance;
    let p = f.p;
    let avatar = f.includes("头像圆角 avatar corners");
    let bubble = f.includes("消息圆角 message corners bubble radius");
    let sticker = f.includes("贴纸大小 sticker size");
    [
        f.group(
            "",
            [
                f.control("Material Design 3", "md3", a.md3, Setting::Md3),
                f.control("主页", "home screen", a.home_screen, Setting::Home),
                f.control("GPU 毛玻璃", "gpu blur", a.gpu_blur, Setting::Blur),
            ],
            "启用 Material Design 3 样式，显示圆角卡片、浮动顶栏与输入栏。",
        ),
        f.group(
            "",
            [f.control(
                "平滑滚动",
                "smooth scrolling",
                a.smooth_scroll,
                Setting::Smooth,
            )],
            "",
        ),
        f.group(
            "头像圆角",
            [
                avatar.then(|| {
                    range(
                        p,
                        a.avatar_radius.min(28),
                        28,
                        "方形",
                        "圆形",
                        Msg::AvatarRadius,
                    )
                }),
                avatar.then(|| avatar_preview(p, a.avatar_radius)),
            ],
            "",
        ),
        f.group(
            "消息圆角",
            [
                bubble.then(|| range(p, a.bubble_radius.min(24), 24, "方角", "圆角", Msg::Radius)),
                bubble.then(|| message_preview(p, false, false)),
            ],
            "",
        ),
        f.group(
            "贴纸大小",
            [
                sticker.then(|| sticker_range(p, a.sticker_size)),
                sticker.then(|| {
                    text("无底框贴纸的显示大小。")
                        .size(12)
                        .color(p.muted)
                        .into()
                }),
            ],
            "",
        ),
        f.group(
            "",
            [
                f.control(
                    "Expressive 样式",
                    "expressive",
                    a.expressive,
                    Setting::Expressive,
                ),
                f.control("夜间模式", "night dark", a.dark, Setting::Dark),
            ],
            "",
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn privacy<'a>(s: &'a State, f: Filter<'_>) -> Vec<View<'a>> {
    let q = &s.cfg.settings.privacy;
    let p = f.p;
    let mut ayu = vec![f.switch(
        "AyuGram 功能",
        "幽灵模式、删除消息留存与编辑历史",
        "ayu features",
        q.ayu_features,
        Msg::Set(Setting::Ayu, !q.ayu_features),
    )];
    if q.ayu_features {
        let show_ghost = s.ghost_expanded || !f.query.is_empty();
        if f.includes("幽灵模式 ghost mode") {
            ayu.push(Some(line(
                button(
                    row![
                        label(format!("幽灵模式  {}/5", q.ghost_count()), 14),
                        icons::glyph(
                            if s.ghost_expanded {
                                &icons::DOWN
                            } else {
                                &icons::NEXT
                            },
                            14.,
                            p.muted
                        ),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding(0)
                .on_press(Msg::ToggleGhostPanel)
                .style(move |_, st| p.button(Emphasis::Quiet, st))
                .into(),
                switch(p, q.ghost_active(), Msg::ToggleGhost),
            )));
        }
        if show_ghost {
            ayu.extend([
                f.control("隐藏已读回执", "ghost read", q.ghost_read, Setting::Read),
                f.control(
                    "隐藏动态浏览",
                    "ghost stories",
                    q.ghost_stories,
                    Setting::Stories,
                ),
                f.control(
                    "隐藏在线状态",
                    "ghost online",
                    q.ghost_online,
                    Setting::Online,
                ),
                f.control(
                    "隐藏正在输入",
                    "ghost typing",
                    q.ghost_typing,
                    Setting::Typing,
                ),
                f.control(
                    "发送后恢复离线",
                    "ghost offline",
                    q.ghost_offline,
                    Setting::Offline,
                ),
            ]);
        }
        ayu.extend([
            f.control(
                "保存已删除消息",
                "save deleted messages",
                q.keep_deleted,
                Setting::Deleted,
            ),
            f.control(
                "保留编辑历史",
                "save edit history",
                q.edit_history,
                Setting::Edits,
            ),
            f.control(
                "保存阅后即焚媒体",
                "save view-once media",
                q.save_ttl,
                Setting::Ttl,
            ),
            f.control(
                "半透明显示已删除消息",
                "translucent deleted messages",
                q.translucent_deleted,
                Setting::TranslucentDeleted,
            ),
            f.includes("半透明显示已删除消息 预览 translucent deleted messages")
                .then(|| message_preview(p, true, q.translucent_deleted)),
            f.includes("删除标记 deleted mark")
                .then(|| value(p, "删除标记", "垃圾桶")),
            f.includes("清除留存消息 clear saved messages").then(|| {
                button(label("清除留存消息", 14).color(p.warning))
                    .padding([9, 12])
                    .height(38)
                    .width(Fill)
                    .on_press(Msg::PurgeAll)
                    .style(move |_, st| p.button(Emphasis::Quiet, st))
                    .into()
            }),
        ]);
    }
    [
        f.group(
            "",
            [f.switch(
                "主播模式",
                "保护直播与屏幕共享时的隐私",
                "streamer mode",
                q.streamer_mode,
                Msg::ToggleStreamer,
            )],
            "",
        ),
        f.group(
            "个人资料",
            [
                f.control(
                    "隐藏手机号码",
                    "hide phone number",
                    q.hide_phone,
                    Setting::HidePhone,
                ),
                f.control(
                    "显示 ID 和 DC",
                    "show id and dc",
                    q.show_ids,
                    Setting::ShowIds,
                ),
            ],
            "",
        ),
        f.group(
            "AyuGram",
            ayu,
            "幽灵模式也可从侧边菜单切换。已删除的消息仅保存在本机。",
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn messages<'a>(s: &'a State, f: Filter<'_>) -> Vec<View<'a>> {
    let q = &s.cfg.settings.privacy;
    let m = &s.cfg.settings.messages;
    [
        f.group(
            "会话",
            [
                f.control(
                    "折叠刷屏",
                    "collapse flood",
                    q.collapse_flood,
                    Setting::Flood,
                ),
                f.control("隐藏广告", "block ads", q.block_ads, Setting::Ads),
                f.control(
                    "关键词雷达",
                    "keyword radar",
                    q.keyword_radar,
                    Setting::Radar,
                ),
            ],
            "",
        ),
        f.group(
            "输入",
            [
                f.switch(
                    "引用回复",
                    "回复时引用原消息的文字",
                    "reply with quote",
                    m.reply_with_quote,
                    Msg::Set(Setting::QuoteReply, !m.reply_with_quote),
                ),
                f.control(
                    "字符计数",
                    "character counter",
                    m.character_counter,
                    Setting::Counter,
                ),
                f.control("粘贴护盾", "paste guard", q.paste_guard, Setting::Paste),
            ],
            "粘贴内容疑似包含密码、密钥或助记词时，会先提示确认。",
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn network<'a>(s: &'a State, f: Filter<'_>, page: Page) -> Vec<View<'a>> {
    let p = f.p;
    let proxy = &s.cfg.settings.proxy;
    let endpoint = s.proxy.as_deref().unwrap_or(if proxy.enabled {
        "等待启动"
    } else {
        "已关闭"
    });
    match page {
        Page::Proxy => f
            .group(
                "",
                [
                    f.includes("监听地址 listen port")
                        .then(|| value(p, "监听地址", endpoint)),
                    f.includes("监听端口 listen port").then(|| {
                        line(
                            label("监听端口", 14).width(Fill).into(),
                            input("1443", &s.port, Msg::Port).width(104).into(),
                        )
                    }),
                    f.includes("连接池大小 pool size")
                        .then(|| range(p, proxy.pool_size, 64, "关闭", "64", Msg::Pool)),
                    f.includes("Fake-TLS 域名 domain").then(|| {
                        line(
                            label("Fake-TLS 域名", 14).width(Fill).into(),
                            input("可选", &s.domain, Msg::Domain).width(166).into(),
                        )
                    }),
                ],
                "内置代理仅监听本机地址。",
            )
            .into_iter()
            .collect(),
        Page::Storage => f
            .group(
                "",
                [f.includes("保存目录 folder").then(|| {
                    container(
                        column![
                            input("绝对路径", &s.save_folder, Msg::SaveFolder)
                                .on_submit(Msg::CommitSaveFolder)
                                .secure(s.streamer().active),
                            action(p, "保存目录", Msg::CommitSaveFolder, Emphasis::Primary),
                            (s.status == "请输入绝对路径")
                                .then(|| text(&s.status).size(12).color(p.warning)),
                        ]
                        .spacing(10),
                    )
                    .padding(12)
                    .width(Fill)
                    .into()
                })],
                "留空时使用账号的默认目录。阅后即焚媒体按账号保存至选定位置。",
            )
            .into_iter()
            .collect(),
        _ => [
            f.group(
                "",
                [
                    f.control("使用 tg-ws-proxy", "proxy", proxy.enabled, Setting::Proxy),
                    f.link(
                        "TG WS Proxy 参数",
                        "proxy settings 连接池 端口 域名",
                        Msg::ShowSettings(Page::Proxy),
                    ),
                ],
                "通过内置 tg-ws-proxy 以 WebSocket 连接 Telegram。代理在本机运行。",
            ),
            f.group(
                "下载加速",
                [
                    f.includes("下载加速 download speed boost").then(|| {
                        container(
                            column![
                                row![
                                    container(Space::new())
                                        .width(Fill)
                                        .height(12)
                                        .style(move |_| p.solid(p.elevated, 6.)),
                                    label("默认", 12).color(p.muted),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                                row![
                                    text("关闭").size(12),
                                    space::horizontal(),
                                    text("快速").size(12),
                                    space::horizontal(),
                                    text("极速").size(12),
                                ],
                            ]
                            .spacing(8),
                        )
                        .padding([9, 12])
                        .style(move |_| container::Style {
                            text_color: Some(p.muted),
                            ..Default::default()
                        })
                        .into()
                    }),
                    f.includes("上传加速 upload speed boost")
                        .then(|| line(label("上传加速", 14).into(), switch(p, false, None))),
                ],
                "TDLib 管理传输速度。当前版本的加速控件不可用。",
            ),
            f.group(
                "存储",
                [f.link(
                    "自定义保存目录",
                    "custom save folder 存储",
                    Msg::ShowSettings(Page::Storage),
                )],
                "留存媒体会保存到选定的目录。",
            ),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn item_button<'a>(p: Palette, name: &'static str, right: View<'a>, message: Msg) -> View<'a> {
    button(row![label(name, 14).width(Fill), right].align_y(Alignment::Center))
        .width(Fill)
        .height(38)
        .padding([0, 12])
        .on_press(message)
        .style(move |_, st| p.button(Emphasis::Quiet, st))
        .into()
}

fn line<'a>(left: View<'a>, right: View<'a>) -> View<'a> {
    container(
        row![container(left).width(Fill), right]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .width(Fill)
    .padding([9, 12])
    .into()
}

fn value<'a>(p: Palette, title: &'static str, value: &'a str) -> View<'a> {
    line(
        label(title, 14).into(),
        label(value, 13).color(p.muted).into(),
    )
}

pub(super) fn switch<'a>(p: Palette, on: bool, msg: impl Into<Option<Msg>>) -> View<'a> {
    let message = msg.into();
    toggler(on)
        .size(17)
        .width(Shrink)
        .on_toggle_maybe(message.map(|message| move |_| message.clone()))
        .style(move |_, state| {
            let hovered = matches!(state, toggler::Status::Hovered { .. });
            toggler::Style {
                background: if on { p.accent } else { p.elevated }.into(),
                background_border_width: if on { 0. } else { 1. },
                background_border_color: p.muted.scale_alpha(if hovered { 1. } else { 0.68 }),
                foreground: if on { p.on_accent } else { p.muted }.into(),
                foreground_border_width: 0.,
                foreground_border_color: Color::TRANSPARENT,
                text_color: None,
                border_radius: None,
                padding_ratio: if on { 0.12 } else { 0.22 },
            }
        })
        .into()
}

fn range<'a>(
    p: Palette,
    val: u8,
    max: u8,
    from: &'static str,
    to: &'static str,
    change: fn(u8) -> Msg,
) -> View<'a> {
    container(
        column![
            row![
                slider(0..=max, val, change)
                    .height(14)
                    .style(move |_, _| slider::Style {
                        rail: slider::Rail {
                            backgrounds: (p.accent.into(), p.elevated.into()),
                            width: 12.,
                            border: Border::default().rounded(7.),
                        },
                        handle: slider::Handle {
                            shape: slider::HandleShape::Rectangle {
                                width: 4,
                                border_radius: 2.0.into()
                            },
                            background: p.accent.into(),
                            border_width: 0.,
                            border_color: Color::TRANSPARENT,
                        },
                    }),
                label(val.to_string(), 13),
            ]
            .align_y(Alignment::Center)
            .spacing(8),
            row![
                text(from).size(12).color(p.muted),
                space::horizontal(),
                text(to).size(12).color(p.muted)
            ],
        ]
        .spacing(7),
    )
    .width(Fill)
    .padding([8, 12])
    .into()
}

fn sticker_range<'a>(p: Palette, val: u16) -> View<'a> {
    let value = val.clamp(80, 240) as u8;
    container(
        column![
            row![
                slider(80..=240, value, |value| Msg::StickerSize(u16::from(value)))
                    .height(14)
                    .style(move |_, _| slider::Style {
                        rail: slider::Rail {
                            backgrounds: (p.accent.into(), p.elevated.into()),
                            width: 12.,
                            border: Border::default().rounded(7.),
                        },
                        handle: slider::Handle {
                            shape: slider::HandleShape::Rectangle {
                                width: 4,
                                border_radius: 2.0.into(),
                            },
                            background: p.accent.into(),
                            border_width: 0.,
                            border_color: Color::TRANSPARENT,
                        },
                    }),
                label(value.to_string(), 13),
            ]
            .align_y(Alignment::Center)
            .spacing(8),
            row![
                text("小").size(12).color(p.muted),
                space::horizontal(),
                text("大").size(12).color(p.muted),
            ],
        ]
        .spacing(7),
    )
    .width(Fill)
    .padding([8, 12])
    .into()
}

fn avatar_preview<'a>(p: Palette, radius: u8) -> View<'a> {
    container(
        row![
            block(p, 46., 46., f32::from(radius.min(28)) * 46. / 56., p.muted),
            column![
                block(p, 128., 9., 5., p.elevated),
                block(p, 205., 9., 5., p.elevated)
            ]
            .spacing(10),
        ]
        .align_y(Alignment::Center)
        .spacing(14),
    )
    .width(Fill)
    .padding([11, 13])
    .into()
}

fn message_preview<'a>(p: Palette, deleted: bool, translucent: bool) -> View<'a> {
    let radius = p.bubble;
    let card = |surface, bar, width, tail: View<'a>| {
        container(
            row![
                block(
                    p,
                    bar,
                    5.,
                    3.,
                    p.accent.scale_alpha(if translucent { 0.45 } else { 0.64 })
                ),
                space::horizontal(),
                tail
            ]
            .align_y(Alignment::Center),
        )
        .width(width)
        .height(36)
        .align_y(Alignment::Center)
        .padding([0, 11])
        .style(move |_| p.solid(surface, radius))
    };
    let preview: View<'a> = if deleted {
        card(
            p.elevated.scale_alpha(if translucent { 0.45 } else { 1. }),
            62.,
            215.,
            row![
                icons::glyph(&icons::DELETE, 11., p.muted),
                text("12:30").size(11).color(p.muted)
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .into(),
        )
        .into()
    } else {
        column![
            card(p.elevated, 88., 186., Space::new().into()),
            row![
                space::horizontal(),
                card(p.muted.scale_alpha(0.62), 78., 150., Space::new().into())
            ],
        ]
        .spacing(4)
        .into()
    };
    container(preview)
        .width(Fill)
        .padding(Padding::new(12.))
        .into()
}

fn block<'a>(p: Palette, width: f32, height: f32, radius: f32, color: Color) -> View<'a> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| p.solid(color, radius))
        .into()
}
