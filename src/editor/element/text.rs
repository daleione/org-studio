//! Text and caret shaping, cache keys, and folded/marked display text.

use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use gpui::{Bounds, Font, Pixels, TextRun, Window, WrappedLine, point, px, size};
use unicode_segmentation::UnicodeSegmentation;

use crate::document::ByteRange;
use crate::editor::{HitRow, syntax};
use crate::theme::Theme;

use super::state::{CaretText, PaintedCaret};

// Keep source bytes and all horizontal/caret geometry intact. Only the glyphs
// of a Markdown backtick boundary receive an optical vertical adjustment.
pub(super) fn markdown_fence_backticks(
    text: &str,
    block: Option<&syntax::EditorBlockDecoration>,
) -> Option<Range<usize>> {
    let block = block?;
    if block.kind != syntax::EditorBlockKind::MarkdownFence
        || block.edge == syntax::EditorBlockEdge::Body
    {
        return None;
    }
    let trimmed = text.trim_start();
    let start = text.len() - trimmed.len();
    let count = trimmed.bytes().take_while(|byte| *byte == b'`').count();
    (count >= 3).then_some(start..start + count)
}

pub(super) fn lower_fence_backticks(line: &mut WrappedLine, range: Range<usize>, offset: Pixels) {
    let source = &line.unwrapped_layout;
    let mut runs = source.runs.clone();
    for run in &mut runs {
        crate::typography::edit_glyphs(&mut run.glyphs, |glyphs| {
            for glyph in glyphs {
                if range.contains(&glyph.index) {
                    glyph.position.y += offset;
                }
            }
        });
    }
    let layout = gpui::WrappedLineLayout {
        unwrapped_layout: Arc::new(gpui::LineLayout {
            font_size: source.font_size,
            width: source.width,
            ascent: source.ascent,
            descent: source.descent,
            runs,
            len: source.len,
        }),
        wrap_boundaries: line.wrap_boundaries.clone(),
        wrap_width: line.wrap_width,
    };
    *std::ops::DerefMut::deref_mut(line) = Arc::new(layout);
}

/// The complete inputs to shaping and its optional fence-glyph adjustment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::editor) struct ShapeKey {
    text: gpui::SharedString,
    runs: Arc<[TextRun]>,
    font_size_bits: u32,
    wrap_width_bits: Option<u32>,
    fence_backticks: Option<Range<usize>>,
}

impl Hash for ShapeKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // TextRun supports equality but not Hash. Hash the geometry and run
        // count; full equality also checks every font and paint attribute.
        (
            &self.text,
            self.font_size_bits,
            self.wrap_width_bits,
            &self.fence_backticks,
            self.runs.len(),
        )
            .hash(state);
    }
}

pub(super) fn shape_key(
    text: &gpui::SharedString,
    runs: &Arc<[TextRun]>,
    font_size: Pixels,
    wrap_width: Option<Pixels>,
    fence_backticks: Option<Range<usize>>,
) -> ShapeKey {
    ShapeKey {
        text: text.clone(),
        runs: runs.clone(),
        font_size_bits: f32::from(font_size).to_bits(),
        wrap_width_bits: wrap_width.map(|width| f32::from(width).to_bits()),
        fence_backticks,
    }
}

pub(super) fn local_marked(
    marked: Option<ByteRange>,
    line: ByteRange,
    display: &crate::editor::layout_map::DisplayLineText,
) -> Option<std::ops::Range<usize>> {
    let marked = marked?;
    let start = marked.start.0.max(line.start.0);
    let end = marked.end.0.min(line.end.0);
    if start >= end {
        return None;
    }
    Some(
        display.source_to_display((start - line.start.0) as usize)
            ..display.source_to_display((end - line.start.0) as usize),
    )
}

pub(super) fn folded_display_text(mut text: String, reserve_marker: bool) -> String {
    if reserve_marker {
        text.push_str(crate::editor::folding::FOLD_MARKER);
    }
    text
}

impl PaintedCaret {
    pub(super) fn character(
        row: &HitRow,
        index: usize,
        runs: &[TextRun],
        font: &Font,
        theme: &Theme,
        window: &mut Window,
    ) -> Option<Self> {
        let target = row.text_position(index, runs)?;
        let suffix = target.line.text.get(target.index..)?;
        let end = target.index + suffix.graphemes(true).next().map_or(0, str::len);
        let source = &target.line.unwrapped_layout;
        let advance = source.x_for_index(end) - source.x_for_index(target.index);
        let width = if advance > px(0.) {
            advance
        } else {
            // Empty lines have no style runs; their virtual cell still uses
            // the row's base font, including the independent table font.
            let space = TextRun {
                len: 1,
                font: font.clone(),
                ..Default::default()
            };
            window
                .text_system()
                .shape_line(" ".into(), source.font_size, &[space], None)
                .width()
        }
        .max(px(1.));
        let hidden_markup = row
            .table_layout
            .as_ref()
            .is_some_and(|table| table.hides_glyph_at(index));
        let text = (!suffix.is_empty() && !hidden_markup).then(|| {
            let runs = target
                .runs
                .iter()
                .map(|run| TextRun {
                    color: if index >= row.display.text.len() && run.color.a == 0. {
                        run.color
                    } else {
                        gpui::rgb(theme.caret_foreground).into()
                    },
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                    ..run.clone()
                })
                .collect::<Vec<_>>();
            let mut line = window.text_system().shape_line(
                target.line.text.clone(),
                source.font_size,
                &runs,
                None,
            );
            // Recolor the original layout under the caret mask. Keeping the
            // entire layout preserves ligatures, fallback fonts, glyph offsets
            // and compressed table rules without synthesizing partial glyph layouts.
            *line = source.clone();
            CaretText {
                line: Box::new(line),
                origin: point(row.text_origin_x, row.origin_y) + target.origin,
                line_height: row.line_height,
            }
        });
        Some(Self::new(
            Bounds::new(
                point(row.text_origin_x, row.origin_y) + target.position,
                size(width, row.line_height),
            ),
            theme,
            text,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{DocumentSession, LineIndex},
        editor::SemanticEditor,
    };
    use gpui::AppContext;

    #[gpui::test]
    fn heading_marker_steps_in_both_directions_without_rewrapping(cx: &mut gpui::TestAppContext) {
        cx.update(crate::editor::init);
        for (name, mark) in [("steps.org", "*"), ("steps.md", "#")] {
            let source = format!(
                "{mark} {}\nDetails\n{mark} Other\nBody",
                "A long heading ".repeat(8).trim_end()
            );
            let session =
                cx.new(|_| DocumentSession::from_utf8(name.into(), source.into_bytes()).unwrap());
            let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
            view.simulate_resize(gpui::size(px(420.), px(700.)));
            view.run_until_parked();

            for expanding in [false, true] {
                view.simulate_keystrokes("tab");
                let mut wraps = None;
                for (step, progress) in [0., 0.33, 0.67, 1.].into_iter().enumerate() {
                    editor.update(view, |editor, _| {
                        editor.fold_animation.as_mut().unwrap().progress = progress;
                    });
                    view.update(|window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                        let editor = editor.read(cx);
                        let row = &editor.hit_rows[0];
                        assert_eq!(row.line, LineIndex(0));
                        let (shaped, _) = editor
                            .shape_cache
                            .iter()
                            .find(|(_, layout)| Arc::ptr_eq(layout, &row.layout))
                            .unwrap();
                        assert!(row.layout.text.ends_with("..."));
                        let text_bytes = row.display.text.len();
                        let dot_count = if expanding { 3 - step } else { step };
                        let mut offset = 0;
                        let ink = crate::theme::current_theme();
                        let expected_color =
                            syntax::EditorStyleId::Heading(1).base_color(ink).unwrap();
                        for run in shaped.runs.iter() {
                            for byte in offset.max(text_bytes)..offset + run.len {
                                let expected = if byte - text_bytes < dot_count {
                                    gpui::rgb(expected_color).into()
                                } else {
                                    gpui::transparent_black()
                                };
                                assert_eq!(
                                    run.color, expected,
                                    "{name} expanding={expanding} step={step}"
                                );
                            }
                            offset += run.len;
                        }
                        assert_eq!(offset, text_bytes + 3);
                        let positions = (0..=3)
                            .map(|dot| row.position_for_display_index(text_bytes + dot).unwrap())
                            .collect::<Vec<_>>();
                        assert!(!row.layout.wrap_boundaries().is_empty());
                        assert_eq!(wraps.get_or_insert_with(|| positions.clone()), &positions);
                    });
                }
                editor.update(view, |editor, cx| {
                    editor.finish_fold_animation();
                    cx.notify();
                });
                view.run_until_parked();
                editor.read_with(view, |editor, _| {
                    assert_eq!(editor.hit_rows[0].layout.text.ends_with("..."), !expanding);
                });
            }
        }
    }
}
