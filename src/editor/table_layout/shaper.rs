//! Shape read-only editor table rows for the minimap and folded previews.
use crate::editor::org_commands::{TableColumns, TableRowKind};
use std::{ops::DerefMut, path::Path, sync::Arc};

use gpui::{TextRun, WindowTextSystem, px};

use crate::document::{ByteRange, DocumentFormat, DocumentSnapshot, LineIndex};
use crate::editor::{
    layout_map::VisibleSourceLine,
    presentation, syntax,
    table_layout::{
        RuledTableRow, TableColumnMetrics, TableGeometryCache, TableLayoutOptions,
        TableVisualLayout,
    },
    table_resize::ResizedTableLayouts,
};
use crate::{org_semantic::display::OrgDisplayOptions, settings::EditorTableStyle, theme::Theme};

pub(in crate::editor) struct ReadOnlyTableShaper<'a> {
    pub(in crate::editor) preferred_widths_em: Option<&'a [f32]>,
    pub(in crate::editor) path: &'a Path,
    pub(in crate::editor) snapshot: &'a DocumentSnapshot,
    pub(in crate::editor) text_system: &'a WindowTextSystem,
    pub(in crate::editor) theme: &'a Theme,
    pub(in crate::editor) style: EditorTableStyle,
    pub(in crate::editor) font_size: f32,
    pub(in crate::editor) display_options: OrgDisplayOptions,
    pub(in crate::editor) reveals: &'a [ByteRange],
    pub(in crate::editor) resized: &'a ResizedTableLayouts,
}

impl ReadOnlyTableShaper<'_> {
    pub(in crate::editor) fn measure(
        &self,
        cache: &mut TableGeometryCache,
        line: LineIndex,
        style: &syntax::EditorLineStyle,
    ) -> Option<(Arc<TableColumns>, Arc<TableColumnMetrics>)> {
        let columns = cache.display_columns(
            self.snapshot,
            line,
            DocumentFormat::from_path(self.path),
            self.style,
            self.reveals.iter().copied(),
        )?;
        let metrics = cache.measure(
            self.snapshot,
            &columns,
            crate::typography::table_font(),
            px(self.font_size * style.metrics.font_scale),
            self.text_system,
            self.display_options,
        );
        Some((columns, metrics))
    }

    pub(in crate::editor) fn shape(
        &self,
        mut cache: impl DerefMut<Target = TableGeometryCache>,
        wrap_width: impl FnOnce(&TableColumnMetrics) -> Option<gpui::Pixels>,
        line: LineIndex,
        source: &VisibleSourceLine,
        style: &syntax::EditorLineStyle,
        metrics: &mut syntax::BlockMetrics,
    ) -> Option<Arc<TableVisualLayout>> {
        let (columns, measured) = self.measure(&mut cache, line, style)?;
        // The minimap shares this cache between its layout and raster workers.
        drop(cache);
        let wrap_width = wrap_width(&measured);
        let ruled = RuledTableRow::for_line(self.style, &columns, source.source_range, line);
        let reveal = presentation::local_reveals(
            &source.display,
            source.visible_range,
            self.reveals.iter().copied(),
        );
        let mut spans = syntax::base_table_spans(
            self.path,
            &source.display.text,
            style,
            ruled.is_some_and(|row| matches!(row.kind, TableRowKind::Body { .. })),
        );
        let mut presentation = presentation::present_row(
            self.path,
            self.snapshot,
            source.visible_range.start,
            &source.display,
            style,
            self.display_options,
            self.reveals,
        );
        let objects = std::mem::take(&mut presentation.objects);
        let projection = presentation.apply(&mut spans);
        let delimiters = (columns.format == DocumentFormat::Markdown).then(|| {
            crate::document::table::delimiter_offsets(&source.display.text, columns.format)
                .into_iter()
                .map(|d| projection.source_to_display(d))
                .collect()
        });
        let text = projection.text;
        let runs = syntax::runs_from_spans(
            &spans,
            TextRun {
                len: text.len(),
                font: measured.font.clone(),
                color: gpui::rgb(self.theme.foreground).into(),
                ..Default::default()
            },
            style,
            None,
            self.theme,
        );
        let runs = crate::typography::cjk_runs(&text, runs, style.id.font_role());
        let table = TableVisualLayout::shape(
            &text.into(),
            &runs,
            &columns,
            &measured,
            self.text_system,
            TableLayoutOptions {
                objects: &objects,
                line_height: metrics.line_height,
                delimiters,
                ruled,
                wrap_width,
                preferred_widths_em: self.preferred_widths_em,
                resized: self.resized.contains(&columns),
                display_options: self.display_options,
                reveal: &reveal,
                ..Default::default()
            },
        )?;
        if let Some(height) = table.formula_height {
            metrics.line_height = f32::from(height);
        }
        if let Some(row) = table.ruled {
            row.apply_metrics(metrics);
        }
        Some(table)
    }
}
