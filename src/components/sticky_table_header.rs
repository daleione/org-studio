//! A passive copy of the table header, clipped and pushed away by the table's bottom.
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, MouseButton, Pixels, Window, div, point,
    prelude::*, px, size,
};

pub(crate) struct StickyTableHeader {
    element: AnyElement,
    clip: ContentMask<Pixels>,
}

impl StickyTableHeader {
    pub(crate) fn prepare(
        viewport: Bounds<Pixels>,
        columns: std::ops::Range<Pixels>,
        table_bottom: Pixels,
        content: gpui::Div,
        caret: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Self> {
        let width = columns.end - columns.start;
        if viewport.is_empty() || width <= px(0.) || table_bottom <= viewport.top() {
            return None;
        }
        let mut element = div()
            .id("sticky-table-header")
            .debug_selector(|| "sticky-table-header".into())
            .w(width)
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|event, _, cx| {
                if !event.dragging() {
                    cx.stop_propagation();
                }
            })
            .child(content)
            .into_any_element();
        let height = element
            .layout_as_root(
                size(AvailableSpace::Definite(width), AvailableSpace::MaxContent),
                window,
                cx,
            )
            .height;
        if height <= px(0.) || height >= viewport.size.height {
            return None;
        }
        let clip = ContentMask { bounds: viewport };
        let origin = point(columns.start, viewport.top().min(table_bottom - height));
        let visible = Bounds::new(origin, size(width, height)).intersect(&viewport);
        if caret.is_some_and(|caret| visible.intersects(&caret)) {
            return None;
        }
        window.with_content_mask(Some(clip), |window| {
            element.prepaint_at(origin, window, cx);
        });
        Some(Self { element, clip })
    }

    pub(crate) fn paint(&mut self, window: &mut Window, cx: &mut App) {
        window.with_content_mask(Some(self.clip), |window| self.element.paint(window, cx));
    }
}
