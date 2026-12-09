//! Scroll anchoring helpers shared by prepaint and the frame commit.

use super::*;

use crate::editor::FoldScrollAnchor;

impl FoldScrollAnchor {
    pub(in crate::editor) fn scroll_y(
        self,
        line_y: f32,
        line_height: f32,
        viewport_height: f32,
    ) -> f32 {
        let last_visible_y = (viewport_height - line_height.max(1.0)).max(0.0);
        (line_y - self.viewport_y.clamp(0.0, last_visible_y)).max(0.0)
    }
}

pub(in crate::editor) enum LayoutScrollAnchor {
    Fold(FoldScrollAnchor),
    End,
    Row { line: u64, offset: f32, height: f32 },
}

pub(super) fn remeasured_row_offset(offset: f32, old_height: f32, new_height: f32) -> f32 {
    (offset / old_height.max(1.0)).clamp(0.0, 1.0) * new_height
}

impl SemanticEditor {
    pub(in crate::editor) fn restore_fold_scroll(&mut self, anchor: FoldScrollAnchor) {
        if let Some(viewport) = self.viewport {
            self.position_fold_anchor(anchor, f32::from(viewport.size.height));
        }
    }

    fn position_fold_anchor(&mut self, anchor: FoldScrollAnchor, viewport_height: f32) {
        self.scroll_y = anchor.scroll_y(
            self.animated_line_start_y(anchor.line),
            self.animated_line_height_px(anchor.line),
            viewport_height,
        );
        let text_end = self.animated_line_start_y(self.display_map.line_count());
        self.display_map
            .fit_fold_viewport(self.scroll_y, viewport_height, text_end);
        self.scroll_at_end = false;
    }

    pub(in crate::editor) fn layout_pins_to_end(&self, viewport_height: f32) -> bool {
        // A document that fits is at both ends. Keep the top in place when
        // reflow makes it scrollable for the first time.
        self.scroll_y > 0.0
            && self.fold_animation.is_none()
            && (self.scroll_at_end
                || self.scroll_y + viewport_height + 0.5 >= self.animated_document_height())
    }

    pub(in crate::editor) fn layout_scroll_anchor(
        &self,
        viewport_height: f32,
    ) -> LayoutScrollAnchor {
        if let Some(animation) = &self.fold_animation {
            return LayoutScrollAnchor::Fold(animation.anchor);
        }
        if self.layout_pins_to_end(viewport_height) {
            return LayoutScrollAnchor::End;
        }
        let line = self.animated_line_at_y(self.scroll_y);
        LayoutScrollAnchor::Row {
            line,
            offset: self.scroll_y - self.animated_line_start_y(line),
            height: self.animated_line_height_px(line).max(1.0),
        }
    }

    pub(in crate::editor) fn restore_layout_scroll(
        &mut self,
        anchor: LayoutScrollAnchor,
        viewport_height: f32,
        rows_remeasured: bool,
    ) {
        let max_scroll = (self.animated_document_height() - viewport_height).max(0.0);
        match anchor {
            LayoutScrollAnchor::Fold(anchor) => self.position_fold_anchor(anchor, viewport_height),
            LayoutScrollAnchor::End => {
                self.scroll_y = max_scroll;
                self.scroll_at_end = true;
            }
            LayoutScrollAnchor::Row {
                line,
                offset,
                height,
            } => {
                let offset = if rows_remeasured {
                    remeasured_row_offset(offset, height, self.animated_line_height_px(line))
                } else {
                    offset
                };
                self.scroll_y = (self.animated_line_start_y(line) + offset).clamp(0.0, max_scroll);
                self.scroll_at_end = false;
            }
        }
    }
}

/// Publishes this frame's measurements: hit rows, shaped lines, scroll
/// anchoring and caret/search reveal.
#[cfg(feature = "benchmarks")]
type FrameAction = crate::editor::FrameBenchmarkAction;
#[cfg(not(feature = "benchmarks"))]
type FrameAction = ();

pub(super) fn publish_frame(
    host: &gpui::Entity<SemanticEditor>,
    bounds: Bounds<Pixels>,
    state: &mut PrepaintState,
    cx: &mut App,
) -> Option<FrameAction> {
    let hits = state
        .rows
        .iter()
        .map(|row| row.hit.clone())
        .collect::<std::sync::Arc<[HitRow]>>();
    let source_run_button_hits = state
        .source_run_buttons
        .iter()
        .map(|button| button.hit)
        .collect::<std::sync::Arc<[_]>>();
    let image_resize_handles = state
        .image_resize_handles
        .iter()
        .flat_map(|handle| {
            let make = |bounds, axis| crate::editor::InlineImageResizeHandle {
                bounds,
                axis,
                plot: handle.plot,
                line: handle.line,
                line_start: handle.line_start,
                width: f32::from(handle.image_bounds.size.width),
                height: f32::from(handle.image_bounds.size.height),
            };
            std::iter::once(make(
                handle.interaction_bounds,
                crate::plot::PlotResizeAxis::Both,
            ))
            .chain(
                handle
                    .edges
                    .iter()
                    .map(move |(axis, bounds, _)| make(*bounds, *axis)),
            )
        })
        .collect::<std::sync::Arc<[_]>>();
    let shaped = state
        .rows
        .iter()
        .map(|row| (row.shape_key.clone(), row.hit.layout.clone()))
        .collect::<Vec<_>>();
    #[cfg(feature = "benchmarks")]
    let elapsed = state.started_at.elapsed();
    let measured_rows = state
        .rows
        .iter()
        .map(|row| {
            // Parallel cell wraps are not contiguous slices of a source line.
            let wrap_starts = (1..if row.hit.table_layout.is_some() {
                1
            } else {
                row.visual_rows
            })
                .map(|visual_row| {
                    if let Some(layout) = &row.hit.formula_layout {
                        return row
                            .hit
                            .display
                            .display_to_source(layout.line_starts[visual_row]);
                    }
                    let display = row
                        .hit
                        .layout
                        .index_for_position(
                            point(px(0.0), px(visual_row as f32 * row.metrics.line_height)),
                            px(row.metrics.line_height),
                        )
                        .unwrap_or_else(|index| index);
                    row.hit.display.display_to_source(display)
                })
                .collect::<Vec<_>>();
            (row.hit.line.0, row.visual_rows, row.metrics, wrap_starts)
        })
        .collect::<Vec<_>>();

    host.update(cx, |editor, cx| {
        let viewport_changed = editor.viewport != Some(bounds);
        if viewport_changed {
            editor.dismiss_table_actions(cx);
            if !editor.table_resize_is_dragging() {
                editor.clear_table_resize_hover(cx);
            }
        }
        editor.viewport = Some(bounds);
        editor.minimap.bounds =
            (editor.minimap.visible && editor.minimap.reveal >= 1.0).then_some(Bounds::new(
                point(bounds.right() - px(editor.minimap.width), bounds.top()),
                size(px(editor.minimap.width), bounds.size.height),
            ));
        editor.hit_rows = hits;
        editor.publish_fold_peek_hits(std::mem::take(&mut state.peek_hits), cx);
        editor.link_hits = std::sync::Arc::from(std::mem::take(&mut state.link_hits));
        editor.source_run_buttons = source_run_button_hits;
        editor.inline_image_handles = image_resize_handles;
        editor.source_copy.buttons = state
            .source_copy_buttons
            .iter()
            .map(|button| button.hit)
            .collect();
        editor.scroll_x = editor.scroll_x.min(editor.max_horizontal_scroll());
        if editor.shape_cache.len() + shaped.len() > 512 {
            editor.shape_cache.clear();
        }
        editor.shape_cache.extend(shaped);
        let viewport_height = f32::from(bounds.size.height);
        let anchor = editor.layout_scroll_anchor(viewport_height);
        let layout_changed =
            measured_rows
                .into_iter()
                .fold(false, |changed, (line, rows, metrics, wrap_starts)| {
                    let height_changed = editor.display_map.update_line_layout(
                        line,
                        rows,
                        metrics.line_height,
                        metrics.before,
                        metrics.after,
                    );
                    let wraps_changed = editor
                        .display_map
                        .update_line_wrap_starts(line, &wrap_starts);
                    height_changed || wraps_changed || changed
                });
        if layout_changed {
            editor.minimap.note_layout_changed();
        }
        let previous_scroll_y = editor.scroll_y;
        editor.restore_layout_scroll(anchor, viewport_height, layout_changed);
        let scroll_settled = (editor.scroll_y - previous_scroll_y).abs() > 0.5;
        let snapshot = editor.snapshot(cx);
        let pending_reveal = editor.pending_reveal_caret;
        if pending_reveal {
            let caret_line = snapshot.line_index_at(editor.selection.head()).ok();
            let has_exact_row = caret_line.is_some_and(|caret_line| {
                editor.hit_rows.iter().any(|row| {
                    row.line == caret_line
                        && editor.selection.head() >= row.range.start
                        && editor.selection.head() <= row.range.end
                })
            });
            editor.pending_reveal_caret = !has_exact_row;
            editor.reveal_caret(&snapshot);
        }
        let search_revealed = editor.reveal_pending_search(&snapshot);
        let final_anchor_line = editor.animated_line_at_y(editor.scroll_y);
        editor.layout_anchor = snapshot
            .line_content_range(LineIndex(final_anchor_line))
            .ok()
            .map(|range| {
                crate::document::RevisionRange::new(
                    snapshot.revision(),
                    ByteRange::new(range.start.0, range.start.0),
                )
            });
        if viewport_changed || layout_changed || scroll_settled || pending_reveal || search_revealed
        {
            cx.notify();
        }
        #[cfg(feature = "benchmarks")]
        return Some(editor.record_frame_benchmark(elapsed, cx));
        #[cfg(not(feature = "benchmarks"))]
        None::<()>
    })
}
