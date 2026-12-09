//! Project shaped editor table geometry into a bounded minimap raster.
use crate::editor::org_commands::TableRowKind;
use std::{ops::Range, sync::Arc};

use super::RasterCanvas;
use crate::editor::{syntax::BlockMetrics, table_layout::TableVisualLayout};
use cosmic_text::{Attrs, Color, Shaping};
use gpui::{Pixels, point, px};
use smallvec::{SmallVec, smallvec};

pub(in crate::editor) struct RasterTable {
    pub(in crate::editor) layout: Arc<TableVisualLayout>,
    pub(in crate::editor) metrics: BlockMetrics,
    pub(in crate::editor) baseline: f32,
    pub(in crate::editor) top_units: f32,
    pub(in crate::editor) height: f32,
    pub(in crate::editor) accent: u32,
    pub(in crate::editor) foreground: u32,
}

impl RasterTable {
    pub(super) fn paint(&self, canvas: &mut RasterCanvas<'_>) {
        let (width, height) = canvas.image.dimensions();
        let line_height = canvas.line_height;
        let top = self.top_units * line_height;
        let scale_y = line_height / self.baseline;
        let scale_x = canvas.font_size / f32::from(self.layout.metrics.font_size);
        let inset = 3.0 * canvas.scale_factor;
        let x = |pos: Pixels| (inset + f32::from(pos) * scale_x).round() as i32;
        let y = |pos: Pixels| (top + f32::from(pos) * scale_y).round() as i32;
        let origin = point(px(0.), px(self.metrics.before));
        if let Some(row) = self.layout.ruled {
            row.rules(
                &self.layout,
                origin,
                px(0.)..px(self.height),
                px(self.metrics.line_height),
                |bounds, ink| {
                    let (color, opacity) = ink.resolve(self.accent, self.foreground);
                    // Hairlines retain at least one physical pixel at every minimap density.
                    let x0 = x(bounds.left());
                    // A subpixel bottom border belongs inside the last row, even at EOF.
                    let y0 = y(bounds.top()).min(y(px(self.height)) - 1);
                    let x1 = x(bounds.right()).max(x0 + 1).min(width as i32);
                    let y1 = y(bounds.bottom()).max(y0 + 1).min(height as i32);
                    let x0 = x0.max(0);
                    let y0 = y0.max(0);
                    if x1 > x0 && y1 > y0 {
                        canvas.fill(
                            x0,
                            y0,
                            (x1 - x0) as u32,
                            (y1 - y0) as u32,
                            Color::rgba(
                                (color >> 16) as u8,
                                (color >> 8) as u8,
                                color as u8,
                                (opacity * 255.).round() as u8,
                            ),
                        );
                    }
                },
            );
            if row.kind == TableRowKind::Separator {
                return;
            }
        }
        let step = self.metrics.line_height * scale_y;
        let text_top = top + self.metrics.before * scale_y;
        // Include the partially visible line on either edge of the raster tile.
        let first = ((-text_top - line_height) / step).floor().max(0.) as usize;
        let end = ((height as f32 + 0.5 - text_top) / step).ceil().max(0.) as usize;
        for (fragment, repeats) in self.layout.painted_fragments() {
            let layout = &fragment.layout;
            let count = if repeats > 1 {
                repeats
            } else {
                layout.wrap_boundaries().len() + 1
            };
            let visible = first..end.min(count);
            if visible.is_empty() || x(fragment.x) >= width as i32 || layout.text.trim().is_empty()
            {
                continue;
            }
            let lines = visual_line_ranges(layout, &layout.text);
            let mut offset = 0;
            let runs: Vec<_> = fragment
                .preview_runs
                .iter()
                .map(|run| {
                    let bytes = offset..offset + run.len;
                    offset = bytes.end;
                    (bytes, run_attrs(run))
                })
                .collect();
            for visual in visible {
                let ranges = &lines[if repeats > 1 { 0 } else { visual }];
                let segments = ranges.iter().flat_map(|range| {
                    let first = runs.partition_point(|(bytes, _)| bytes.end <= range.start);
                    runs[first..]
                        .iter()
                        .take_while(|(bytes, _)| bytes.start < range.end)
                        .map(|(bytes, attrs)| {
                            (
                                &layout.text
                                    [bytes.start.max(range.start)..bytes.end.min(range.end)],
                                attrs.clone(),
                            )
                        })
                });
                canvas
                    .buffer
                    .set_rich_text(segments, &Attrs::new(), Shaping::Advanced, None);
                canvas.draw_buffer(
                    x(fragment.x),
                    y(origin.y + px(visual as f32 * self.metrics.line_height)),
                    Color::rgb(0, 0, 0),
                );
            }
        }
    }
}

fn run_attrs(run: &gpui::TextRun) -> Attrs<'_> {
    let [r, g, b, a] = u32::from(run.color.to_rgb()).to_be_bytes();
    let mut attrs = Attrs::new()
        .family(crate::typography::cosmic_family(&run.font.family))
        .color(Color::rgba(r, g, b, a))
        .weight(super::cosmic_weight(run.font.weight))
        .style(match run.font.style {
            gpui::FontStyle::Normal => cosmic_text::Style::Normal,
            gpui::FontStyle::Italic => cosmic_text::Style::Italic,
            gpui::FontStyle::Oblique => cosmic_text::Style::Oblique,
        });
    if run.underline.is_some() {
        attrs = attrs.underline(cosmic_text::UnderlineStyle::Single);
    }
    if run.strikethrough.is_some() {
        attrs = attrs.strikethrough();
    }
    attrs
}

type LineRanges = SmallVec<[Range<usize>; 1]>;

fn visual_line_ranges(layout: &gpui::WrappedLineLayout, text: &str) -> SmallVec<[LineRanges; 1]> {
    let wraps = layout.wrap_boundaries();
    if wraps.is_empty() {
        return smallvec![smallvec![0..layout.len()]];
    }
    let runs = layout.runs();
    if text.is_ascii()
        || runs
            .iter()
            .flat_map(|r| &r.glyphs)
            .map(|g| g.index)
            .is_sorted()
    {
        let mut start = 0;
        return wraps
            .iter()
            .map(|b| runs[b.run_ix].glyphs[b.glyph_ix].index)
            .chain(std::iter::once(layout.len()))
            .map(|end| {
                let range = start..end;
                start = end;
                smallvec![range]
            })
            .collect();
    }

    // GPUI wraps in visual glyph order. A bidirectional line can therefore contain
    // disjoint byte ranges. Feed its clusters to the minimap shaper in logical order.
    let mut row = 0;
    let mut clusters = Vec::new();
    for (run_ix, run) in runs.iter().enumerate() {
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            if wraps
                .get(row)
                .is_some_and(|b| (b.run_ix, b.glyph_ix) == (run_ix, glyph_ix))
            {
                row += 1;
            }
            clusters.push((glyph.index, row));
        }
    }
    clusters.sort_unstable();
    clusters.dedup_by_key(|(byte, _)| *byte);
    // Leading directional controls may have no glyph. Keep them with their first cluster.
    if let Some((first, _)) = clusters.first_mut() {
        *first = 0;
    }
    let mut lines: SmallVec<[LineRanges; 1]> = smallvec![LineRanges::new(); wraps.len() + 1];
    let ends = clusters
        .iter()
        .map(|(byte, _)| *byte)
        .skip(1)
        .chain(std::iter::once(text.len()));
    for ((start, row), end) in clusters.iter().copied().zip(ends) {
        let ranges = &mut lines[row];
        if let Some(last) = ranges.last_mut()
            && last.end == start
        {
            last.end = end;
        } else {
            ranges.push(start..end);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_bidi_clusters_cover_each_source_byte_once_in_logical_order() {
        // The RTL run straddles the wrap between two Latin runs. Two glyphs
        // sharing a source cluster must still contribute the text only once.
        let text = "abשלוםcd";
        let glyphs = [0, 1, 8, 6, 6, 4, 2, 10, 11]
            .into_iter()
            .map(|index| gpui::ShapedGlyph {
                index,
                id: gpui::GlyphId(0),
                position: Default::default(),
                is_emoji: false,
            })
            .collect();
        let layout = gpui::WrappedLineLayout {
            unwrapped_layout: Arc::new(gpui::LineLayout {
                len: text.len(),
                runs: vec![gpui::ShapedRun {
                    font_id: gpui::FontId(0),
                    glyphs,
                }],
                ..Default::default()
            }),
            wrap_boundaries: smallvec![gpui::WrapBoundary {
                run_ix: 0,
                glyph_ix: 5
            }],
            ..Default::default()
        };
        let lines: Vec<String> = visual_line_ranges(&layout, text)
            .iter()
            .map(|ranges| ranges.iter().map(|r| &text[r.clone()]).collect())
            .collect();
        assert_eq!(lines, ["abום", "שלcd"]);
    }
}
