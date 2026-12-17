//! Smooth discrete mouse-wheel input. Native pixel scroll gestures pass through.
use iced::{
    Event, Length, Rectangle, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        widget::{Operation, Tree},
    },
    mouse,
};

use crate::{Msg, View, gpu::Renderer};

struct Smooth<'a> {
    inner: View<'a>,
    enabled: bool,
}

pub(crate) fn wrap(view: View<'_>, enabled: bool) -> View<'_> {
    iced::Element::new(Smooth {
        inner: view,
        enabled,
    })
}
impl Widget<Msg, Theme, Renderer> for Smooth<'_> {
    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }
    fn layout(&mut self, tree: &mut Tree, r: &Renderer, l: &layout::Limits) -> layout::Node {
        self.inner
            .as_widget_mut()
            .layout(&mut tree.children[0], r, l)
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        t: &Theme,
        s: &renderer::Style,
        l: Layout<'_>,
        c: mouse::Cursor,
        v: &Rectangle,
    ) {
        self.inner
            .as_widget()
            .draw(&tree.children[0], r, t, s, l, c, v);
    }
    fn operate(&mut self, tree: &mut Tree, l: Layout<'_>, r: &Renderer, op: &mut dyn Operation) {
        self.inner
            .as_widget_mut()
            .operate(&mut tree.children[0], l, r, op);
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        l: Layout<'_>,
        c: mouse::Cursor,
        v: &Rectangle,
        r: &Renderer,
    ) -> mouse::Interaction {
        self.inner
            .as_widget()
            .mouse_interaction(&tree.children[0], l, c, v, r)
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        l: Layout<'a>,
        r: &Renderer,
        v: &Rectangle,
        delta: Vector,
    ) -> Option<overlay::Element<'a, Msg, Theme, Renderer>> {
        self.inner
            .as_widget_mut()
            .overlay(&mut tree.children[0], l, r, v, delta)
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        l: Layout<'_>,
        cursor: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Msg>,
        viewport: &Rectangle,
    ) {
        if self.enabled
            && cursor.is_over(l.bounds())
            && let Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { y, .. },
            }) = event
        {
            shell.publish(Msg::Wheel(*y));
            shell.capture_event();
        } else {
            self.inner.as_widget_mut().update(
                &mut tree.children[0],
                event,
                l,
                cursor,
                r,
                clipboard,
                shell,
                viewport,
            );
        }
    }
}
