//! Compose text spans, syntax highlighting and actionable link warnings.
use std::ops::Range;

use exd_privacy::{LinkFlag, inspect_entities, inspect_link};
use exd_proto::{FormattedText, TextEntityType};
use iced::{Font, advanced::text::Span, widget::rich_text};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::{
    Msg, View,
    theme::{ITALIC, MEDIUM, Palette},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub url: String,
    pub flags: Vec<LinkFlag>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Open(Link),
    Spoiler,
}

type RichSpan<'a> = Span<'a, Action, Font>;

#[derive(Default, Clone, Copy)]
struct Style {
    bold: bool,
    italic: bool,
    mono: bool,
    spoiler: bool,
}

pub(crate) fn body<'a>(
    id: i64,
    text: &'a FormattedText,
    palette: Palette,
    mono: Font,
    reveal: bool,
) -> View<'a> {
    let mut spans = Vec::new();
    if text.entities.is_empty() {
        markdown(&text.text, palette, mono, reveal, &mut spans);
    } else {
        native(text, palette, mono, reveal, &mut spans);
    }
    let warnings = spans
        .iter()
        .filter_map(|span| match &span.link {
            Some(Action::Open(link)) if !link.flags.is_empty() => Some(&link.flags),
            _ => None,
        })
        .flatten()
        .map(|&flag| warning(flag))
        .collect::<std::collections::BTreeSet<_>>();
    let text =
        rich_text(spans)
            .size(14)
            .line_height(1.34)
            .on_link_click(move |action| match action {
                Action::Open(link) => Msg::InspectLink(link),
                Action::Spoiler => Msg::Reveal(id),
            });
    if warnings.is_empty() {
        text.into()
    } else {
        let notes = iced::widget::container(
            iced::widget::text(warnings.into_iter().collect::<Vec<_>>().join("\n"))
                .size(12)
                .color(palette.warning),
        )
        .padding([8, 10])
        .style(move |_| palette.surface(palette.card, 12.));
        iced::widget::tooltip(text, notes, iced::widget::tooltip::Position::Top)
            .delay(std::time::Duration::from_millis(350))
            .into()
    }
}

fn span<'a>(
    text: &'a str,
    style: Style,
    palette: Palette,
    mono: Font,
    reveal: bool,
) -> RichSpan<'a> {
    let fragment = Span::new(text);
    if style.spoiler && !reveal {
        return Span::new(" ▪▪▪ 显示 ")
            .color(palette.accent)
            .link(Action::Spoiler);
    }
    if style.mono {
        fragment.font(mono).color(palette.code)
    } else if style.bold {
        fragment.font(MEDIUM)
    } else if style.italic && text.is_ascii() {
        fragment.font(ITALIC)
    } else if style.italic {
        // Some native CJK system families only have upright faces. Keep
        // system glyph coverage for emphasized non-Latin spans.
        fragment.color(palette.accent)
    } else {
        fragment
    }
}

fn payload<'a>(
    text: &'a str,
    style: Style,
    palette: Palette,
    mono: Font,
    reveal: bool,
) -> Vec<RichSpan<'a>> {
    if style.mono && !style.spoiler {
        return code(text, palette, mono);
    }
    text.split("||")
        .enumerate()
        .filter(|(_, part)| !part.is_empty())
        .map(|(i, part)| {
            span(
                part,
                Style {
                    spoiler: style.spoiler || i % 2 == 1,
                    ..style
                },
                palette,
                mono,
                reveal,
            )
        })
        .collect()
}

fn code<'a>(text: &'a str, p: Palette, mono: Font) -> Vec<RichSpan<'a>> {
    text.split_inclusive(|c: char| c.is_whitespace() || "()=,:;{}".contains(c))
        .map(|word| {
            let token =
                word.trim_end_matches(|c: char| c.is_whitespace() || "()=,:;{}".contains(c));
            let color = if matches!(
                token,
                "fn" | "let"
                    | "mut"
                    | "impl"
                    | "pub"
                    | "match"
                    | "use"
                    | "async"
                    | "await"
                    | "const"
                    | "function"
                    | "def"
                    | "import"
                    | "in"
                    | "if"
                    | "else"
                    | "return"
                    | "for"
                    | "True"
                    | "False"
                    | "Some"
                    | "None"
            ) {
                p.accent
            } else if token.starts_with('"')
                || token.starts_with('\'')
                || token.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                p.warning
            } else {
                p.code
            };
            Span::new(word).font(mono).color(color)
        })
        .collect()
}

fn link(span: RichSpan<'_>, url: String, flags: Vec<LinkFlag>, p: Palette) -> RichSpan<'_> {
    span.color(if flags.is_empty() {
        p.accent
    } else {
        p.warning
    })
    .underline(true)
    .link(Action::Open(Link { url, flags }))
}

fn markdown<'a>(text: &'a str, p: Palette, mono: Font, reveal: bool, out: &mut Vec<RichSpan<'a>>) {
    if !text.contains(['*', '_', '[', '\u{60}', '\n', '|']) {
        out.push(Span::new(text));
        return;
    }
    let mut style = Style::default();
    let mut href = None;
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::Strong) => style.bold = true,
            Event::End(TagEnd::Strong) => style.bold = false,
            Event::Start(Tag::Emphasis) => style.italic = true,
            Event::End(TagEnd::Emphasis) => style.italic = false,
            Event::Start(Tag::CodeBlock(_)) => style.mono = true,
            Event::End(TagEnd::CodeBlock) => style.mono = false,
            Event::Start(Tag::Link { dest_url, .. }) => href = Some(dest_url.into_string()),
            Event::End(TagEnd::Link) => href = None,
            Event::Code(body) => {
                out.extend(code(&body, p, mono).into_iter().map(|s| s.to_static()))
            }
            Event::Text(body) => {
                for mut fragment in payload(&body, style, p, mono, reveal) {
                    if let Some(url) = &href {
                        fragment = link(fragment, url.clone(), inspect_link(&body, url), p);
                    }
                    out.push(fragment.to_static());
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph) => {
                out.push(Span::new("\n"))
            }
            _ => {}
        }
    }
    if out.last().is_some_and(|s| s.text.as_ref() == "\n") {
        out.pop();
    }
}

fn utf16(text: &str, position: u32) -> Option<usize> {
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if start == position {
            return Some(i);
        }
        start += c.len_utf16() as u32;
        if start > position {
            return None;
        }
    }
    (start == position).then_some(text.len())
}
fn native<'a>(
    text: &'a FormattedText,
    p: Palette,
    mono: Font,
    reveal: bool,
    out: &mut Vec<RichSpan<'a>>,
) {
    let spans: Vec<(Range<usize>, &TextEntityType)> = text
        .entities
        .iter()
        .filter_map(|entity| {
            let lo = utf16(&text.text, entity.offset)?;
            let hi = utf16(&text.text, entity.offset.checked_add(entity.length)?)?;
            (hi > lo).then_some((lo..hi, &entity.kind))
        })
        .collect();
    let mut boundaries = vec![0, text.text.len()];
    boundaries.extend(spans.iter().flat_map(|(r, _)| [r.start, r.end]));
    boundaries.sort_unstable();
    boundaries.dedup();
    let warnings = inspect_entities(text);
    for pair in boundaries.windows(2) {
        let (lo, hi) = (pair[0], pair[1]);
        let mut style = Style::default();
        let mut target = None;
        for (range, kind) in &spans {
            if range.start > lo || range.end < hi {
                continue;
            }
            match kind {
                TextEntityType::Bold => style.bold = true,
                TextEntityType::Italic => style.italic = true,
                TextEntityType::Code | TextEntityType::Pre | TextEntityType::PreCode { .. } => {
                    style.mono = true
                }
                TextEntityType::Spoiler => style.spoiler = true,
                TextEntityType::Url => target = Some((&text.text[range.clone()], range)),
                TextEntityType::TextUrl { url } => target = Some((url.as_str(), range)),
                _ => {}
            }
        }
        for value in payload(&text.text[lo..hi], style, p, mono, reveal) {
            if let Some((url, range)) = target.filter(|_| !style.spoiler || reveal) {
                let flags = warnings
                    .iter()
                    .find(|w| &w.span == range)
                    .map(|w| w.flags.clone())
                    .unwrap_or_default();
                out.push(link(value, url.to_owned(), flags, p));
            } else {
                out.push(value);
            }
        }
    }
}

pub(crate) fn warning(flag: LinkFlag) -> &'static str {
    match flag {
        LinkFlag::MismatchedDomain => "显示的域名与目标域名不同",
        LinkFlag::MismatchedMention => "用户名链接指向其他目标",
        LinkFlag::InternationalizedDomain => "域名包含 IDN / Punycode",
        LinkFlag::MixedScripts => "域名混用了不同文字系统",
        LinkFlag::TelegramLookalike => "域名疑似仿冒 Telegram",
        LinkFlag::Tracking => "链接包含推广或追踪参数",
        LinkFlag::UnsupportedScheme => "链接协议不受支持",
    }
}
