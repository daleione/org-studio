//! Shared rounded background painted behind a run of source text.
//!
//! Tag pills, hex-color swatches and hover highlights share the same
//! wrap-aware geometry.

use std::ops::Range;

use gpui::{BorderStyle, Bounds, Corners, Edges, Hsla, PaintQuad, Pixels, point, px, quad, rgba};

use super::HitRow;

/// Geometry and fill of one rounded background behind a source range.
///
/// The glyph color is deliberately not part of this type: an Org tag keeps its
/// semantic face while a hex swatch switches to a contrasting ink. Callers own
/// the text color, and share the shape and fill through this component.
#[derive(Clone, Copy, Debug)]
pub(super) struct RangeHighlight {
    /// Horizontal breathing room added on both sides of the text.
    pad_x: f32,
    /// Corner radius of the range's outermost corners.
    radius: f32,
    fill: Hsla,
}

impl RangeHighlight {
    /// Vertical inset from the line box shared by all highlights.
    const INSET_Y: f32 = 2.0;

    /// The padded background used by tag pills and hover highlights.
    pub(super) fn rounded(fill: Hsla) -> Self {
        Self {
            pad_x: 3.0,
            radius: 5.0,
            fill,
        }
    }

    /// An opaque swatch ends at the literal's caret boundaries so adjacent
    /// punctuation keeps its own background.
    pub(super) fn swatch(fill: Hsla) -> Self {
        Self {
            pad_x: 0.0,
            radius: 3.0,
            fill,
        }
    }

    /// Paints the background behind `range`, sliced per visual row so a wrapped
    /// range keeps one continuous fill. Only the range's outer corners round.
    pub(super) fn paint(
        self,
        quads: &mut Vec<PaintQuad>,
        hit: &HitRow,
        range: Range<usize>,
        wrap_width: Pixels,
    ) {
        if range.is_empty() {
            return;
        }
        if let Some(table) = &hit.table_layout {
            for bounds in table.range_bounds(range, hit.line_height) {
                let top = hit.origin_y + bounds.top() + px(Self::INSET_Y);
                let bottom = hit.origin_y + bounds.bottom() - px(Self::INSET_Y);
                if bottom <= top {
                    continue;
                }
                quads.push(quad(
                    Bounds::from_corners(
                        point(hit.text_origin_x + bounds.left(), top),
                        point(hit.text_origin_x + bounds.right(), bottom),
                    ),
                    Corners::all(px(self.radius)),
                    self.fill,
                    Edges::default(),
                    rgba(0),
                    BorderStyle::default(),
                ));
            }
            return;
        }
        let Some((start_position, end_position)) = hit.positions_for_display_range(range) else {
            return;
        };
        let line_height_px = f32::from(hit.line_height).max(1.0);
        let first_row = (f32::from(start_position.y) / line_height_px).round() as usize;
        let last_row = (f32::from(end_position.y) / line_height_px).round() as usize;
        let pad = px(self.pad_x);
        let inset = px(Self::INSET_Y);
        let radius = px(self.radius);
        let zero = px(0.0);
        let single_row = first_row == last_row;
        for row in first_row..=last_row {
            let left = if row == first_row {
                start_position.x
            } else {
                Pixels::ZERO
            } - pad;
            let right = if row == last_row {
                end_position.x
            } else {
                wrap_width
            } + pad;
            if right <= left {
                continue;
            }
            let top = hit.origin_y + px(row as f32 * line_height_px) + inset;
            let bottom = hit.origin_y + px((row + 1) as f32 * line_height_px) - inset;
            if bottom <= top {
                continue;
            }
            let leading = if row == first_row { radius } else { zero };
            let trailing = if row == last_row { radius } else { zero };
            quads.push(quad(
                Bounds::from_corners(
                    point(hit.text_origin_x + left, top),
                    point(hit.text_origin_x + right, bottom),
                ),
                Corners {
                    top_left: leading,
                    top_right: if single_row { leading } else { zero },
                    bottom_right: trailing,
                    bottom_left: if single_row { trailing } else { zero },
                },
                self.fill,
                Edges::default(),
                rgba(0),
                BorderStyle::default(),
            ));
        }
    }
}
