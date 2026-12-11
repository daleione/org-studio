use gpui::{Div, ScrollHandle, div, prelude::*, px};

pub(in crate::preview) fn scroll_block_row(
    content: Div,
    row_id: usize,
    overflow: bool,
    horizontal_scroll: Option<&ScrollHandle>,
) -> Div {
    let scroller = div()
        .w_full()
        .id(("reading-scroll-row", row_id))
        .when(overflow, |element| {
            element.overflow_x_scroll().restrict_scroll_to_axis()
        })
        .when_some(
            overflow.then_some(horizontal_scroll).flatten(),
            |element, handle| element.track_scroll(handle),
        )
        .when(!overflow, |element| element.overflow_hidden())
        .child(content);
    div()
        .w_full()
        .when(overflow, |row| {
            row.on_scroll(|event, _, cx| {
                let delta = event.delta.pixel_delta(px(16.));
                if delta.x.abs() > delta.y.abs() {
                    cx.stop_propagation();
                }
            })
        })
        .child(scroller)
}
