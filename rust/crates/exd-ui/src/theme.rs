//! Semantic light and dark colors for MD3 controls.
use exd_core::Appearance;
use iced::{
    Background, Border, Color, Font, Shadow, Theme, Vector,
    border::Radius,
    theme,
    widget::{button, container},
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub canvas: Color,
    pub rail: Color,
    pub card: Color,
    pub field: Color,
    pub elevated: Color,
    pub ink: Color,
    pub muted: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub selected: Color,
    pub incoming: Color,
    pub outgoing: Color,
    pub border: Color,
    pub warning: Color,
    pub code: Color,
    pub radius: f32,
    pub bubble: f32,
}

pub(crate) const MEDIUM: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
pub(crate) const ITALIC: Font = Font {
    style: iced::font::Style::Italic,
    ..Font::DEFAULT
};

fn gray(value: u8) -> Color {
    Color::from_rgb8(value, value, value)
}

impl Palette {
    pub fn new(a: &Appearance) -> Self {
        let radius = if !a.md3 {
            6.
        } else if a.expressive {
            24.
        } else {
            16.
        };
        let bubble = f32::from(a.bubble_radius);
        if a.dark {
            Self {
                canvas: gray(0x20),
                rail: gray(0x2a),
                card: gray(0x35),
                field: gray(0x3d),
                elevated: gray(0x4d),
                ink: gray(0xf2),
                muted: gray(0xa3),
                accent: gray(0xe6),
                on_accent: gray(0x25),
                selected: gray(0x48),
                incoming: gray(0x35),
                outgoing: gray(0x4a),
                border: gray(0x24),
                warning: Color::from_rgb8(0xe5, 0x39, 0x35),
                code: Color::from_rgb8(0xa5, 0xc0, 0xa6),
                radius,
                bubble,
            }
        } else {
            Self {
                canvas: gray(0xf0),
                rail: Color::WHITE,
                card: gray(0xf2),
                field: gray(0xe9),
                elevated: gray(0xe0),
                ink: gray(0x21),
                muted: gray(0x63),
                accent: gray(0x40),
                on_accent: Color::WHITE,
                selected: gray(0xd9),
                incoming: Color::WHITE,
                outgoing: gray(0xe1),
                border: gray(0xdb),
                warning: Color::from_rgb8(0xc6, 0x28, 0x28),
                code: Color::from_rgb8(0x3a, 0x64, 0x45),
                radius,
                bubble,
            }
        }
    }

    pub fn solid(self, color: Color, radius: impl Into<Radius>) -> container::Style {
        container::Style {
            text_color: Some(self.ink),
            background: Some(color.into()),
            border: Border::default().rounded(radius),
            ..Default::default()
        }
    }

    pub fn card_bg(self, hovered: bool) -> Color {
        let fraction = if hovered { 0.10 } else { 0.055 };
        Color::from_rgb(
            self.rail.r + (self.ink.r - self.rail.r) * fraction,
            self.rail.g + (self.ink.g - self.rail.g) * fraction,
            self.rail.b + (self.ink.b - self.rail.b) * fraction,
        )
    }

    pub fn iced(self) -> Theme {
        Theme::custom(
            "exDesktop".to_owned(),
            theme::Palette {
                background: self.canvas,
                text: self.ink,
                primary: self.accent,
                success: self.code,
                warning: self.warning,
                danger: self.warning,
            },
        )
    }

    pub fn surface(self, color: Color, radius: f32) -> container::Style {
        container::Style {
            text_color: Some(self.ink),
            background: Some(Background::Color(color)),
            border: Border {
                radius: radius.into(),
                color: self.border,
                width: 1.,
            },
            ..Default::default()
        }
    }

    pub fn floating(self, opaque: bool) -> container::Style {
        let mut style = self.surface(self.card, self.radius);
        if !opaque {
            style.background = None;
        }
        style.shadow = Shadow {
            color: Color::BLACK.scale_alpha(if opaque { 0.18 } else { 0. }),
            offset: Vector::new(0., 4.),
            blur_radius: 12.,
        };
        style
    }

    pub fn button(self, emphasis: Emphasis, status: button::Status) -> button::Style {
        let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (background, ink) = match emphasis {
            Emphasis::Primary => (
                Some(if hover {
                    self.accent.scale_alpha(0.82)
                } else {
                    self.accent
                }),
                self.on_accent,
            ),
            Emphasis::Selected => (Some(self.selected), self.ink),
            Emphasis::Quiet => (hover.then_some(self.elevated), self.ink),
        };
        button::Style {
            text_color: if status == button::Status::Disabled {
                self.muted
            } else {
                ink
            },
            background: background.map(Background::Color),
            border: Border {
                radius: (self.radius * 0.72).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Emphasis {
    Primary,
    Selected,
    Quiet,
}
