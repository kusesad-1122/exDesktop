//! Plugin center, local review dialogs and the persisted activity journal.
use exd_core::PluginSecurityLevel;
use exd_plugins::{
    GuardReport, GuardSeverity, GuardVerdict, Permission, PermissionGrant, PluginSnapshot,
    PluginSource, SettingFieldKind,
};
use iced::{
    Alignment, Border, Color,
    Length::{Fill, FillPortion, Shrink},
    Padding,
    widget::{
        Column, Row, Space, button, column, container, opaque, row, scrollable, space, stack, svg,
        text, text_editor, text_input, tooltip,
    },
};
use serde_json::Value;

use super::{action, excerpt, icons, input, label, scrim, settings::switch, thin_scrollbar};
use crate::{
    Msg, View,
    bridge::PluginGrant,
    state::{PluginFilter, PluginMsg, PluginPanel, PluginSection, State},
    theme::{Emphasis, Palette},
};

const CENTER_WIDTH: f32 = 880.;
const SIDEBAR_WIDTH: f32 = 194.;
const SOURCE_PAGE_CHARS: usize = 4_000;

fn msg(message: PluginMsg) -> Msg {
    Msg::Plugin(message)
}

pub(super) fn overlay(s: &State, p: Palette) -> View<'_> {
    let width = (s.size.width - 24.).min(CENTER_WIDTH);
    let side = sidebar(s, p);
    let main = match s.plugins.section {
        PluginSection::Catalog => catalog(s, p, width),
        PluginSection::Engine => engine_settings(s, p),
        PluginSection::Audit => audit(s, p),
    };
    let divider = container(Space::new())
        .width(1)
        .height(Fill)
        .style(move |_| p.solid(p.elevated, 0.));
    let content = container(
        row![
            side,
            divider,
            container(main).width(Fill).height(Fill).padding([14, 16]),
        ]
        .height(Fill)
        .width(Fill),
    )
    .width(width)
    .height((s.size.height - 48.).min(570.))
    .style(move |_| p.solid(p.rail, 18.))
    .clip(true);
    let layer = stack![
        scrim(msg(PluginMsg::Close)),
        container(opaque(content)).center(Fill),
    ];
    if let Some(panel) = &s.plugins.panel {
        stack![layer, dialog(s, p, panel)]
            .width(Fill)
            .height(Fill)
            .into()
    } else {
        layer.width(Fill).height(Fill).into()
    }
}

fn sidebar(s: &State, p: Palette) -> View<'_> {
    let filters = [
        ("全部", PluginFilter::All, &*icons::PLUGINS),
        ("已启用", PluginFilter::Enabled, &*icons::CHECK),
        ("已禁用", PluginFilter::Disabled, &*icons::DISABLED),
        ("有错误", PluginFilter::Errors, &*icons::FLAG),
        ("已置顶", PluginFilter::Pinned, &*icons::PIN),
    ];
    let mut filter_rows = Column::new().spacing(1);
    for (title, filter, icon) in filters {
        filter_rows = filter_rows.push(side_row(
            p,
            icon,
            title,
            Some(
                s.plugins
                    .catalog
                    .iter()
                    .filter(|item| filter.matches(item))
                    .count(),
            ),
            msg(PluginMsg::Filter(filter)),
            s.plugins.section == PluginSection::Catalog && s.plugins.filter == filter,
        ));
    }
    let mut sources = Column::new().spacing(1);
    for (title, source, icon) in [
        ("全部来源", None, &*icons::FOLDER),
        ("内置可信", Some(PluginSource::Builtin), &*icons::SHIELD),
        ("本地导入", Some(PluginSource::Local), &*icons::DOWNLOAD),
    ] {
        let count = s
            .plugins
            .catalog
            .iter()
            .filter(|plugin| source.is_none_or(|source| source == plugin.source))
            .count();
        sources = sources.push(side_row(
            p,
            icon,
            title,
            Some(count),
            msg(PluginMsg::SourceFilter(source)),
            s.plugins.section == PluginSection::Catalog && s.plugins.source_filter == source,
        ));
    }
    let running = s.plugins.loaded && s.cfg.settings.plugins.enabled;
    let engine = container(
        row![
            column![
                label("插件引擎", 14),
                text(if !s.plugins.loaded {
                    "正在载入"
                } else if running {
                    "运行中"
                } else {
                    "已停止"
                })
                .size(12)
                .color(p.muted),
            ]
            .spacing(3)
            .width(Fill),
            switch(
                p,
                s.cfg.settings.plugins.enabled,
                s.plugins
                    .loaded
                    .then(|| msg(PluginMsg::EngineEnabled(!running)))
            ),
        ]
        .align_y(Alignment::Center),
    )
    .padding([10, 10])
    .width(Fill);
    let engine_rows = side_group(
        p,
        column![
            engine,
            separator(p),
            side_row(
                p,
                &icons::SETTINGS,
                "引擎设置",
                None,
                msg(PluginMsg::Section(PluginSection::Engine)),
                s.plugins.section == PluginSection::Engine,
            ),
            separator(p),
            side_row(
                p,
                &icons::LIST,
                "活动审计日志",
                None,
                msg(PluginMsg::Section(PluginSection::Audit)),
                s.plugins.section == PluginSection::Audit,
            ),
        ],
    );
    let body = column![
        engine_rows,
        group_heading(p, "筛选"),
        side_group(p, filter_rows),
        group_heading(p, "来源"),
        side_group(p, sources),
    ]
    .spacing(6);
    container(
        column![
            row![
                label("插件", 15).width(Fill),
                icons::button_icon(&icons::CLOSE, "关闭", msg(PluginMsg::Close), p, false),
            ]
            .align_y(Alignment::Center)
            .padding([0, 3]),
            scrollable(body).direction(thin_scrollbar()).height(Fill),
        ]
        .spacing(7),
    )
    .padding([10, 9])
    .width(SIDEBAR_WIDTH)
    .height(Fill)
    .into()
}

fn separator<'a>(p: Palette) -> View<'a> {
    container(Space::new())
        .height(1)
        .width(Fill)
        .style(move |_| p.solid(p.rail, 0.))
        .into()
}

fn group_heading<'a>(p: Palette, title: &'static str) -> View<'a> {
    container(label(title, 13).color(p.ink))
        .padding(Padding::from([6, 9]).bottom(2.))
        .into()
}

fn side_group<'a>(
    p: Palette,
    rows: Column<'a, Msg, iced::Theme, crate::gpu::Renderer>,
) -> View<'a> {
    container(rows)
        .width(Fill)
        .style(move |_| p.solid(p.card, 13.))
        .clip(true)
        .into()
}

fn side_row<'a>(
    p: Palette,
    icon: &svg::Handle,
    title: &'static str,
    count: Option<usize>,
    message: Msg,
    selected: bool,
) -> View<'a> {
    button(
        row![
            icons::glyph(icon, 18., if selected { p.ink } else { p.muted }),
            label(title, 13).width(Fill),
            count.map(|value| label(value.to_string(), 12).color(p.muted)),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .width(Fill)
    .height(36)
    .padding([0, 10])
    .on_press(message)
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(
                if selected || hovered {
                    p.selected
                } else {
                    p.card
                }
                .into(),
            ),
            text_color: p.ink,
            border: Border::default().rounded(4.),
            ..Default::default()
        }
    })
    .into()
}

fn toolbar_search(s: &State, p: Palette) -> View<'_> {
    container(
        row![
            icons::glyph(&icons::SEARCH, 16., p.muted),
            text_input("按名称、作者或描述搜索", &s.plugins.search)
                .on_input(|value| msg(PluginMsg::Search(value)))
                .secure(s.streamer().active)
                .padding([6, 0])
                .size(12)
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
        .spacing(7)
        .padding([0, 11]),
    )
    .width(Fill)
    .height(32)
    .align_y(Alignment::Center)
    .style(move |_| p.solid(p.field, 16.))
    .into()
}

fn toolbar_button<'a>(
    p: Palette,
    content: impl Into<View<'a>>,
    press: Option<Msg>,
    primary: bool,
    selected: bool,
) -> View<'a> {
    button(content)
        .padding([7, 10])
        .height(32)
        .on_press_maybe(press)
        .style(move |_, status| {
            let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(
                    if primary {
                        p.ink.scale_alpha(if status == button::Status::Disabled {
                            0.35
                        } else {
                            1.
                        })
                    } else if selected || hover {
                        p.selected
                    } else {
                        p.field
                    }
                    .into(),
                ),
                text_color: if primary { p.on_accent } else { p.ink },
                border: Border::default().rounded(16.),
                ..Default::default()
            }
        })
        .into()
}

fn catalog(s: &State, p: Palette, width: f32) -> View<'_> {
    let tools = row![
        toolbar_search(s, p),
        toolbar_button(
            p,
            label(
                if s.plugins.pinned_first {
                    "置顶优先"
                } else {
                    "按名称"
                },
                12
            ),
            Some(msg(PluginMsg::TogglePinnedFirst)),
            false,
            false,
        ),
        toolbar_button(
            p,
            icons::glyph(
                if s.plugins.grid {
                    &icons::GRID
                } else {
                    &icons::LIST
                },
                16.,
                p.ink
            ),
            Some(msg(PluginMsg::ToggleGrid)),
            false,
            true,
        ),
        toolbar_button(
            p,
            row![
                icons::glyph(&icons::DOWNLOAD, 17., p.on_accent),
                label("安装", 13),
            ]
            .align_y(Alignment::Center)
            .spacing(6),
            (!s.streamer().active && s.plugins.loaded).then(|| msg(PluginMsg::ShowImport)),
            true,
            false,
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let query = s.plugins.search.trim().to_lowercase();
    let mut matching: Vec<_> = s
        .plugins
        .catalog
        .iter()
        .filter(|plugin| s.plugins.filter.matches(plugin))
        .filter(|plugin| {
            s.plugins
                .source_filter
                .is_none_or(|source| plugin.source == source)
        })
        .filter(|plugin| {
            if query.is_empty() {
                return true;
            }
            [
                &plugin.manifest.name,
                &plugin.manifest.author,
                &plugin.manifest.description,
                &plugin.manifest.id,
            ]
            .iter()
            .any(|value| value.to_lowercase().contains(&query))
        })
        .collect();
    matching.sort_by(|first, second| first.manifest.name.cmp(&second.manifest.name));
    let columns = if !s.plugins.grid {
        1
    } else if width >= 840. {
        3
    } else {
        2
    };
    let mut cards = Column::new().spacing(10).width(Fill);
    if !s.plugins.loaded {
        cards = cards.push(text("正在读取本地插件目录").size(13).color(p.muted));
    } else if matching.is_empty() {
        cards = cards.push(text("没有符合筛选条件的插件").size(13).color(p.muted));
    } else if s.plugins.pinned_first {
        let (pinned, other): (Vec<_>, Vec<_>) =
            matching.into_iter().partition(|plugin| plugin.pinned);
        if !pinned.is_empty() {
            cards = cards.push(label("已置顶", 13).color(p.muted));
            cards = cards.push(card_grid(s, p, &pinned, columns));
        }
        if !other.is_empty() {
            cards = cards.push(label("其他", 13).color(p.muted));
            cards = cards.push(card_grid(s, p, &other, columns));
        }
    } else {
        cards = cards.push(label("全部插件", 13).color(p.muted));
        cards = cards.push(card_grid(s, p, &matching, columns));
    }
    column![
        tools,
        (!s.plugins.status.is_empty()).then(|| { text(&s.plugins.status).size(12).color(p.muted) }),
        scrollable(cards).height(Fill).direction(thin_scrollbar()),
    ]
    .spacing(12)
    .height(Fill)
    .width(Fill)
    .into()
}

fn card_grid<'a>(
    s: &'a State,
    p: Palette,
    plugins: &[&'a PluginSnapshot],
    columns: usize,
) -> View<'a> {
    let mut grid = Column::new().spacing(7).width(Fill);
    for chunk in plugins.chunks(columns) {
        let mut line = Row::new().spacing(7).width(Fill);
        for plugin in chunk {
            line =
                line.push(container(plugin_card(s, p, plugin, columns == 1)).width(FillPortion(1)));
        }
        for _ in chunk.len()..columns {
            line = line.push(Space::new().width(FillPortion(1)));
        }
        grid = grid.push(line);
    }
    grid.into()
}

fn plugin_card<'a>(s: &'a State, p: Palette, plugin: &'a PluginSnapshot, list: bool) -> View<'a> {
    let id = &plugin.manifest.id;
    let masked = s.streamer().active && plugin.source == PluginSource::Local;
    let display_name = if masked {
        "本地插件 · 已遮罩"
    } else {
        &plugin.manifest.name
    };
    let metadata = if masked {
        "版本与作者已遮罩".into()
    } else {
        format!("v{} · {}", plugin.manifest.version, plugin.manifest.author)
    };
    let description = if masked {
        "插件简介已遮罩"
    } else {
        &plugin.manifest.description
    };
    let tint = if plugin.enabled { p.ink } else { p.muted };
    let symbol = match id.as_str() {
        "word-calc" => label("字", 23).color(tint).into(),
        "quick-snippets" => icons::glyph(&icons::CHAT, 25., tint),
        _ => icons::glyph(&icons::PLUGINS, 27., tint),
    };
    let icon = container(symbol)
        .center_x(42)
        .center_y(42)
        .style(move |_| p.solid(p.elevated, 8.));
    let heading = row![
        icon,
        column![
            label(
                excerpt(display_name, if list { 40 } else { 12 }).into_owned(),
                13
            )
            .color(tint),
            text(excerpt(&metadata, if list { 54 } else { 15 }).into_owned())
                .size(11)
                .color(p.muted),
        ]
        .width(Fill)
        .spacing(2),
        switch(
            p,
            plugin.enabled,
            msg(PluginMsg::SetEnabled(id.clone(), !plugin.enabled))
        ),
    ]
    .align_y(Alignment::Center)
    .spacing(8);
    let controls = row![
        icon_action(
            p,
            &icons::SETTINGS,
            "插件设置",
            (!plugin.manifest.settings_schema.is_empty() && !s.streamer().active)
                .then(|| msg(PluginMsg::ShowSettings(id.clone()))),
            false,
        ),
        icon_action(
            p,
            &icons::PIN,
            if plugin.pinned {
                "取消置顶"
            } else {
                "置顶"
            },
            Some(msg(PluginMsg::SetPinned(id.clone(), !plugin.pinned))),
            plugin.pinned,
        ),
        space::horizontal(),
        icon_action(
            p,
            &icons::CODE,
            "查看源码与检查报告",
            Some(msg(PluginMsg::ShowSource(id.clone()))),
            false,
        ),
        icon_action(
            p,
            &icons::SHIELD,
            "权限详情",
            Some(msg(PluginMsg::ShowPermissions(id.clone()))),
            false,
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    let desc = container(
        text(excerpt(description, if list { 140 } else { 52 }).into_owned())
            .size(12)
            .line_height(1.25)
            .color(tint),
    )
    .height(if list { 23. } else { 44. })
    .width(Fill)
    .clip(true);
    let error = (plugin.error_count > 0).then(|| {
        text(format!("{} 次运行错误", plugin.error_count))
            .size(11)
            .color(p.warning)
    });
    container(column![heading, desc, error, controls].spacing(6))
        .width(Fill)
        .padding(10)
        .style(move |_| p.solid(p.card, 16.))
        .clip(true)
        .into()
}

fn icon_action<'a>(
    p: Palette,
    icon: &svg::Handle,
    caption: &'static str,
    press: Option<Msg>,
    selected: bool,
) -> View<'a> {
    let glyph_color = if selected { p.ink } else { p.muted };
    tooltip(
        button(container(icons::glyph(icon, 17., glyph_color)).center(26))
            .padding(0)
            .on_press_maybe(press)
            .style(move |_, status| p.button(Emphasis::Quiet, status)),
        container(text(caption).size(11))
            .padding([4, 7])
            .style(move |_| p.solid(p.field, 7.)),
        tooltip::Position::FollowCursor,
    )
    .into()
}

fn level_name(level: PluginSecurityLevel) -> &'static str {
    match level {
        PluginSecurityLevel::Maximum => "最高保护 · Maximum",
        PluginSecurityLevel::Standard => "标准保护 · Standard",
        PluginSecurityLevel::Optimal => "最佳兼容 · Optimal",
    }
}

fn level_description(level: PluginSecurityLevel) -> &'static str {
    match level {
        PluginSecurityLevel::Maximum => "默认拒绝敏感能力，要求逐项确认授权。",
        PluginSecurityLevel::Standard => "纯文本本地钩子可直接运行，敏感能力仍要求授权。",
        PluginSecurityLevel::Optimal => "既有插件兼容设置；敏感数据外发仍受硬拦截。",
    }
}

fn engine_settings(s: &State, p: Palette) -> View<'_> {
    let level = s.cfg.settings.plugins.security_level;
    let mut levels = Column::new().spacing(1).width(Fill);
    for candidate in [
        PluginSecurityLevel::Maximum,
        PluginSecurityLevel::Standard,
        PluginSecurityLevel::Optimal,
    ] {
        let current = candidate == level;
        levels = levels.push(
            button(
                row![
                    icons::glyph(&icons::SHIELD, 23., if current { p.ink } else { p.muted }),
                    column![
                        label(level_name(candidate), 14),
                        text(level_description(candidate)).size(12).color(p.muted),
                    ]
                    .spacing(3)
                    .width(Fill),
                    current.then(|| icons::glyph(&icons::CHECK, 20., p.ink)),
                ]
                .align_y(Alignment::Center)
                .spacing(12),
            )
            .on_press_maybe((!current).then(|| msg(PluginMsg::ChooseLevel(candidate))))
            .padding([13, 15])
            .width(Fill)
            .style(move |_, status| {
                let selected =
                    current || matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(if selected { p.selected } else { p.card }.into()),
                    text_color: p.ink,
                    border: Border::default().rounded(4.),
                    ..Default::default()
                }
            }),
        );
    }
    column![
        label("引擎设置", 18),
        label("安全保护级别", 13).color(p.muted),
        container(levels)
            .width(Fill)
            .style(move |_| p.solid(p.card, 13.))
            .clip(true),
        container(column![
            label("敏感数据保护", 14),
            text("所有保护级别均限制外发凭据、验证码、会话信息和私钥，并阻止未经授权的本地网络和客户端文件访问。").size(13).color(p.muted).line_height(1.35),
        ].spacing(7))
        .padding(14)
        .width(Fill)
        .style(move |_| p.solid(p.card, 14.)),
        (!s.plugins.status.is_empty()).then(|| text(&s.plugins.status).size(12).color(p.muted)),
    ]
    .spacing(12)
    .width(Fill)
    .into()
}

fn audit(s: &State, p: Palette) -> View<'_> {
    let masked = s.streamer().active;
    let mut plugin_choices = row![action(
        p,
        "全部插件",
        msg(PluginMsg::AuditPlugin(None)),
        if s.plugins.audit_plugin.is_none() {
            Emphasis::Selected
        } else {
            Emphasis::Quiet
        },
    )]
    .spacing(3);
    for plugin in s.plugins.catalog.iter() {
        let id = plugin.manifest.id.clone();
        let selected = s.plugins.audit_plugin.as_ref() == Some(&id);
        plugin_choices = plugin_choices.push(action(
            p,
            if masked && plugin.source == PluginSource::Local {
                "本地插件".into()
            } else {
                excerpt(&plugin.manifest.name, 14).into_owned()
            },
            msg(PluginMsg::AuditPlugin(Some(id))),
            if selected {
                Emphasis::Selected
            } else {
                Emphasis::Quiet
            },
        ));
    }
    let mut decisions = Row::new().spacing(3);
    for (title, decision) in [
        ("全部状态", None),
        ("放行", Some("allowed")),
        ("拒绝", Some("denied")),
        ("硬拦截", Some("blocked")),
        ("错误", Some("error")),
    ] {
        decisions = decisions.push(action(
            p,
            title,
            msg(PluginMsg::AuditDecision(decision.map(str::to_owned))),
            if s.plugins.audit_decision.as_deref() == decision {
                Emphasis::Selected
            } else {
                Emphasis::Quiet
            },
        ));
    }
    let mut journal = Column::new().width(Fill).spacing(3);
    if !s.plugins.audit_loaded {
        journal = journal.push(text("正在查询本地审计记录").size(13).color(p.muted));
    } else if s.plugins.audit.is_empty() {
        journal = journal.push(text("没有符合筛选条件的审计记录").size(13).color(p.muted));
    }
    for record in s.plugins.audit.iter() {
        let timestamp = chrono::DateTime::from_timestamp(record.timestamp, 0)
            .map(|value| {
                value
                    .with_timezone(&chrono::Local)
                    .format("%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| record.timestamp.to_string());
        let plugin = if masked {
            "•••"
        } else {
            &record.plugin_id
        };
        let target = if masked || exd_privacy::inspect_paste(&record.target_summary).is_some() {
            "目标已遮罩"
        } else {
            &record.target_summary
        };
        let rejected = ["blocked", "denied", "error"]
            .iter()
            .any(|tag| record.decision.starts_with(tag));
        let decision = if record.decision.starts_with("allowed") {
            "已放行"
        } else if record.decision.starts_with("blocked") {
            "已拦截"
        } else if record.decision.starts_with("denied") {
            "已拒绝"
        } else if record.decision.starts_with("error") {
            "错误"
        } else {
            &record.decision
        };
        journal = journal.push(
            container(
                row![
                    text(timestamp).size(11).color(p.muted).width(95),
                    column![
                        label(excerpt(plugin, 18).into_owned(), 12),
                        text(excerpt(&record.action, 35).into_owned())
                            .size(11)
                            .color(p.muted),
                    ]
                    .width(124)
                    .spacing(2),
                    text(excerpt(target, 76).into_owned()).size(12).width(Fill),
                    label(decision, 12)
                        .color(if rejected { p.warning } else { p.muted })
                        .width(63),
                ]
                .align_y(Alignment::Center)
                .spacing(8),
            )
            .width(Fill)
            .padding([9, 10])
            .style(move |_| p.solid(p.card, 7.)),
        );
    }
    column![
        row![
            label("活动审计日志", 18).width(Fill),
            icons::button_icon(
                &icons::UPDATE,
                "刷新",
                msg(PluginMsg::RefreshAudit),
                p,
                false
            ),
        ]
        .align_y(Alignment::Center),
        text("按插件和状态查看本地脱敏记录").size(12).color(p.muted),
        scrollable(plugin_choices).direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(3).scroller_width(3)
        )),
        decisions,
        scrollable(journal).height(Fill).direction(thin_scrollbar()),
    ]
    .spacing(9)
    .height(Fill)
    .width(Fill)
    .into()
}

fn guard_report<'a>(s: &'a State, p: Palette, report: &'a GuardReport) -> View<'a> {
    let (title, tint) = match report.verdict {
        GuardVerdict::Allow => ("允许", p.ink),
        GuardVerdict::Warn => ("警告，请审查", p.ink),
        GuardVerdict::Block => ("拒绝安装", p.warning),
    };
    let mut findings = column![
        row![
            label("PluginGuard 静态检查", 13).width(Fill),
            label(format!("{title} · {}/100", report.score), 13).color(tint),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(7);
    if s.streamer().active {
        findings = findings.push(text("检查细节与源码已遮罩").size(12).color(p.muted));
    } else {
        for item in report.findings.iter().take(24) {
            let elevated = matches!(item.severity, GuardSeverity::High | GuardSeverity::Critical);
            findings = findings.push(
                text(format!(
                    "第 {} 行 · {} · {}",
                    item.line, item.rule, item.detail
                ))
                .size(12)
                .color(if elevated { p.warning } else { p.muted }),
            );
        }
        if report.findings.is_empty() {
            findings = findings.push(text("未命中静态风险规则").size(12).color(p.muted));
        }
        if report.findings.len() > 24 {
            findings = findings.push(
                text(format!(
                    "共 {} 条检查发现，显示前 24 条",
                    report.findings.len()
                ))
                .size(11)
                .color(p.muted),
            );
        }
    }
    container(findings)
        .padding(10)
        .width(Fill)
        .style(move |_| p.solid(p.card, 11.))
        .into()
}

fn source_view<'a>(s: &'a State, p: Palette, source: &'a str) -> View<'a> {
    if s.streamer().active {
        return text("主播模式下源码已遮罩").color(p.muted).size(13).into();
    }
    let pages = source.chars().count().div_ceil(SOURCE_PAGE_CHARS).max(1);
    let page = s.plugins.source_page.min(pages - 1);
    let contents: String = source
        .chars()
        .skip(page * SOURCE_PAGE_CHARS)
        .take(SOURCE_PAGE_CHARS)
        .collect();
    column![
        row![
            label("Lua 源码", 13).width(Fill),
            button(text("‹").size(16))
                .on_press_maybe(
                    (page > 0).then(|| msg(PluginMsg::SourcePage(page.saturating_sub(1))))
                )
                .style(move |_, status| p.button(Emphasis::Quiet, status)),
            text(format!("{}/{}", page + 1, pages))
                .size(11)
                .color(p.muted),
            button(text("›").size(16))
                .on_press_maybe((page + 1 < pages).then(|| msg(PluginMsg::SourcePage(page + 1))))
                .style(move |_, status| p.button(Emphasis::Quiet, status)),
        ]
        .align_y(Alignment::Center)
        .spacing(5),
        container(
            scrollable(text(contents).font(s.faces.mono).size(11).line_height(1.3))
                .direction(thin_scrollbar())
                .height(154),
        )
        .padding(9)
        .width(Fill)
        .style(move |_| p.solid(p.canvas, 8.)),
    ]
    .spacing(6)
    .into()
}

fn grants(s: &State, p: Palette) -> View<'_> {
    let mut body = Column::new().spacing(8);
    let masked = s.streamer().active;
    for (index, grant) in s.plugins.grants.iter().enumerate() {
        let scope_locked = s
            .plugins
            .original_grants
            .get(index)
            .is_some_and(|item| !item.scope.is_empty());
        body = body.push(grant_row(p, index, grant, masked, scope_locked));
    }
    if s.plugins.grants.is_empty() {
        body = body.push(text("未请求敏感宿主权限").size(12).color(p.muted));
    }
    body.into()
}

fn grant_row(
    p: Palette,
    index: usize,
    grant: &PluginGrant,
    masked: bool,
    scope_locked: bool,
) -> View<'_> {
    let mut contents = column![label(grant.permission.title_zh(), 13)].spacing(5);
    match grant.permission {
        Permission::Network => {
            contents = contents.push(
                text(if masked {
                    "域名已遮罩"
                } else if grant.scope.is_empty() {
                    "未声明 HTTPS 域名"
                } else {
                    &grant.scope
                })
                .size(12)
                .color(p.muted),
            );
        }
        Permission::Files => {
            if masked {
                contents = contents.push(text("本地目录已遮罩").size(12).color(p.muted));
            } else if scope_locked {
                contents = contents.push(text(&grant.scope).size(12).color(p.muted));
            } else {
                contents = contents.push(
                    input(
                        "用户授权的绝对目录路径",
                        &grant.scope,
                        move |scope| msg(PluginMsg::ChangeScope(index, scope)),
                    )
                    .size(12),
                );
            }
        }
        _ => {}
    }
    let mut choices = Row::new().spacing(4);
    for choice in [
        PermissionGrant::Deny,
        PermissionGrant::AllowOnce,
        PermissionGrant::AllowAlways,
    ] {
        let available = !masked
            && (choice == PermissionGrant::Deny
                || grant.permission != Permission::Network
                || !grant.scope.is_empty());
        choices = choices.push(
            button(label(choice.label_zh(), 12))
                .padding([7, 10])
                .on_press_maybe(available.then(|| msg(PluginMsg::ChangeGrant(index, choice))))
                .style(move |_, status| {
                    p.button(
                        if choice == grant.grant {
                            Emphasis::Selected
                        } else {
                            Emphasis::Quiet
                        },
                        status,
                    )
                }),
        );
    }
    container(contents.push(choices))
        .width(Fill)
        .padding(10)
        .style(move |_| p.solid(p.card, 10.))
        .into()
}

fn setting_form<'a>(s: &'a State, p: Palette, plugin: &'a PluginSnapshot) -> View<'a> {
    if s.streamer().active {
        return text("主播模式下插件设置内容已遮罩")
            .size(13)
            .color(p.muted)
            .into();
    }
    let mut fields = Column::new().spacing(9);
    for field in &plugin.manifest.settings_schema {
        let key = field.key.clone();
        let value = s
            .plugins
            .settings_draft
            .get(&key)
            .unwrap_or(&field.default_value);
        let header = column![
            label(&field.label, 13),
            (!field.description.is_empty())
                .then(|| text(&field.description).size(12).color(p.muted)),
        ]
        .spacing(3)
        .width(Fill);
        let control: View<'a> = match field.kind {
            SettingFieldKind::Bool => {
                let enabled = value.as_bool().unwrap_or_default();
                row![
                    header,
                    switch(
                        p,
                        enabled,
                        msg(PluginMsg::SettingValue(key, Value::Bool(!enabled)))
                    ),
                ]
                .align_y(Alignment::Center)
                .into()
            }
            SettingFieldKind::Text => column![
                header,
                input("", value.as_str().unwrap_or_default(), move |value| {
                    msg(PluginMsg::SettingValue(key.clone(), Value::String(value)))
                }),
            ]
            .spacing(7)
            .into(),
            SettingFieldKind::Multiline => {
                let editor = s.plugins.multiline.get(&key).map(|content| {
                    text_editor(content)
                        .on_action(move |event| msg(PluginMsg::SettingEdit(key.clone(), event)))
                        .size(13)
                        .height(132)
                        .style(move |theme, status| {
                            let mut style = text_editor::default(theme, status);
                            style.border = Border::default().rounded(8.);
                            style.background = p.field.into();
                            style
                        })
                });
                column![header, editor].spacing(7).into()
            }
        };
        fields = fields.push(
            container(control)
                .width(Fill)
                .padding(12)
                .style(move |_| p.solid(p.card, 12.)),
        );
    }
    fields.into()
}

fn dialog<'a>(s: &'a State, p: Palette, panel: &'a PluginPanel) -> View<'a> {
    let close = msg(PluginMsg::ClosePanel);
    let mut confirm: Option<(&str, Msg, bool)> = None;
    let (title, body): (&str, View<'a>) = match panel {
        PluginPanel::Import => {
            confirm = Some((
                if s.plugins.inspecting {
                    "检查中"
                } else {
                    "检查插件"
                },
                msg(PluginMsg::Inspect),
                !s.plugins.inspecting
                    && !s.plugins.import_path.trim().is_empty()
                    && !s.streamer().active,
            ));
            (
                "安装本地插件",
                column![
                    text("拖入本地 .lua 或 .exdplugin 文件，或输入文件的绝对路径。安装前先运行静态安全检查。")
                        .size(13)
                        .color(p.muted)
                        .line_height(1.35),
                    input("插件文件的绝对路径", &s.plugins.import_path, |path| {
                        msg(PluginMsg::ImportPath(path))
                    })
                    .on_submit(msg(PluginMsg::Inspect)),
                ]
                .spacing(10)
                .into(),
            )
        }
        PluginPanel::Review(_, preview) => {
            let allowed = preview.guard.verdict != GuardVerdict::Block
                && !s.plugins.installing
                && !s.streamer().active;
            confirm = Some((
                if s.plugins.installing {
                    "安装中"
                } else {
                    "确认安装"
                },
                msg(PluginMsg::ConfirmInstall),
                allowed,
            ));
            let details = if s.streamer().active {
                "插件详情已遮罩".into()
            } else {
                format!(
                    "{} · v{} · {}",
                    preview.manifest.name, preview.manifest.version, preview.manifest.author
                )
            };
            (
                "插件安全审查与权限同意",
                column![
                    label(details, 15),
                    (!s.streamer().active)
                        .then(|| text(&preview.manifest.description).size(12).color(p.muted)),
                    guard_report(s, p, &preview.guard),
                    source_view(s, p, &preview.source_code),
                    label("请求的宿主权限", 13),
                    text("敏感权限必须由用户明确授权，拒绝状态下不会开放相关宿主能力。")
                        .size(12)
                        .color(p.muted),
                    grants(s, p),
                ]
                .spacing(9)
                .into(),
            )
        }
        PluginPanel::ConfirmLevel(level) => {
            confirm = Some(("确认降级", msg(PluginMsg::ConfirmLevel), true));
            (
                "降低安全保护级别？",
                column![
                    label(level_name(*level), 16),
                    text("较低保护级别可能允许更多插件行为。请仅为已审查的插件调整此设置。")
                        .size(13)
                        .line_height(1.35),
                    text("敏感数据外发硬拦截、资源上限和客户端文件保护仍生效。")
                        .size(12)
                        .color(p.muted),
                ]
                .spacing(10)
                .into(),
            )
        }
        PluginPanel::Source(id) => {
            let body = if let Some(plugin) = s.plugins.plugin(id) {
                column![
                    label(
                        if s.streamer().active && plugin.source == PluginSource::Local {
                            "插件详情已遮罩"
                        } else {
                            &plugin.manifest.name
                        },
                        15
                    ),
                    guard_report(s, p, &plugin.guard),
                    source_view(s, p, &plugin.source_code),
                ]
                .spacing(9)
                .into()
            } else {
                text("插件不存在").size(13).color(p.muted).into()
            };
            ("源码和检查报告", body)
        }
        PluginPanel::Settings(id) => {
            confirm = Some((
                "保存设置",
                msg(PluginMsg::SaveSettings),
                !s.streamer().active,
            ));
            (
                "插件设置",
                s.plugins.plugin(id).map_or_else(
                    || text("插件不存在").size(13).into(),
                    |plugin| setting_form(s, p, plugin),
                ),
            )
        }
        PluginPanel::Permissions(id) => {
            let body = if let Some(plugin) = s.plugins.plugin(id) {
                column![
                    label(
                        if s.streamer().active && plugin.source == PluginSource::Local {
                            "插件详情已遮罩"
                        } else {
                            &plugin.manifest.name
                        },
                        15
                    ),
                    grants(s, p),
                    text("所有授权仍受敏感数据外发与目标路径限制。")
                        .size(12)
                        .color(p.muted),
                ]
                .spacing(8)
                .into()
            } else {
                text("插件不存在").size(13).into()
            };
            confirm = Some((
                "保存授权",
                msg(PluginMsg::SavePermissions),
                !s.streamer().active && !s.plugins.grants.is_empty(),
            ));
            ("权限详情", body)
        }
    };
    let permit_close = !s.plugins.installing;
    let footer = row![
        button(label("关闭", 13))
            .padding([8, 12])
            .on_press_maybe(permit_close.then_some(close.clone()))
            .style(move |_, status| p.button(Emphasis::Quiet, status)),
        space::horizontal(),
        confirm.map(|(caption, message, enabled)| {
            button(label(caption.to_owned(), 13))
                .padding([8, 13])
                .on_press_maybe(enabled.then_some(message))
                .style(move |_, status| p.button(Emphasis::Primary, status))
        }),
    ]
    .align_y(Alignment::Center);
    let max_body = (s.size.height - 182.).clamp(180., 430.);
    let full = container(
        column![
            label(title.to_owned(), 19),
            container(scrollable(body).direction(thin_scrollbar()).height(Shrink))
                .max_height(max_body),
            (!s.plugins.status.is_empty()).then(|| text(&s.plugins.status).size(12).color(p.muted)),
            footer,
        ]
        .spacing(11),
    )
    .padding(16)
    .width(520)
    .style(move |_| p.solid(p.rail, 16.));
    stack![scrim(close), container(opaque(full)).center(Fill)]
        .width(Fill)
        .height(Fill)
        .into()
}
