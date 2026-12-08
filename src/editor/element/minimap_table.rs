//! Shape table rows for both the minimap's height index and its raster tiles.
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use gpui::{TextRun, WindowTextSystem, px};

use crate::document::{ByteRange, DocumentFormat, DocumentSnapshot, LineIndex};
use crate::editor::{
    layout_map::{EditorLayoutMap, VisibleSourceLine},
    presentation, syntax,
    table_layout::{RuledTableRow, TableGeometryCache, TableLayoutOptions, TableVisualLayout},
    table_resize::ResizedTableLayouts,
};
use crate::{org_semantic::display::OrgDisplayOptions, settings::EditorTableStyle, theme::Theme};

pub(super) struct MinimapTableShaper<'a> {
    pub(super) path: &'a Path,
    pub(super) snapshot: &'a DocumentSnapshot,
    pub(super) text_system: &'a WindowTextSystem,
    pub(super) theme: &'a Theme,
    pub(super) style: EditorTableStyle,
    pub(super) font_size: f32,
    pub(super) display_options: OrgDisplayOptions,
    pub(super) reveals: &'a [ByteRange],
    pub(super) resized: &'a ResizedTableLayouts,
}

impl MinimapTableShaper<'_> {
    pub(super) fn shape(
        &self,
        tables: &Mutex<TableGeometryCache>,
        layout: &EditorLayoutMap,
        line: LineIndex,
        source: &VisibleSourceLine,
        style: &syntax::EditorLineStyle,
        metrics: &mut syntax::BlockMetrics,
    ) -> Option<Arc<TableVisualLayout>> {
        let font = crate::typography::table_font();
        let font_size = px(self.font_size * metrics.font_scale);
        let (columns, measured) = {
            let mut cache = tables.lock().expect("minimap table cache poisoned");
            let columns = cache.display_columns(
                self.snapshot,
                line,
                DocumentFormat::from_path(self.path),
                self.style,
            )?;
            let measured = cache.measure(
                self.snapshot,
                &columns,
                font.clone(),
                font_size,
                self.text_system,
                self.display_options,
            );
            (columns, measured)
        };
        let ruled = RuledTableRow::for_line(
            self.style,
            &columns,
            source.source_range,
            &source.display.text,
        );
        let reveal = presentation::local_reveals(
            &source.display,
            source.visible_range,
            self.reveals.iter().copied(),
        );
        let mut spans = syntax::semantic_spans_for_row(
            self.path,
            &source.display.text,
            style,
            ruled.is_some_and(|row| !row.header && !row.separator),
        );
        let text = presentation::project_line(
            self.path,
            &source.display.text,
            style,
            self.display_options,
            &reveal,
        )
        .apply(&mut spans)
        .text;
        let runs = syntax::runs_from_spans(
            &spans,
            TextRun {
                len: text.len(),
                font,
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
                ruled,
                wrap_width: layout.soft_wrap().then(|| {
                    px(super::blocks::editor_block_wrap_width(
                        layout.wrap_width(),
                        style.block.as_ref(),
                    ))
                }),
                resized: self.resized.contains(&columns),
                display_options: self.display_options,
                reveal: &reveal,
                ..Default::default()
            },
        )?;
        if let Some(row) = table.ruled {
            row.apply_metrics(metrics);
        }
        Some(table)
    }
}
