//! Native rules use the same column centers and wrapped row heights as hit testing.
use super::*;
use crate::editor::org_commands::TableRowKind;
use crate::editor::table_layout::{RuledTableRow, TableVisualLayout};
use crate::theme::Theme;
use gpui::prelude::*;

pub(in crate::editor) fn paint_table_row(
    table: &TableVisualLayout,
    origin: gpui::Point<Pixels>,
    extent: std::ops::Range<Pixels>,
    line_height: Pixels,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(row) = table.ruled {
        row.rules(table, origin, extent, line_height, |bounds, ink| {
            let (color, opacity) = ink.resolve(theme.accent, theme.foreground);
            crate::document_preview::quad(window, fill(bounds, gpui::rgb(color).opacity(opacity)));
        });
        if row.kind == TableRowKind::Separator {
            return;
        }
    }
    for (fragment, repeats) in table.painted_fragments() {
        if let Some(layout) = &fragment.formula_layout {
            layout.paint_at(origin + point(fragment.x, px(0.)), window, cx);
            continue;
        }
        for visual_row in 0..repeats {
            let _ = crate::document_preview::paint_wrapped(
                &fragment.layout,
                &fragment.preview_runs,
                origin + point(fragment.x, line_height * visual_row),
                line_height,
                window,
                cx,
            );
        }
    }
}

/// A passive table row uses the editor painter without a caret or hit targets.
pub(in crate::editor) fn read_only_table_row(
    table: Arc<TableVisualLayout>,
    metrics: syntax::BlockMetrics,
) -> gpui::Div {
    let line_height = px(metrics.line_height);
    let height = px(metrics.before + metrics.after) + line_height * table.visual_rows;
    let width = table.width;
    gpui::div().w(width).h(height).child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                paint_table_row(
                    &table,
                    bounds.origin + gpui::point(px(0.), px(metrics.before)),
                    bounds.top()..bounds.bottom(),
                    line_height,
                    current_theme(),
                    window,
                    cx,
                );
            },
        )
        .size_full(),
    )
}

/// Use the same shaped cells, including live column widths, when their source header scrolls away.
pub(super) fn sticky_header(
    host: &gpui::Entity<SemanticEditor>,
    rows: &[PaintRow],
    viewport: Bounds<Pixels>,
    caret: Option<Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<crate::components::sticky_table_header::StickyTableHeader> {
    let editor = host.read(cx);
    let row = rows
        .iter()
        .find(|r| r.hit.visible_bottom > viewport.top())?;
    let table = row.hit.table_layout.as_ref()?;
    if table.ruled.is_none() || editor.fold_animation.is_some() {
        return None;
    }
    let snapshot = editor.snapshot(cx);
    let path = editor.session.read(cx).syntax_path();
    let columns = editor.table_columns(
        &snapshot,
        row.hit.line,
        crate::document::DocumentFormat::from_path(path),
    )?;
    let header = columns.header_lines();
    if header.is_empty()
        || (row.hit.line.0 == header.start && row.hit.visible_top >= viewport.top())
        || px((header.end - header.start - 1) as f32 * editor.base_line_height())
            >= viewport.size.height
    {
        return None;
    }
    let bottom = rows
        .iter()
        .find(|r| r.hit.range.end == columns.source_range.end)
        .map_or(viewport.bottom(), |r| r.hit.visible_bottom);
    let lines = header.collect::<Vec<_>>();
    let styles = syntax::SparseEditorStyleSnapshot::query_lines(
        path,
        &snapshot,
        &lines,
        &editor.syntax_service,
    );
    let reveals = editor.source_reveals().collect::<Vec<_>>();
    let shaper = crate::editor::table_layout::ReadOnlyTableShaper {
        preferred_widths_em: editor.preferred_table_widths(columns.source_range.start.0),
        path,
        snapshot: &snapshot,
        text_system: window.text_system(),
        theme: current_theme(),
        style: editor.table_style,
        font_size: editor.font_size_px(),
        display_options: editor.display_options(path, &snapshot),
        reveals: &reveals,
        resized: &editor.table_resize.layouts,
    };
    let mut content = gpui::div().bg(gpui::rgb(current_theme().background));
    for n in lines {
        let line = crate::document::LineIndex(n);
        let style = styles.snapshot.line(n)?;
        let source = editor.display_map.source_line(&snapshot, line, None)?;
        let mut metrics =
            editor
                .display_map
                .row_metrics(n, style.metrics, editor.typography_scale());
        let wrap = editor.display_map.soft_wrap().then(|| {
            crate::editor::table_layout::editor_table_width(px(editor_block_wrap_width(
                editor.display_map.wrap_width(),
                style.block.as_ref(),
            )))
        });
        let layout = shaper.shape(
            editor.table_geometry_cache.borrow_mut(),
            |_| wrap,
            line,
            &source,
            style,
            &mut metrics,
        )?;
        // Only the space above the rule belongs to the pinned header.
        let separator = layout.ruled?.kind == TableRowKind::Separator;
        content = content.child(read_only_table_row(layout, metrics).when(separator, |row| {
            row.h(px(metrics.before) + RuledTableRow::separator_band(px(metrics.line_height)).end)
        }));
    }
    crate::components::sticky_table_header::StickyTableHeader::prepare(
        viewport,
        row.hit.text_origin_x..row.hit.text_origin_x + table.width,
        bottom,
        content,
        caret,
        window,
        cx,
    )
}
