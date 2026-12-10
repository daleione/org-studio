//! Minimap raster scheduling: tile requests, media dimension commits and the
//! text-row recipe handed to the rasterizer.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use gpui::App;

use crate::document::{ByteRange, LineIndex, TextProjection, TextSnapshot};
use crate::editor::minimap::{RasterTable, RichSpanBudget, TextRow};
use crate::editor::{
    SemanticEditor, layout_map::EditorLayoutMap,
    minimap_media::image_path as editor_minimap_image_path, syntax,
};

use super::blocks::editor_block_accent;
use super::minimap::MinimapMediaCandidate;
use crate::editor::inline_image::{
    INLINE_IMAGE_VERTICAL_PADDING, image_sizing, resolved_image_size,
};

pub(super) struct MinimapRasterRequest {
    pub(super) source_reveals: Arc<[ByteRange]>,
    pub(super) display_options: crate::org_semantic::display::OrgDisplayOptions,
    pub(super) table_style: crate::settings::EditorTableStyle,
    pub(super) table_layouts: crate::editor::table_resize::ResizedTableLayouts,
    pub(super) table_cache: Arc<std::sync::Mutex<crate::editor::table_layout::TableGeometryCache>>,
    pub(super) font_size: f32,
    pub(super) key: crate::editor::minimap::RasterKey,
    pub(super) layout: Arc<EditorLayoutMap>,
    pub(super) path: std::path::PathBuf,
    pub(super) snapshot: crate::document::DocumentSnapshot,
    pub(super) source_lines: Vec<u64>,
    pub(super) raster_lines: Vec<Option<crate::editor::minimap::RasterSourceRow>>,
    pub(super) media_candidates: Vec<MinimapMediaCandidate>,
    pub(super) syntax_service: Arc<syntax::EditorSyntaxService>,
    pub(super) theme: crate::theme::Theme,
    pub(super) content_top: f32,
    pub(super) viewport_generation: u64,
    pub(super) scale_factor: f32,
    pub(super) density: crate::minimap::Density,
    pub(super) line_height: f32,
    pub(super) visible_rows: usize,
    pub(super) repeated_rows: usize,
    pub(super) telemetry: Arc<crate::editor::minimap::EditorMinimapTelemetry>,
    pub(super) epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub(super) expected_epoch: u64,
}

impl MinimapRasterRequest {
    fn text_rows(
        &self,
        styles: &syntax::SparseEditorStyleSnapshot,
        tables: &BTreeMap<u64, RasterTable>,
        images: &HashSet<u64>,
        budget: &mut RichSpanBudget,
    ) -> Vec<TextRow> {
        // Only the start of each visual row fits in the minimap. Keep the source context
        // leading up to those slices so tabs and inline markup project as in the editor.
        let highlighter = self
            .syntax_service
            .row_highlighter(&self.path, &self.snapshot);
        let mut rows = Vec::with_capacity(self.raster_lines.len());
        for group in self
            .raster_lines
            .chunk_by(|a, b| a.map(|r| r.line) == b.map(|r| r.line))
        {
            let line = group[0]
                .map(|s| s.line)
                .filter(|line| !tables.contains_key(line));
            let style = line.and_then(|line| styles.line(line));
            let text = line.filter(|line| !images.contains(line)).and_then(|line| {
                let needed = group
                    .iter()
                    .flatten()
                    .filter_map(|r| r.text_prefix())
                    .map(|prefix| prefix.end)
                    .max()?;
                let range = self.snapshot.line_content_range(LineIndex(line)).ok()?;
                let source = bounded_minimap_text(&self.snapshot, range, needed as u64);
                let mut display = crate::editor::layout_map::expand_tabs(source);
                let mut spans = Vec::new();
                if let Some(style) = style {
                    spans = highlighter.display_spans(style, &display, range.start, false);

                    let projection = crate::editor::presentation::present_row(
                        &self.path,
                        &self.snapshot,
                        range.start,
                        &display,
                        style,
                        self.display_options,
                        &self.source_reveals,
                    )
                    .apply(&mut spans);
                    display = display.then(projection);
                }
                Some((display, spans))
            });
            for slot in group {
                let (text, spans) = slot
                    .and_then(|r| r.text_prefix())
                    .zip(text.as_ref())
                    .map_or_else(Default::default, |(range, (display, spans))| {
                        projected_text_segment(display, spans, range)
                    });
                rows.push(minimap_text_row(text, style, spans, budget, &self.theme));
            }
        }
        rows
    }
}

fn projected_text_segment(
    display: &TextProjection,
    spans: &[syntax::EditorSemanticSpan],
    source: std::ops::Range<usize>,
) -> (String, Vec<syntax::EditorSemanticSpan>) {
    let range = display.display_range(source);
    let start = display.text.ceil_char_boundary(range.start);
    let end = display.text.floor_char_boundary(range.end);
    if start >= end {
        return Default::default();
    }
    let spans = spans
        .iter()
        .filter_map(|span| {
            let a = span.bytes.start.max(start);
            let b = span.bytes.end.min(end);
            (a < b).then(|| syntax::EditorSemanticSpan {
                bytes: a - start..b - start,
                ..span.clone()
            })
        })
        .collect();
    (display.text[start..end].to_owned(), spans)
}

pub(super) fn apply_editor_minimap_media_dimensions(
    editor: &mut SemanticEditor,
    media: &[crate::editor::minimap::RasterMedia],
) -> bool {
    let discovered = media
        .iter()
        .filter_map(|source| {
            source
                .dimensions
                .map(|dimensions| (source.line, source.line_start, dimensions))
        })
        .collect::<Vec<_>>();
    let changed_dimensions = {
        let mut known = editor.inline_image_line_dimensions.borrow_mut();
        discovered
            .into_iter()
            .filter(|(line, line_start, (width, height))| {
                // Discovery only supplies the source size; the authored
                // attributes already stored for the line must survive.
                let entry = known.entry(*line).or_default();
                let changed = entry.line_start != *line_start || entry.source != (*width, *height);
                entry.line_start = *line_start;
                entry.source = (*width, *height);
                changed
            })
            .collect::<Vec<_>>()
    };
    if changed_dimensions.is_empty() {
        return false;
    }

    let viewport_height = editor
        .viewport
        .map_or(0.0, |viewport| f32::from(viewport.size.height));
    let anchor = editor.layout_scroll_anchor(viewport_height);
    let sizing = image_sizing(
        editor.display_map.wrap_width(),
        viewport_height,
        editor.font_size_px(),
    );
    let mut layout_changed = false;
    for (line, _, _) in changed_dimensions {
        let metrics = editor
            .inline_image_line_dimensions
            .borrow()
            .get(&line)
            .cloned()
            .unwrap_or_default();
        let (_, height) = resolved_image_size(editor, &metrics, &sizing);
        layout_changed |= editor.display_map.update_line_layout(
            line,
            1,
            height,
            INLINE_IMAGE_VERTICAL_PADDING,
            INLINE_IMAGE_VERTICAL_PADDING,
        );
    }
    if !layout_changed {
        return false;
    }

    editor.restore_layout_scroll(anchor, viewport_height, true);
    true
}

pub(super) fn schedule_minimap_raster(
    editor: gpui::Entity<SemanticEditor>,
    request: MinimapRasterRequest,
    cx: &mut App,
) {
    let key = request.key;
    let layout = request.layout.clone();
    let content_top = request.content_top;
    let viewport_generation = request.viewport_generation;
    let line_height = request.line_height;
    let publish_telemetry = request.telemetry.clone();
    let text_system = cx.text_system().clone();
    let background = cx.background_executor().spawn(async move {
        let host_id = request.telemetry.host_id();
        let prepare_started = std::time::Instant::now();
        let _prepare = tracing::info_span!("editor_minimap_prepare", host_id).entered();
        if request.epoch.load(std::sync::atomic::Ordering::Acquire) != request.expected_epoch {
            return None;
        }
        let mut semantics = syntax::SparseEditorStyleSnapshot::query_lines(
            &request.path,
            &request.snapshot,
            &request.source_lines,
            &request.syntax_service,
        );
        if semantics.pending {
            if !semantics.start_builder {
                return None;
            }
            request
                .syntax_service
                .build_focused(&request.path, &request.snapshot);
            semantics = syntax::SparseEditorStyleSnapshot::query_lines(
                &request.path,
                &request.snapshot,
                &request.source_lines,
                &request.syntax_service,
            );
            if semantics.pending {
                return None;
            }
        }
        debug_assert_eq!(semantics.snapshot.revision, request.snapshot.revision());
        let mut rich_span_budget = crate::editor::minimap::RichSpanBudget::default();
        let mut media = Vec::new();
        let mut image_lines = HashSet::new();
        for candidate in &request.media_candidates {
            let range = request
                .snapshot
                .line_content_range(LineIndex(candidate.line))
                .ok();
            let text = range
                .map(|range| bounded_minimap_text(&request.snapshot, range, 1_024))
                .unwrap_or_default();
            if let Some(path) = range.and_then(|r| {
                editor_minimap_image_path(
                    &request.path,
                    &request.snapshot,
                    r,
                    &text,
                    request.source_reveals.iter().copied(),
                )
            }) {
                image_lines.insert(candidate.line);
                let dimensions = crate::preview::image_dimensions(&path).ok();
                media.push(crate::editor::minimap::RasterMedia {
                    line: candidate.line,
                    line_start: candidate.line_start,
                    row_offset_units: candidate.row_offset_units,
                    row_height_units: candidate.row_height_units,
                    path,
                    dimensions,
                });
            }
        }
        let mut table_rows = BTreeMap::new();
        {
            let text_system = gpui::WindowTextSystem::new(text_system);
            let shaper = crate::editor::table_layout::ReadOnlyTableShaper {
                preferred_widths_em: None,
                path: &request.path,
                snapshot: &request.snapshot,
                text_system: &text_system,
                theme: &request.theme,
                style: request.table_style,
                font_size: request.font_size,
                display_options: request.display_options,
                reveals: &request.source_reveals,
                resized: &request.table_layouts,
            };
            let baseline = request.layout.base_line_height();
            for &line in &request.source_lines {
                let Some(style) = semantics
                    .snapshot
                    .line(line)
                    .filter(|style| style.id == syntax::EditorStyleId::Table)
                else {
                    continue;
                };
                if request.epoch.load(std::sync::atomic::Ordering::Relaxed)
                    != request.expected_epoch
                {
                    return None;
                }
                let Some(source) =
                    request
                        .layout
                        .source_line(&request.snapshot, LineIndex(line), None)
                else {
                    continue;
                };
                let mut metrics = style.metrics.scaled(baseline / crate::editor::LINE_HEIGHT);
                let Some(table) = shaper.shape(
                    request
                        .table_cache
                        .lock()
                        .expect("table geometry cache poisoned"),
                    |_| {
                        request.layout.soft_wrap().then(|| {
                            crate::editor::table_layout::editor_table_width(gpui::px(
                                super::editor_block_wrap_width(
                                    request.layout.wrap_width(),
                                    style.block.as_ref(),
                                ),
                            ))
                        })
                    },
                    LineIndex(line),
                    &source,
                    style,
                    &mut metrics,
                ) else {
                    continue;
                };
                table_rows.insert(
                    line,
                    crate::editor::minimap::RasterTable {
                        layout: table,
                        metrics,
                        baseline,
                        top_units: request.layout.line_start_y(line) / baseline
                            - key.first_unit as f32,
                        height: request.layout.line_height_px(line)
                            - request.layout.trailing_height(line),
                        accent: request.theme.accent,
                        foreground: request.theme.foreground,
                    },
                );
            }
        }
        let rows = request.text_rows(
            &semantics.snapshot,
            &table_rows,
            &image_lines,
            &mut rich_span_budget,
        );
        if rich_span_budget.degraded_rows() > 0 {
            tracing::info!(
                minimap_rich_span_degraded_rows = rich_span_budget.degraded_rows(),
                minimap_rich_span_degraded_rows_total =
                    crate::editor::minimap::rich_span_degraded_rows(),
                "editor minimap rich spans degraded to base style"
            );
        }
        let degraded_rows = rich_span_budget.degraded_rows();
        let prepare_elapsed = prepare_started.elapsed();
        drop(_prepare);
        let raster_started = std::time::Instant::now();
        let _raster = tracing::info_span!("editor_minimap_raster", host_id).entered();
        let rasterized = crate::editor::minimap::rasterize_text_rows(
            &rows,
            table_rows.into_values(),
            usize::from(key.width),
            request.scale_factor,
            request.density,
            request.line_height,
            &request.epoch,
            request.expected_epoch,
        );
        let raster_elapsed = raster_started.elapsed();
        if let Some(rasterized) = &rasterized {
            request.telemetry.report_job(
                rows.len(),
                request.visible_rows,
                request.repeated_rows,
                degraded_rows,
                prepare_elapsed,
                raster_elapsed,
                rasterized.rasterizer_lock_wait,
            );
        }
        rasterized.map(|rasterized| (rasterized.image, Arc::<[_]>::from(media)))
    });
    cx.spawn(async move |cx| {
        let raster = background.await;
        editor.update(cx, |editor, cx| {
            let host_id = publish_telemetry.host_id();
            let _publish = tracing::info_span!("editor_minimap_publish", host_id).entered();
            let mut in_flight = editor
                .minimap
                .raster_build
                .lock()
                .expect("editor minimap raster build poisoned");
            if *in_flight != Some(key) {
                return;
            }
            let Some((image, media)) = raster else {
                *in_flight = None;
                return;
            };
            *in_flight = None;
            drop(in_flight);

            // A layout request may have superseded this raster after it started.
            if editor.minimap.active_frame().is_some()
                && editor.minimap.layout_preparation_pending()
            {
                cx.notify();
                return;
            }

            // The minimap scans a bounded window ahead of the Editor viewport.
            // Resolve image dimensions there and commit the corresponding Editor
            // row height before publishing the raster. The next raster is then
            // built against final visual units, so reaching the image cannot make
            // the whole minimap shift when the inline image is loaded later.
            if apply_editor_minimap_media_dimensions(editor, &media) {
                editor.minimap.note_layout_changed();
                cx.notify();
                return;
            }
            if editor.minimap.active_frame().is_some()
                && !editor.minimap.background_camera_movable()
                && editor
                    .minimap
                    .is_layout_refinement_generation(key.generation)
            {
                // A measurement-only candidate can contain better soft-wrap geometry, but
                // replacing the active frame while its background crop is pinned to an edge
                // makes the whole background visibly jump. Keep it deferred until that crop is
                // moving and can hand its source anchor to the coherent candidate.
                cx.notify();
                return;
            }
            editor
                .minimap
                .publish_frame(crate::editor::minimap::PreparedEditorMinimapFrame::new(
                    layout,
                    crate::editor::minimap::CachedRaster {
                        key,
                        image,
                        media,
                        content_top,
                        viewport_generation,
                        line_height,
                    },
                ));
            publish_telemetry.note_publish();
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn bounded_minimap_text(
    snapshot: &crate::document::DocumentSnapshot,
    range: ByteRange,
    byte_limit: u64,
) -> String {
    let mut end = (range.start.0 + byte_limit).min(range.end.0);
    while end > range.start.0 && !snapshot.is_char_boundary(crate::document::ByteOffset(end)) {
        end -= 1;
    }
    snapshot.copy_range(ByteRange::new(range.start.0, end))
}

pub(super) fn minimap_text_row(
    text: String,
    line_style: Option<&syntax::EditorLineStyle>,
    spans: Vec<syntax::EditorSemanticSpan>,
    rich_span_budget: &mut crate::editor::minimap::RichSpanBudget,
    theme: &crate::theme::Theme,
) -> crate::editor::minimap::TextRow {
    let block = line_style.and_then(|style| style.block.as_ref());
    let rich_spans = rich_span_budget.adapt(&text, spans, theme);
    crate::editor::minimap::TextRow {
        font_role: line_style.map_or(crate::typography::FontRole::Editor, |style| {
            style.id.font_role()
        }),
        color: line_style.map_or(theme.foreground, |style| {
            style.id.base_color(theme).unwrap_or(theme.foreground)
        }),
        weight: if let Some(style) =
            line_style.filter(|style| matches!(style.id, syntax::EditorStyleId::Heading(_)))
        {
            style.metrics.font_weight
        } else {
            gpui::FontWeight::SEMIBOLD
        },
        italic: matches!(
            line_style.map(|style| style.id),
            Some(syntax::EditorStyleId::Comment)
        ),
        spans: rich_spans,
        text,
        indent: if block.is_some() { 5.0 } else { 3.0 },
        block_background: block.map(|_| theme.code_background),
        block_accent: block.map(|block| editor_block_accent(&block.kind, theme)),
        block_edge: block.map(|block| block.edge),
    }
}
