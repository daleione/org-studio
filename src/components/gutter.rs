use gpui::{Pixels, Window, point, px, rgba};

pub(crate) fn paint_continuations(
    window: &mut Window,
    origin_y: Pixels,
    line_height: Pixels,
    visual_rows: usize,
    stem_x: Pixels,
    tip_x: Pixels,
    active: bool,
) {
    let height = (f32::from(line_height) * 0.64).clamp(8.0, 15.0);
    let stroke = (height * 0.11).clamp(1.2, 1.8) + if active { 0.2 } else { 0.0 };
    let bend_offset = (line_height - px(height)) / 2.0 + px(height * 0.72);
    let last_bend_y = origin_y + line_height * (visual_rows - 1) + bend_offset;
    let head = px(height * 0.24);
    let theme = crate::theme::current_theme();
    let (color, alpha) = if active {
        (theme.link, 0xcc)
    } else {
        (theme.line_number, 0x99)
    };
    crate::document_preview::path(window, rgba((color << 8) | alpha), move || {
        let mut arrow = gpui::PathBuilder::stroke(px(stroke));
        arrow.move_to(point(stem_x, origin_y + line_height - px(1.0)));
        arrow.line_to(point(stem_x, last_bend_y));
        for visual_row in 1..visual_rows {
            let bend_y = origin_y + line_height * visual_row + bend_offset;
            arrow.move_to(point(stem_x, bend_y));
            arrow.line_to(point(tip_x, bend_y));
            arrow.move_to(point(tip_x - head, bend_y - head));
            arrow.line_to(point(tip_x, bend_y));
            arrow.line_to(point(tip_x - head, bend_y + head));
        }
        arrow
    });
}
