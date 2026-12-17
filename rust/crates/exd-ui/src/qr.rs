//! Crisp, quiet-zone aware QR matrices for TDLib device confirmation.
use iced::{
    Color, Length, Rectangle, Size,
    advanced::{Layout, Widget, layout, renderer, widget::Tree},
    mouse,
};
use qrcode::QrCode;

use crate::{Msg, View, gpu::Renderer};

struct Matrix(QrCode);
impl Widget<Msg, iced::Theme, Renderer> for Matrix {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(218.), Length::Fixed(218.))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fixed(218.), Length::Fixed(218.), Size::ZERO))
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                ..Default::default()
            },
            Color::WHITE,
        );
        let dim = self.0.width();
        let scale = (bounds.width.min(bounds.height) / (dim + 8) as f32)
            .floor()
            .max(1.);
        let pad = (bounds.width - scale * dim as f32) * 0.5;
        for y in 0..dim {
            for x in 0..dim {
                if self.0[(x, y)] == qrcode::Color::Dark {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                x: bounds.x + pad + x as f32 * scale,
                                y: bounds.y + pad + y as f32 * scale,
                                width: scale,
                                height: scale,
                            },
                            ..Default::default()
                        },
                        Color::BLACK,
                    );
                }
            }
        }
    }
}
pub(crate) fn view(link: &str) -> View<'static> {
    match QrCode::new(link) {
        Ok(code) => iced::Element::new(Matrix(code)),
        Err(_) => iced::widget::text("二维码过长，请重新请求登录。").into(),
    }
}
