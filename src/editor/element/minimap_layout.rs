//! Background minimap layout preparation: request construction and the
//! off-thread pass that shapes the full document for the minimap.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Pixels, TextRun, point, px};

use crate::document::{ByteOffset, LineIndex, TextSnapshot};
use crate::editor::{SemanticEditor, layout_map::EditorLayoutMap, syntax};

use super::blocks::editor_block_wrap_width;
use super::text::folded_display_text;
use crate::editor::inline_image::{
    INLINE_IMAGE_VERTICAL_PADDING, image_sizing, resolved_image_size,
};
use crate::editor::table_layout::ReadOnlyTableShaper;

pub(super) struct MinimapLayoutPreparationRequest {
    pub(super) key: crate::editor::minimap::PreparedLayoutKey,
    pub(super) epoch: u64,
    pub(super) cancellation_epoch: Arc<std::sync::atomic::AtomicU64>,
    pub(super) layout: EditorLayoutMap,
    pub(super) snapshot: crate::document::DocumentSnapshot,
    pub(super) syntax_service: Arc<syntax::EditorSyntaxService>,
    pub(super) text_system: Arc<gpui::TextSystem>,
    pub(super) font: gpui::Font,
    pub(super) font_size: Pixels,
    pub(super) theme: crate::theme::Theme,
    table_layouts: crate::editor::table_resize::ResizedTableLayouts,
    table_cache: Arc<std::sync::Mutex<crate::editor::table_layout::TableGeometryCache>>,
}

pub(super) fn prepare_minimap_layout_request(
    editor: &SemanticEditor,
    path: &std::path::Path,
    snapshot: &crate::document::DocumentSnapshot,
    wrap_width: f32,
    font: gpui::Font,
    font_size: Pixels,
    text_system: Arc<gpui::TextSystem>,
) -> Option<MinimapLayoutPreparationRequest> {
    if !editor.minimap.visible && !editor.layout_reflow_pending
        || editor.fold_animation.is_some()
        || editor.table_resize_is_dragging()
    {
        return None;
    }
    let mut inline_image_overrides = editor
        .inline_image_preview_overrides
        .iter()
        .map(|(&line_start, &enabled)| (line_start, enabled))
        .collect::<Vec<_>>();
    inline_image_overrides.sort_unstable_by_key(|entry| entry.0);
    let key = crate::editor::minimap::PreparedLayoutKey {
        source_reveals: editor.source_reveals().collect::<Vec<_>>().into(),
        display_options: editor.display_options(path, snapshot),
        revision: snapshot.revision(),
        path: path.to_path_buf(),
        line_count: snapshot.len_lines(),
        wrap_width_bits: wrap_width.to_bits(),
        base_line_height_bits: editor.display_map.base_line_height().to_bits(),
        soft_wrap: editor.display_map.soft_wrap(),
        font: font.clone(),
        font_size_bits: f32::from(font_size).to_bits(),
        content_scale_bits: editor.typography_scale().to_bits(),
        inline_images: editor.inline_image_previews,
        inline_image_overrides: inline_image_overrides.into(),
        inline_image_resource_generation: editor.inline_image_cache.borrow().resource_generation,
        table_style: editor.table_style,
        table_layout_revision: editor.table_resize.revision,
    };
    let epoch = editor.minimap.reserve_layout_preparation(key.clone())?;
    let mut layout = editor.display_map.clone();
    layout.configure(snapshot.len_lines(), wrap_width);
    Some(MinimapLayoutPreparationRequest {
        key,
        epoch,
        cancellation_epoch: editor.minimap.layout_preparation_epoch(),
        layout,
        snapshot: snapshot.clone(),
        syntax_service: editor.syntax_service.clone(),
        text_system,
        font,
        font_size,
        theme: *crate::theme::current_theme(),
        table_layouts: editor.table_resize.layouts.clone(),
        table_cache: editor.minimap.table_cache.clone(),
    })
}

pub(super) fn schedule_minimap_layout_preparation(
    editor: gpui::Entity<SemanticEditor>,
    request: MinimapLayoutPreparationRequest,
    cx: &mut App,
) {
    const YIELD_LINE_INTERVAL: u64 = 128;

    let key = request.key.clone();
    let epoch = request.epoch;
    let cancellation_epoch = request.cancellation_epoch.clone();
    let scheduler = cx.background_executor().clone();
    let background = cx.background_executor().spawn(async move {
        let started_at = std::time::Instant::now();
        let text_system = gpui::WindowTextSystem::new(request.text_system.clone());
        let mut layout = request.layout;
        let line_count = request.snapshot.len_lines();
        if line_count > 0 {
            let last = [line_count - 1];
            let tail = syntax::SparseEditorStyleSnapshot::query_lines(
                &request.key.path,
                &request.snapshot,
                &last,
                &request.syntax_service,
            );
            if tail.pending {
                // A visible-line request may already own the builder token. It also observes the
                // furthest requested line, so completing it here is safe and guarantees this
                // supposedly complete geometry never falls back to plain-line metrics.
                request
                    .syntax_service
                    .build_focused(&request.key.path, &request.snapshot);
            }
        }

        let base_run_color = gpui::rgb(request.theme.foreground).into();
        let content_scale = f32::from_bits(request.key.content_scale_bits);
        let overrides = request
            .key
            .inline_image_overrides
            .iter()
            .copied()
            .collect::<std::collections::HashMap<_, _>>();
        let highlighter = request
            .syntax_service
            .row_highlighter(&request.key.path, &request.snapshot);
        for chunk_start in (0..line_count).step_by(YIELD_LINE_INTERVAL as usize) {
            if chunk_start != 0 {
                scheduler.timer(Duration::ZERO).await;
            }
            if cancellation_epoch.load(std::sync::atomic::Ordering::Acquire) != epoch {
                return None;
            }
            let chunk_end = (chunk_start + YIELD_LINE_INTERVAL).min(line_count);
            let source_lines = layout
                .visible_lines(chunk_start..chunk_end)
                .collect::<Vec<_>>();
            let mut style_query = syntax::SparseEditorStyleSnapshot::query_lines(
                &request.key.path,
                &request.snapshot,
                &source_lines,
                &request.syntax_service,
            );
            if style_query.pending {
                request
                    .syntax_service
                    .build_focused(&request.key.path, &request.snapshot);
                style_query = syntax::SparseEditorStyleSnapshot::query_lines(
                    &request.key.path,
                    &request.snapshot,
                    &source_lines,
                    &request.syntax_service,
                );
                if style_query.pending {
                    return None;
                }
            }
            let styles = style_query.snapshot;

            let tables = ReadOnlyTableShaper {
                preferred_widths_em: None,
                path: &request.key.path,
                snapshot: &request.snapshot,
                text_system: &text_system,
                theme: &request.theme,
                style: request.key.table_style,
                font_size: f32::from(request.font_size),
                display_options: request.key.display_options,
                reveals: &request.key.source_reveals,
                resized: &request.table_layouts,
            };
            for line_number in source_lines {
                let line = LineIndex(line_number);
                let Ok(source_range) = request.snapshot.line_content_range(line) else {
                    continue;
                };
                let Some(source_line) = layout.source_line(&request.snapshot, line, None) else {
                    continue;
                };
                let folded = layout.folds().marker_lines.contains(&line_number);
                let fallback_style;
                let line_style = if let Some(style) = styles.line(line_number) {
                    style
                } else {
                    fallback_style = syntax::EditorLineStyle::pending_fallback(source_range);
                    &fallback_style
                };
                let row_wrap_width =
                    editor_block_wrap_width(layout.wrap_width(), line_style.block.as_ref());
                let mut metrics =
                    layout.row_metrics(line_number, line_style.metrics, content_scale);
                let image_enabled = overrides
                    .get(&source_range.start.0)
                    .copied()
                    .unwrap_or(request.key.inline_images);
                let inline_image_height = (!folded && image_enabled)
                    .then(|| {
                        crate::editor::minimap_media::image_path(
                            &request.key.path,
                            &request.snapshot,
                            source_range,
                            &source_line.display.text,
                            request.key.source_reveals.iter().copied(),
                        )
                    })
                    .flatten()
                    .and_then(|path| crate::preview::image_dimensions(&path).ok())
                    .map(|(width, height)| {
                        // The same rule as the editor's own frame, so an authored
                        // `:width`/`:scale` cannot make the two disagree. There is
                        // no viewport here, so the pathological height cap stays
                        // with the frame that paints the row.
                        let spec = crate::org_syntax::attributes::image_attributes_at(
                            &request.snapshot,
                            line_number,
                        );
                        let sizing =
                            image_sizing(layout.wrap_width(), 0.0, f32::from(request.font_size));
                        crate::preview::resolve_image_size((width, height), Some(&spec), &sizing).1
                    });

                let (visual_rows, wrap_starts) = if let Some(height) = inline_image_height {
                    metrics.before = INLINE_IMAGE_VERTICAL_PADDING;
                    metrics.line_height = height;
                    metrics.after = INLINE_IMAGE_VERTICAL_PADDING;
                    (1, Vec::new())
                } else if line_style.id == syntax::EditorStyleId::Table
                    && !folded
                    && let Some(table) = tables.shape(
                        request
                            .table_cache
                            .lock()
                            .expect("table geometry cache poisoned"),
                        |_| {
                            layout.soft_wrap().then(|| {
                                crate::editor::table_layout::editor_table_width(px(row_wrap_width))
                            })
                        },
                        line,
                        &source_line,
                        line_style,
                        &mut metrics,
                    )
                {
                    (table.visual_rows, Vec::new())
                } else {
                    let mut display = source_line.display;

                    let mut spans = highlighter.display_spans(
                        line_style,
                        &display,
                        source_line.visible_range.start,
                        false,
                    );
                    let mut presentation = crate::editor::presentation::present_row(
                        &request.key.path,
                        &request.snapshot,
                        source_line.visible_range.start,
                        &display,
                        line_style,
                        request.key.display_options,
                        &request.key.source_reveals,
                    );
                    let objects = std::mem::take(&mut presentation.objects);
                    let projection = presentation.apply(&mut spans);
                    display = display.then(projection);
                    let text: gpui::SharedString = folded_display_text(
                        display.text.clone(),
                        line_style.inline_fold_marker(folded),
                    )
                    .into();
                    let is_table = line_style.id == syntax::EditorStyleId::Table;
                    let font = if is_table {
                        crate::typography::table_font()
                    } else {
                        request.font.clone()
                    };
                    let runs = syntax::runs_from_spans(
                        &spans,
                        TextRun {
                            len: text.len(),
                            font: font.clone(),
                            color: base_run_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        },
                        line_style,
                        None,
                        &request.theme,
                    );
                    let runs = crate::typography::cjk_runs(&text, runs, line_style.id.font_role());
                    let shaped_font_size = px(f32::from(request.font_size) * metrics.font_scale);
                    let effective_wrap_width = request.key.soft_wrap.then_some(px(row_wrap_width));
                    if !objects.is_empty() {
                        let layout = crate::editor::formulas::shape(
                            &text,
                            &runs,
                            &objects,
                            f32::from(shaped_font_size),
                            metrics.line_height,
                            effective_wrap_width,
                            &text_system,
                        );
                        metrics.line_height = f32::from(layout.line_height);
                        (
                            layout.line_starts.len(),
                            layout
                                .line_starts
                                .iter()
                                .skip(1)
                                .map(|i| display.display_to_source(*i))
                                .collect(),
                        )
                    } else {
                        let wrapped = text_system
                            .shape_text(text, shaped_font_size, &runs, effective_wrap_width, None)
                            .ok()
                            .and_then(|lines| lines.into_iter().next())
                            .unwrap_or_default();
                        let visual_rows = wrapped.wrap_boundaries().len() + 1;
                        let wrap_starts = (1..visual_rows)
                            .map(|visual_row| {
                                let display_index = wrapped
                                    .index_for_position(
                                        point(px(0.0), px(visual_row as f32 * metrics.line_height)),
                                        px(metrics.line_height),
                                    )
                                    .unwrap_or_else(|index| index);
                                display.display_to_source(display_index)
                            })
                            .collect::<Vec<_>>();
                        (visual_rows, wrap_starts)
                    }
                };
                layout.update_line_layout(
                    line_number,
                    visual_rows,
                    metrics.line_height,
                    metrics.before,
                    metrics.after,
                );
                layout.update_line_wrap_starts(line_number, &wrap_starts);
            }
        }
        Some((layout, request.snapshot, started_at.elapsed()))
    });

    cx.spawn(async move |cx| {
        let prepared = background.await;
        editor.update(cx, |editor, cx| {
            let Some((mut layout, snapshot, elapsed)) = prepared else {
                if editor.minimap.abandon_layout_preparation(&key, epoch) {
                    cx.notify();
                }
                return;
            };
            let viewport_height = editor
                .viewport
                .map_or(0.0, |viewport| f32::from(viewport.size.height));
            let sizing = image_sizing(layout.wrap_width(), viewport_height, editor.font_size_px());
            // Image loading and resizing may advance while the background pass runs.
            // Publish its text layout with the current image geometry, including drags.
            for (&line, metrics) in editor.inline_image_line_dimensions.borrow().iter() {
                if !editor.previews_inline_image_at(ByteOffset(metrics.line_start)) {
                    continue;
                }
                let mut metrics = metrics.clone();
                if metrics.plot.is_none() {
                    metrics.spec =
                        crate::org_syntax::attributes::image_attributes_at(&snapshot, line);
                }
                let (_, height) = resolved_image_size(editor, &metrics, &sizing);
                layout.update_line_layout(
                    line,
                    1,
                    height,
                    INLINE_IMAGE_VERTICAL_PADDING,
                    INLINE_IMAGE_VERTICAL_PADDING,
                );
            }
            let layout = Arc::new(layout);
            if editor
                .minimap
                .publish_prepared_layout(&key, epoch, layout.clone())
            {
                // Once complete geometry exists, make it authoritative for both the Editor and
                // its minimap. Keeping the live Editor sparse would require two scroll cameras
                // and gives the thumb/background a different follow policy from Reading.
                let anchor = editor.layout_scroll_anchor(viewport_height);
                editor.display_map = layout.as_ref().clone();
                editor.layout_reflow_pending = false;
                editor.restore_layout_scroll(anchor, viewport_height, true);
                editor.hit_rows = Arc::from([]);
                if std::env::var_os("ORG_STUDIO_EDITOR_MINIMAP_PERF").is_some() {
                    eprintln!(
                        "org_editor_minimap_layout_ready host_id={} lines={} elapsed_ms={:.3}",
                        editor.minimap.telemetry.host_id(),
                        key.line_count,
                        elapsed.as_secs_f64() * 1_000.0,
                    );
                }
                editor.minimap.note_viewport_changed();
                editor.minimap.invalidate_raster();
                cx.notify();
            }
        });
    })
    .detach();
}
