//! Geometry and ink shared by the editor and the read-only document surface.
use gpui::{BorderStyle, Bounds, Corners, Edges, PaintQuad, Pixels, point, px, quad, rgba};

pub(crate) const BLOCK_RADIUS: f32 = 7.0;
pub(crate) const SOURCE_GUTTER_INSET: f32 = 1.0;
pub(crate) const SOURCE_GUTTER_WIDTH: f32 = 24.0;
pub(crate) const SOURCE_TEXT_PADDING: f32 = 4.0;
pub(crate) const SOURCE_LINE_NUMBER_FONT_SCALE: f32 = 0.70;

pub(crate) fn number_ink(accent: u32) -> gpui::Rgba {
    rgba((accent << 8) | 0xd0)
}

pub(crate) fn block_frame(
    bounds: Bounds<Pixels>,
    accent: u32,
    open: bool,
    close: bool,
    active: bool,
) -> PaintQuad {
    let radius = px(BLOCK_RADIUS);
    let zero = px(0.);
    let border = px(1.);
    quad(
        bounds,
        Corners {
            top_left: if open { radius } else { zero },
            top_right: if open { radius } else { zero },
            bottom_left: if close { radius } else { zero },
            bottom_right: if close { radius } else { zero },
        },
        rgba((accent << 8) | if active { 0x11 } else { 0x0c }),
        Edges {
            top: if open { border } else { zero },
            right: border,
            bottom: if close { border } else { zero },
            left: border,
        },
        rgba((accent << 8) | if active { 0x57 } else { 0x2e }),
        BorderStyle::default(),
    )
}

pub(crate) fn gutter_frame(
    bounds: Bounds<Pixels>,
    accent: u32,
    open: bool,
    close: bool,
) -> Option<PaintQuad> {
    let left = bounds.left() + px(SOURCE_GUTTER_INSET);
    let right = left + px(SOURCE_GUTTER_WIDTH);
    let top = bounds.top() + px(if open { SOURCE_GUTTER_INSET } else { 0. });
    let bottom = bounds.bottom() - px(if close { SOURCE_GUTTER_INSET } else { 0. });
    if right >= bounds.right() || bottom <= top {
        return None;
    }
    let radius = px(BLOCK_RADIUS - SOURCE_GUTTER_INSET);
    Some(quad(
        Bounds::from_corners(point(left, top), point(right, bottom)),
        Corners {
            top_left: if open { radius } else { px(0.) },
            bottom_left: if close { radius } else { px(0.) },
            ..Default::default()
        },
        rgba((accent << 8) | 0x06),
        Edges {
            right: px(1.),
            ..Default::default()
        },
        rgba((accent << 8) | 0x24),
        BorderStyle::default(),
    ))
}

pub(crate) fn paint_copy_symbol(
    window: &mut gpui::Window,
    center: gpui::Point<Pixels>,
    color: u32,
) {
    use gpui::{rgb, size};
    // A transparent 14 px copy symbol; the rear sheet stops at the front
    // sheet instead of painting an opaque patch over the code background.
    let origin = center - point(px(7.), px(7.));
    let mut rear = gpui::PathBuilder::stroke(px(1.2));
    for (index, (x, y)) in [(4., 10.), (1., 10.), (1., 1.), (10., 1.), (10., 4.)]
        .into_iter()
        .enumerate()
    {
        let p = origin + point(px(x), px(y));
        if index == 0 {
            rear.move_to(p);
        } else {
            rear.line_to(p);
        }
    }
    if let Ok(path) = rear.build() {
        window.paint_path(path, rgb(color));
    }
    window.paint_quad(quad(
        Bounds::new(origin + point(px(4.), px(4.)), size(px(9.), px(9.))),
        Corners::all(px(1.5)),
        gpui::transparent_black(),
        Edges::all(px(1.2)),
        rgb(color),
        gpui::BorderStyle::default(),
    ));
}
