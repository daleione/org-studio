//! Native rules use the same column centers and wrapped row heights as hit testing.
use super::*;
use crate::editor::org_commands::TableRowKind;
use crate::editor::table_layout::TableVisualLayout;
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
