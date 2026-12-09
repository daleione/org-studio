//! Decides which source lines this frame paints, and shapes each of them into
//! a paint row plus its background quads, link hits and caret.
use std::collections::HashMap;
use std::ops::Range;

use gpui::TextStyle;

use crate::document::{DocumentFormat, DocumentSnapshot, Selection};
use crate::editor::layout_map::EditorLayoutMap;
use crate::editor::table_layout::TableVisualLayout;
use crate::theme::Theme;

use crate::editor::inline_image::INLINE_IMAGE_VERTICAL_PADDING;

use super::state::InlineImage;
use super::*;

pub(super) const MAX_ANIMATED_PAINT_LINES: u64 = 192;
pub(super) fn animated_paint_lines(
    display_map: &EditorLayoutMap,
    visible_lines: Range<u64>,
    fold_ranges: &[Range<u64>],
) -> Vec<u64> {
    if visible_lines.is_empty() {
        return Vec::new();
    }
    if fold_ranges.is_empty() {
        return visible_source_lines(display_map, visible_lines);
    }

    let mut unchanged = Vec::new();
    let mut animated_segments = Vec::new();
    let mut cursor = visible_lines.start;
    for range in fold_ranges {
        let start = range.start.max(visible_lines.start).min(visible_lines.end);
        let end = range.end.max(visible_lines.start).min(visible_lines.end);
        if cursor < start {
            unchanged.extend(visible_source_lines(display_map, cursor..start));
        }
        if start < end {
            let first = display_map.visible_ordinal_for_line(start);
            let last = display_map.visible_ordinal_for_line(end);
            if first < last {
                animated_segments.push((first, last));
            }
        }
        cursor = cursor.max(end);
    }
    if cursor < visible_lines.end {
        unchanged.extend(visible_source_lines(display_map, cursor..visible_lines.end));
    }

    let animated_count = animated_segments
        .iter()
        .map(|(start, end)| end - start)
        .sum::<u64>();
    if animated_count <= MAX_ANIMATED_PAINT_LINES {
        for (start, end) in animated_segments {
            unchanged.extend(visible_source_ordinals(display_map, start..end));
        }
    } else {
        for sample in 0..MAX_ANIMATED_PAINT_LINES {
            let rank = sample * (animated_count - 1) / (MAX_ANIMATED_PAINT_LINES - 1);
            let mut remaining = rank;
            for &(start, end) in &animated_segments {
                let count = end - start;
                if remaining < count {
                    if let Some(line) =
                        display_map.source_line_for_visible_ordinal(start + remaining)
                    {
                        unchanged.push(line);
                    }
                    break;
                }
                remaining -= count;
            }
        }
    }
    unchanged.sort_unstable();
    unchanged.dedup();
    unchanged
}

pub(super) fn visible_source_lines(display_map: &EditorLayoutMap, lines: Range<u64>) -> Vec<u64> {
    let start = display_map.visible_ordinal_for_line(lines.start);
    let end = display_map.visible_ordinal_for_line(lines.end);
    visible_source_ordinals(display_map, start..end)
}

pub(super) fn visible_source_ordinals(
    display_map: &EditorLayoutMap,
    ordinals: Range<u64>,
) -> Vec<u64> {
    ordinals
        .filter_map(|ordinal| display_map.source_line_for_visible_ordinal(ordinal))
        .collect()
}

pub(super) struct RowShaping<'a> {
    pub(super) highlighter: syntax::EditorRowHighlighter<'a>,
    pub(super) editor: &'a SemanticEditor,
    pub(super) snapshot: &'a DocumentSnapshot,
    pub(super) window: &'a mut Window,
    pub(super) cx: &'a App,
    pub(super) theme: &'a Theme,
    pub(super) style: &'a TextStyle,
    pub(super) font_size: Pixels,
    pub(super) generated: bool,
    pub(super) styles_pending: bool,
    pub(super) style_snapshot: &'a syntax::SparseEditorStyleSnapshot,
    pub(super) document_format: DocumentFormat,
    pub(super) display_options: crate::org_semantic::display::OrgDisplayOptions,
    pub(super) editor_focused: bool,
    pub(super) selection: Selection,
    pub(super) marked: Option<ByteRange>,
    pub(super) scroll_y: f32,
    pub(super) fold_animation_active: bool,
    pub(super) fold_ranges: Arc<[Range<u64>]>,
    pub(super) fold_scale: f32,
    pub(super) text_origin_x: Pixels,
    pub(super) wrap_width: f32,
    pub(super) inline_images: &'a HashMap<u64, InlineImage>,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) next_y: f32,
    pub(super) rows: Vec<PaintRow>,
    pub(super) tag_pill_quads: Vec<PaintQuad>,
    pub(super) swatch_quads: Vec<PaintQuad>,
    pub(super) hover_quads: Vec<PaintQuad>,
    pub(super) selection_quads: Vec<PaintQuad>,
    pub(super) link_hits: Vec<crate::editor::LinkHit>,
    pub(super) caret: Option<PaintedCaret>,
    pub(super) image_resize_handles: Vec<InlineImageResizeHandlePaint>,
}

impl RowShaping<'_> {
    /// Shapes one visible source line into a paint row plus its decorations.
    #[allow(clippy::too_many_lines)]
    pub(super) fn shape_row(&mut self, line_number: u64) {
        if self.editor.display_map.is_hidden(line_number) {
            return;
        }
        let line = LineIndex(line_number);
        let Ok(full_range) = self.snapshot.line_range(line) else {
            return;
        };
        let anchor = self
            .snapshot
            .line_index_at(self.selection.head())
            .ok()
            .filter(|selection_line| *selection_line == line)
            .map(|_| self.selection.head());
        let Some(source_line) = self
            .editor
            .display_map
            .source_line(self.snapshot, line, anchor)
        else {
            return;
        };
        let source_content_range = source_line.source_range;
        let content_range = source_line.visible_range;
        let mut display = source_line.display;
        let folded = self.editor.has_fold_marker(line_number);
        let line_animation_scale = if self
            .fold_ranges
            .iter()
            .any(|range| range.contains(&line_number))
        {
            self.fold_scale
        } else {
            1.0
        };
        let fallback_style;
        let line_style = if self.generated {
            fallback_style = syntax::EditorLineStyle::pending_fallback(source_content_range);
            &fallback_style
        } else if let Some(line_style) = self.style_snapshot.line(line_number) {
            line_style
        } else {
            debug_assert!(self.styles_pending);
            fallback_style = syntax::EditorLineStyle::pending_fallback(source_content_range);
            &fallback_style
        };
        let is_table = line_style.id == syntax::EditorStyleId::Table;
        let table_columns = if is_table {
            self.editor
                .table_geometry_cache
                .borrow_mut()
                .display_columns(
                    self.snapshot,
                    line,
                    self.document_format,
                    self.editor.table_style,
                )
                .filter(|c| {
                    c.format != DocumentFormat::Markdown
                        || !self
                            .editor
                            .source_reveals()
                            .any(|r| r.start <= c.source_range.start && c.source_range.end <= r.end)
                })
        } else {
            None
        };
        let delimiters = table_columns
            .as_ref()
            .filter(|c| c.format == DocumentFormat::Markdown)
            .map(|_| {
                crate::document::table::delimiter_offsets(&display.text, DocumentFormat::Markdown)
                    .into_iter()
                    .map(|d| display.display_to_source(d))
                    .collect::<Vec<_>>()
            });
        let ruled = table_columns.as_ref().and_then(|columns| {
            crate::editor::table_layout::RuledTableRow::for_line(
                self.editor.table_style,
                columns,
                source_content_range,
                &display.text,
            )
        });
        let font = if is_table {
            crate::typography::table_font()
        } else {
            self.style.font()
        };
        let mut metrics = self.editor.display_map.row_metrics(
            line_number,
            line_style.metrics,
            self.editor.typography_scale(),
        );
        let reveal = crate::editor::presentation::local_reveals(
            &display,
            content_range,
            self.editor.source_reveals(),
        );
        let text_inset = editor_block_text_inset(line_style.block.as_ref());
        let row_background_width =
            editor_block_content_width(self.wrap_width, line_style.block.as_ref());
        let row_wrap_width = editor_block_wrap_width(self.wrap_width, line_style.block.as_ref());
        let effective_wrap_width = self
            .editor
            .display_map
            .soft_wrap()
            .then_some(px(row_wrap_width));
        let row_text_origin_x = self.text_origin_x + px(text_inset);
        let display_text = folded_display_text(display.text.clone(), folded);
        let inline_image_source = (!folded)
            .then(|| self.inline_images.get(&line_number).cloned())
            .flatten();
        if let Some(image) = &inline_image_source {
            metrics.before = INLINE_IMAGE_VERTICAL_PADDING;
            metrics.line_height = image.height;
            metrics.after = INLINE_IMAGE_VERTICAL_PADDING;
        }
        let mut text: gpui::SharedString = display_text.into();
        let mut base_run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: gpui::rgb(self.theme.foreground).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut marked_display = local_marked(self.marked, content_range, &display);
        let mut semantic_row = Vec::new();
        let mut objects = Vec::new();
        let runs = if let Some(highlights) = self.editor.generated_highlights.as_ref() {
            highlights.get(line_number as usize).map_or_else(
                || vec![base_run.clone()],
                |highlights| {
                    crate::editor::read_only::highlighted_runs(base_run.clone(), highlights)
                },
            )
        } else {
            semantic_row = self.highlighter.display_spans(
                line_style,
                &display,
                content_range.start,
                ruled.is_some_and(|row| !row.header && !row.separator),
            );
            let caret = anchor
                .filter(|offset| {
                    self.editor_focused
                        && *offset >= content_range.start
                        && *offset <= content_range.end
                })
                .map(|offset| {
                    display.source_to_display((offset.0 - content_range.start.0) as usize)
                });
            syntax::emphasize_inline_delimiters(&mut semantic_row, caret);
            let mut presentation = crate::editor::presentation::present_row(
                self.editor.session.read(self.cx).syntax_path(),
                self.snapshot,
                content_range.start,
                &display,
                line_style,
                self.display_options,
                &self.editor.source_reveals().collect::<Vec<_>>(),
            );
            objects = std::mem::take(&mut presentation.objects);
            let projection = presentation.apply(&mut semantic_row);
            if projection.has_replacements() {
                display = display.then(projection);
                text = folded_display_text(display.text.clone(), folded).into();
                base_run.len = text.len();
                marked_display = local_marked(self.marked, content_range, &display);
            }
            let mut runs = syntax::runs_from_spans(
                &semantic_row,
                base_run,
                line_style,
                marked_display,
                self.theme,
            );
            syntax::apply_swatch_text(&mut runs, &semantic_row, self.theme);
            runs
        };
        let runs: Arc<[TextRun]> =
            crate::typography::cjk_runs(&text, runs, line_style.id.font_role()).into();
        let shaped_font_size = px(f32::from(self.font_size) * metrics.font_scale);
        let table_layout = table_columns.as_ref().and_then(|columns| {
            let column_metrics = self.editor.table_column_metrics(
                self.snapshot,
                columns,
                font.clone(),
                shaped_font_size,
                self.window.text_system(),
                self.display_options,
            );
            TableVisualLayout::shape(
                &text,
                &runs,
                columns,
                &column_metrics,
                self.window.text_system(),
                crate::editor::table_layout::TableLayoutOptions {
                    objects: &objects,
                    line_height: metrics.line_height,
                    delimiters: delimiters.map(|v| {
                        v.into_iter()
                            .map(|d| display.source_to_display(d))
                            .collect()
                    }),
                    ruled,
                    wrap_width: effective_wrap_width,
                    preferred_widths_em: self
                        .editor
                        .preferred_table_widths(columns.source_range.start.0),
                    resized: self.editor.table_resize.layouts.contains(columns),
                    caret: anchor
                        .filter(|_| self.editor_focused && self.selection.is_empty())
                        .map(|offset| {
                            display.source_to_display((offset.0 - content_range.start.0) as usize)
                        }),
                    display_options: self.display_options,
                    reveal: &reveal,
                },
            )
        });
        if let Some(height) = table_layout.as_ref().and_then(|table| table.formula_height) {
            metrics.line_height = f32::from(height);
        }
        if let Some(row) = table_layout.as_ref().and_then(|layout| layout.ruled) {
            row.apply_metrics(&mut metrics);
        }
        let row_text_origin_x = row_text_origin_x
            - if self.editor.display_map.soft_wrap()
                && table_layout
                    .as_ref()
                    .is_some_and(|layout| !layout.column_layout)
            {
                px(self.editor.scroll_x)
            } else {
                px(0.)
            };
        let fence_backticks = markdown_fence_backticks(&text, line_style.block.as_ref());
        let shape_key = shape_key(
            &text,
            &runs,
            shaped_font_size,
            effective_wrap_width,
            fence_backticks.clone(),
        );
        let layout = self
            .editor
            .shape_cache
            .get(&shape_key)
            .cloned()
            .unwrap_or_else(|| {
                self.window
                    .text_system()
                    .shape_text(text, shaped_font_size, &runs, effective_wrap_width, None)
                    .ok()
                    .and_then(|lines| lines.into_iter().next())
                    .map(|mut line| {
                        if let Some(range) = fence_backticks {
                            lower_fence_backticks(&mut line, range, shaped_font_size * 0.30);
                        }
                        Arc::new(line)
                    })
                    .unwrap_or_else(|| Arc::new(WrappedLine::default()))
            });
        let mut formula_layout = (!objects.is_empty() && table_layout.is_none()).then(|| {
            let layout = crate::editor::formulas::shape(
                &layout.text,
                &runs,
                &objects,
                f32::from(shaped_font_size),
                metrics.line_height,
                effective_wrap_width,
                self.window.text_system(),
            );
            metrics.line_height = f32::from(layout.line_height);
            layout
        });
        let visual_rows = if inline_image_source.is_some() {
            1
        } else if let Some(layout) = &formula_layout {
            layout.line_starts.len()
        } else if let Some(table) = &table_layout {
            table.visual_rows
        } else {
            layout.wrap_boundaries().len() + 1
        };
        let number: gpui::SharedString = (line_number + 1).to_string().into();
        let selected = self.selection.range();
        let selected_start = selected.start.0.max(full_range.start.0);
        let selected_end = selected.end.0.min(full_range.end.0);
        let selected_gutter = selected_start < selected_end;
        let active_gutter = anchor.is_some()
            && self.editor_focused
            && (self.selection.is_empty() || selected_gutter);
        let mut gutter_font = self.style.font();
        if active_gutter {
            gutter_font.weight = FontWeight::SEMIBOLD;
        }
        let gutter_run = TextRun {
            len: number.len(),
            font: gutter_font,
            color: gpui::rgb(if active_gutter || selected_gutter {
                self.theme.link
            } else {
                self.theme.foreground_dim
            })
            .into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let gutter_layout = self.window.text_system().shape_line(
            number,
            self.font_size.min(px(metrics.line_height)),
            &[gutter_run],
            None,
        );
        let source_line_number_layout = line_style
            .block
            .as_ref()
            .filter(|block| block.kind.is_source())
            .and_then(|block| {
                block
                    .body_line
                    .map(|body_line| (body_line, editor_block_accent(&block.kind, self.theme)))
            })
            .map(|(body_line, accent)| {
                let number: gpui::SharedString = body_line.to_string().into();
                let run = TextRun {
                    len: number.len(),
                    font: self.style.font(),
                    color: rgba((accent << 8) | 0xd0).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                self.window.text_system().shape_line(
                    number,
                    px(f32::from(self.font_size) * SOURCE_LINE_NUMBER_FONT_SCALE),
                    &[run],
                    None,
                )
            });
        let total_height =
            metrics.before + visual_rows as f32 * metrics.line_height + metrics.after;
        let trailing_height = self.editor.display_map.trailing_height(line_number);
        // A fold transition may paint a sparse sample, so those rows need absolute animated
        // coordinates. Normal editing paints contiguous visible rows and deliberately uses
        // the heights shaped in this frame; after a window-width change that avoids showing
        // one stale-baseline frame followed by a visible correction.
        let block_top_y = if self.fold_animation_active {
            self.editor.animated_line_start_y(line_number)
        } else {
            self.next_y
        };
        // The first visible paragraph can gain or lose a wrap. Use its measured
        // height for this paint as well as for the scroll position committed after it.
        if self.rows.is_empty() && !self.fold_animation_active && self.scroll_y > block_top_y {
            let old_height = self.editor.display_map.line_height_px(line_number);
            let new_height = total_height + trailing_height;
            if (new_height - old_height).abs() > 0.01
                && !self
                    .editor
                    .layout_pins_to_end(f32::from(self.bounds.size.height))
            {
                self.scroll_y = block_top_y
                    + super::scroll::remeasured_row_offset(
                        self.scroll_y - block_top_y,
                        old_height,
                        new_height,
                    );
            }
        }
        let block_top = self.bounds.top() + px(block_top_y - self.scroll_y);
        let origin_y = block_top + px(metrics.before);
        let animated_height = total_height * line_animation_scale;
        let animation_clip_y =
            (line_animation_scale < 0.999).then_some((block_top, block_top + px(animated_height)));
        let inline_image = inline_image_source.as_ref().map(|image| {
            let image_bounds = Bounds::new(
                point(row_text_origin_x, origin_y),
                size(px(image.width), px(image.height)),
            );
            InlineImagePaint {
                image: image.image.clone(),
                bounds: image_bounds,
            }
        });
        if let Some(layout) = &mut formula_layout {
            layout.set_bounds(Bounds::new(point(row_text_origin_x, origin_y), layout.size));
        }
        let hit = HitRow {
            formula_layout: formula_layout.map(Arc::new),
            range: source_line.visible_range,
            line,
            origin_y,
            visible_top: block_top,
            visible_bottom: block_top + px(animated_height),
            text_origin_x: row_text_origin_x,
            line_height: px(metrics.line_height),
            display,
            layout,
            table_layout,
            inline_image_preview: inline_image.is_some(),
        };

        // The grip sits inside the image's bottom-right corner; a fold
        // transition skips it because the row is only partially painted.
        if let (Some(preview), Some(source)) = (inline_image.as_ref(), inline_image_source.as_ref())
            && self.document_format == DocumentFormat::Org
            && line_animation_scale >= 0.999
        {
            self.image_resize_handles
                .push(InlineImageResizeHandlePaint::new(
                    preview.bounds,
                    line_number,
                    source.line_start,
                    self.editor
                        .plots
                        .lines
                        .get(&line_number)
                        .map(|plot| plot.entry.id),
                    self.window,
                ));
        }

        if !semantic_row.is_empty() && inline_image.is_none() && line_animation_scale >= 0.999 {
            push_tag_pill_quads(
                &mut self.tag_pill_quads,
                &hit,
                &semantic_row,
                px(row_wrap_width),
                self.theme,
                self.editor.inline_tag_highlight(),
            );
        }

        // Document-authored hex colors ride in the background layer, below
        // hover, search and selection, so those highlights stay visible.
        if inline_image.is_none() && line_animation_scale >= 0.999 {
            push_swatch_quads(
                &mut self.swatch_quads,
                &hit,
                &semantic_row,
                px(row_wrap_width),
                self.theme,
            );
        }

        // Heading statistics cookie: progress rides on a thin bar under the digits.
        if matches!(line_style.id, syntax::EditorStyleId::Heading(_))
            && !folded
            && inline_image.is_none()
            && line_animation_scale >= 0.999
            && let Some((range, ratio)) =
                crate::org_syntax::cookie::trailing_progress(&hit.layout.text)
        {
            push_cookie_progress_quads(
                &mut self.hover_quads,
                &hit,
                range,
                ratio,
                self.theme,
                self.window,
            );
        }

        for span in &semantic_row {
            if let Some(meta) = &span.link {
                self.link_hits.push(crate::editor::LinkHit {
                    line,
                    display_range: span.bytes.clone(),
                    meta: meta.clone(),
                });
            }
        }
        if let Some(hovered) = self
            .editor
            .hovered_link
            .as_ref()
            .filter(|(hover_line, _)| *hover_line == line)
            .and_then(|(_, range)| {
                self.editor
                    .link_hits
                    .iter()
                    .find(|hit| hit.line == line && hit.display_range == *range)
            })
            && inline_image.is_none()
            && line_animation_scale >= 0.999
        {
            push_link_hover_quad(
                &mut self.hover_quads,
                &hit,
                hovered,
                px(row_wrap_width),
                self.theme,
            );
        }

        let first = self
            .editor
            .search_ranges
            .partition_point(|r| r.end <= full_range.start);
        for range in self.editor.search_ranges[first..]
            .iter()
            .take_while(|r| r.start < full_range.end)
        {
            let start = range
                .start
                .0
                .max(content_range.start.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            let end = range
                .end
                .0
                .min(content_range.end.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            if start < end && inline_image.is_none() {
                push_search_quads(
                    &mut self.selection_quads,
                    &hit,
                    hit.display.source_to_display(start),
                    hit.display.source_to_display(end),
                    px(row_wrap_width),
                    Some(*range) == self.editor.search_current,
                );
            }
        }
        if let Some(range) = self.editor.timestamp_highlight() {
            let start = range
                .start
                .0
                .max(content_range.start.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            let end = range
                .end
                .0
                .min(content_range.end.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            if start < end && inline_image.is_none() {
                RangeHighlight::rounded(rgba((self.theme.date << 8) | 0x22).into()).paint(
                    &mut self.hover_quads,
                    &hit,
                    hit.display.source_to_display(start)..hit.display.source_to_display(end),
                    px(row_wrap_width),
                );
            }
        }
        if let Some(range) = self.editor.todo_highlight() {
            let start = range
                .start
                .0
                .max(content_range.start.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            let end = range
                .end
                .0
                .min(content_range.end.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            if start < end && inline_image.is_none() {
                RangeHighlight::rounded(rgba((self.theme.todo << 8) | 0x22).into()).paint(
                    &mut self.hover_quads,
                    &hit,
                    hit.display.source_to_display(start)..hit.display.source_to_display(end),
                    px(row_wrap_width),
                );
            }
        }
        if let Some(range) = self.editor.inline_background_highlight() {
            let start = range
                .start
                .0
                .max(content_range.start.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            let end = range
                .end
                .0
                .min(content_range.end.0)
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            if start < end && inline_image.is_none() {
                RangeHighlight::rounded(rgba((self.theme.link << 8) | 0x22).into()).paint(
                    &mut self.hover_quads,
                    &hit,
                    hit.display.source_to_display(start)..hit.display.source_to_display(end),
                    px(row_wrap_width),
                );
            }
        }
        if inline_image.is_none() && selected_start < selected_end && line_animation_scale >= 0.999
        {
            let source_local_start = selected_start
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            let source_local_end = selected_end
                .saturating_sub(content_range.start.0)
                .min(content_range.len()) as usize;
            let local_start = hit.display.source_to_display(source_local_start);
            let local_end = hit.display.source_to_display(source_local_end);
            push_selection_quads(
                &mut self.selection_quads,
                &hit,
                local_start,
                local_end,
                selected_end > source_content_range.end.0,
                px(row_wrap_width),
            );
        }

        if anchor.is_some()
            && self.selection.is_empty()
            && self.selection.head() >= content_range.start
            && self.selection.head() <= content_range.end
            && line_animation_scale >= 0.999
        {
            self.caret = if let Some(image) = inline_image.as_ref() {
                Some(PaintedCaret::image_edge(
                    image.bounds,
                    self.selection.head() <= content_range.start,
                    self.theme,
                ))
            } else {
                let source_local = (self.selection.head().0 - content_range.start.0) as usize;
                PaintedCaret::character(
                    &hit,
                    hit.display.source_to_display(source_local),
                    &runs,
                    &font,
                    self.theme,
                    self.window,
                )
            };
        }
        self.rows.push(PaintRow {
            preview_runs: runs,
            hit,
            gutter_layout,
            source_line_number_layout,
            shape_key,
            style_id: line_style.id,
            visual_rows,
            metrics,
            block: line_style.block.clone(),
            active: anchor.is_some(),
            selected: selected_gutter,
            folded,
            background: editor_row_background(
                line_style.id,
                anchor.is_some(),
                Bounds::new(
                    point(row_text_origin_x, block_top),
                    size(px(row_background_width), px(animated_height)),
                ),
                self.theme,
            ),
            animation_clip_y,
            inline_image,
        });
        if !self.fold_animation_active {
            self.next_y += total_height + trailing_height;
        }
    }
}
