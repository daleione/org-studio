//! Native rules use the same column centers and wrapped row heights as hit testing.
use super::*;
use crate::editor::org_commands::TableRowKind;
use crate::editor::table_layout::TableVisualLayout;
use crate::theme::Theme;

pub(super) fn paint_table_row(
    table: &TableVisualLayout,
    hit: &HitRow,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = point(hit.text_origin_x, hit.origin_y);
    if let Some(row) = table.ruled {
        row.rules(
            table,
            origin,
            hit.visible_top..hit.visible_bottom,
            hit.line_height,
            |bounds, ink| {
                let (color, opacity) = ink.resolve(theme.accent, theme.foreground);
                crate::document_preview::quad(
                    window,
                    fill(bounds, gpui::rgb(color).opacity(opacity)),
                );
            },
        );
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
                origin + point(fragment.x, hit.line_height * visual_row),
                hit.line_height,
                window,
                cx,
            );
        }
    }
}
