pub(crate) use crate::document::table::ColumnAlignment as Alignment;
use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, OnceLock},
};

use gpui::{AnyElement, Div, FontWeight, ScrollHandle, div, prelude::*, px, rgb};
use smallvec::SmallVec;
#[cfg(test)]
use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

use crate::{
    document::{ByteRange, TextSnapshot, table as source_table},
    org_syntax::{BlockArena, BlockId, BlockKind},
};

use super::{
    DocumentFormat,
    markdown::{MarkdownBlock, MarkdownKind},
    parse_document_inline,
    view::{
        ReadingInteraction, SelectableReadingText, reading_row_selection, reading_search_ranges,
        reading_segment_selection, styled_inline_runs,
    },
};

#[cfg(test)]
const CELL_WIDTH_PX: f32 = 8.45;
#[cfg(test)]
const PIPE_WIDTH_PX: f32 = 12.0;
#[cfg(test)]
const CELL_PADDING_PX: f32 = 18.0;
#[cfg(test)]
const CELL_CONTENT_INSET_PX: f32 = 4.0;
const MAX_COLUMN_WIDTH: usize = 64;
const PROJECTED_HORIZONTAL_INSET_PX: f32 = 4.0;
const MIN_COLUMN_CONTENT_CHARS: usize = 4;
const TABLE_FRAME_WIDTH_PX: f32 = 2.0;

#[derive(Clone, Debug)]
struct TableRenderProjection {
    row_count: usize,
    group_id: BlockId,
    format: DocumentFormat,
    header: source_table::TableHeader,
    columns: Arc<[TableColumnSpec]>,
}

#[derive(Clone, Debug)]
pub(crate) struct TableRowProjection {
    table: Arc<TableRenderProjection>,
    cells: Arc<[TableCell]>,
    displays: Arc<OnceLock<Vec<super::display_map::DisplayRuns>>>,
    separator: bool,
    index: usize,
}

impl TableRenderProjection {
    #[cfg(test)]
    pub(crate) fn resolve(&self) -> ResolvedTable {
        let mut cursor = PIPE_WIDTH_PX;
        let mut separators = Vec::with_capacity(self.columns.len() + 1);
        separators.push(PIPE_WIDTH_PX * 0.5);
        let columns = self
            .columns
            .iter()
            .map(|column| {
                let width = column.width_px();
                let resolved = ResolvedTableColumn {
                    start_x: cursor,
                    end_x: cursor + width,
                    content_start_x: cursor + CELL_CONTENT_INSET_PX,
                    content_end_x: cursor + width - CELL_CONTENT_INSET_PX,
                };
                cursor += width + PIPE_WIDTH_PX;
                separators.push(cursor - PIPE_WIDTH_PX * 0.5);
                resolved
            })
            .collect::<Vec<_>>();
        ResolvedTable {
            width: cursor,
            columns: columns.into(),
            separators: separators.into(),
        }
    }

    pub(crate) fn resolve_for_viewport(
        &self,
        available_width: f32,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> Arc<ReadingTableLayout> {
        let available_width = available_width.max(1.0);
        let zoom = zoom.max(0.01);
        let character_width = style.typography.relative_size(1.0, 12.0) * 0.65 * zoom;
        let cell_padding = style.spacing.table_cell_x * 2.0 * zoom;
        let preferred = self
            .columns
            .iter()
            .map(|c| c.width_chars as f32 * character_width + cell_padding)
            .collect::<Vec<_>>();
        let minimum = self
            .columns
            .iter()
            .map(|column| {
                let minimum_chars = column.width_chars.clamp(1, MIN_COLUMN_CONTENT_CHARS);
                minimum_chars as f32 * character_width + cell_padding
            })
            .collect::<Vec<_>>();
        let minimum_width = minimum.iter().sum::<f32>();
        let preferred_width = preferred.iter().sum::<f32>();

        if minimum_width > available_width {
            return Arc::new(ReadingTableLayout {
                column_widths: minimum.clone().into(),
                content_width: minimum_width,
                overflow: true,
            });
        }

        let mut column_widths = minimum.clone();
        let mut remaining = available_width - minimum_width;
        let preferred_deficit = (preferred_width - minimum_width).max(0.0);
        if preferred_deficit > 0.0 {
            let supplied = remaining.min(preferred_deficit);
            for ((width, preferred), minimum) in column_widths
                .iter_mut()
                .zip(preferred.iter())
                .zip(minimum.iter())
            {
                *width += supplied * (preferred - minimum) / preferred_deficit;
            }
            remaining -= supplied;
        }
        if remaining > 0.0 && !column_widths.is_empty() {
            for (width, preferred) in column_widths.iter_mut().zip(preferred.iter()) {
                *width += remaining * preferred / preferred_width.max(1.0);
            }
        }
        Arc::new(ReadingTableLayout {
            column_widths: column_widths.into(),
            content_width: available_width,
            overflow: false,
        })
    }
}

/// Cell wrap boundaries and the tallest rendered cell, before row padding.
#[derive(Default)]
pub(crate) struct ShapedTableCells {
    pub(crate) wrapped_cells: Vec<Vec<String>>,
    pub(crate) height: f32,
}

impl TableRowProjection {
    pub(crate) fn same_geometry(&self, other: &Self) -> bool {
        self.is_first() == other.is_first()
            && self.is_header() == other.is_header()
            && self.is_separator() == other.is_separator()
            && self.columns() == other.columns()
    }

    pub(crate) fn columns(&self) -> &[TableColumnSpec] {
        &self.table.columns
    }

    pub(crate) fn group_id(&self) -> BlockId {
        self.table.group_id
    }

    pub(crate) fn cells(&self) -> &[TableCell] {
        &self.cells
    }

    pub(crate) fn is_separator(&self) -> bool {
        self.separator
    }

    pub(crate) fn is_header(&self) -> bool {
        self.index < self.table.header.rows
    }

    pub(crate) fn is_first(&self) -> bool {
        self.index == 0
    }

    pub(crate) fn resolved_reading_layout(
        &self,
        available_width: f32,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> Arc<ReadingTableLayout> {
        self.table.resolve_for_viewport(
            (available_width - TABLE_FRAME_WIDTH_PX).max(1.0),
            zoom,
            style,
        )
    }

    #[cfg(test)]
    pub(crate) fn resolve(&self) -> ResolvedTable {
        self.table.resolve()
    }

    pub(crate) fn estimated_line_count(
        &self,
        source: &str,
        available_width: f32,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> usize {
        if self.separator || self.cells.is_empty() {
            return 1;
        }
        let content_columns = self.content_columns(available_width, zoom, style);
        self.columns()
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let content_chars = content_columns[index];
                let display_width = self
                    .cells
                    .get(index)
                    .map(|cell| UnicodeWidthStr::width(cell.text(source)))
                    .unwrap_or(0);
                display_width.div_ceil(content_chars).max(1)
            })
            .max()
            .unwrap_or(1)
    }

    pub(crate) fn resolved_content_widths(
        &self,
        layout: &ReadingTableLayout,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> Vec<f32> {
        layout
            .column_widths
            .iter()
            .enumerate()
            .map(|(index, _)| self.content_width(layout, index, zoom, style))
            .collect()
    }

    fn has_right_rule(&self, index: usize, style: super::PreviewStyle) -> bool {
        style.variants.table == super::style::TableVariant::Grid && index + 1 < self.columns().len()
    }

    fn content_width(
        &self,
        layout: &ReadingTableLayout,
        index: usize,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> f32 {
        (layout.column_widths[index]
            - style.spacing.table_cell_x * 2. * zoom
            - f32::from(self.has_right_rule(index, style)))
        .max(1.)
    }

    pub(crate) fn display_cell_runs(&self, source: &str) -> &[super::display_map::DisplayRuns] {
        self.displays
            .get_or_init(|| {
                self.columns()
                    .iter()
                    .enumerate()
                    .map(|(index, _)| {
                        let parsed = self
                            .cells
                            .get(index)
                            .map(|cell| parse_document_inline(self.table.format, cell.text(source)))
                            .unwrap_or_default();
                        super::display_map::DisplayRuns {
                            math: super::math::MathRow::new(&parsed.text, &parsed.spans),
                            text: parsed.text.into(),
                            inline_spans: parsed.spans.into(),
                            code_spans: Arc::from([]),
                            source_segments: Arc::from([]),
                        }
                    })
                    .collect()
            })
            .as_slice()
    }

    pub(crate) fn shaped_display_cells(
        &self,
        source: &str,
        layout: &ReadingTableLayout,
        zoom: f32,
        style: super::PreviewStyle,
        text_system: &gpui::WindowTextSystem,
    ) -> ShapedTableCells {
        if self.separator {
            return ShapedTableCells::default();
        }
        let widths = self.resolved_content_widths(layout, zoom, style);
        let font_size = style.typography.relative_size(1.0, 12.0) * zoom;
        let line_height = style.typography.relative_line_height(3.0, 18.0) * zoom;
        let table_font = crate::typography::font_with_fallbacks(
            style.typography.body_family,
            style.typography.body_fallbacks,
        );
        let inherited = gpui::TextStyle {
            font_family: table_font.family,
            font_fallbacks: table_font.fallbacks,
            font_weight: if self.is_header() {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            },
            ..Default::default()
        };
        let mut measured = ShapedTableCells {
            height: line_height,
            ..Default::default()
        };
        for (display, width) in self.display_cell_runs(source).iter().zip(widths) {
            let text = &display.text;
            let runs = super::view::styled_text::inline_text_runs(
                text,
                &display.inline_spans,
                style,
                &inherited,
            );
            let mut starts = vec![0];
            let height = if super::inline_layout::needs_sized_inline(&display.inline_spans, style) {
                let shaped = super::inline_layout::shape_inline(
                    text,
                    &runs,
                    &display.inline_spans,
                    &display.math,
                    super::inline_layout::InlineTextMetrics {
                        font_size,
                        code_font_size: style.typography.inline_code_font_size(font_size, zoom),
                        line_height,
                        wrap_width: width,
                        foreground: style.palette.foreground,
                    },
                    text_system,
                );
                starts = shaped.line_starts;
                f32::from(shaped.size.height)
            } else if let Ok(shaped) = text_system.shape_text(
                text.clone(),
                px(font_size),
                &runs,
                Some(px(width.max(1.0))),
                None,
            ) && let Some(line) = shaped.first()
            {
                starts.extend(line.wrap_boundaries().iter().filter_map(|boundary| {
                    line.runs()
                        .get(boundary.run_ix)
                        .and_then(|run| run.glyphs.get(boundary.glyph_ix))
                        .map(|glyph| glyph.index)
                }));
                (line.wrap_boundaries().len() + 1) as f32 * line_height
            } else {
                line_height
            };
            measured.height = measured.height.max(height);
            let lines = super::inline_layout::wrapped_ranges(text, starts)
                .into_iter()
                .map(|range| text[range].to_owned())
                .collect();
            measured.wrapped_cells.push(lines);
        }
        measured
    }

    /// Retained for estimator contract tests; live Reading and Minimap geometry uses
    /// `shaped_display_cells` so both consume the same glyph wrap boundaries.
    #[cfg(test)]
    pub(crate) fn wrapped_display_cells(
        &self,
        source: &str,
        available_width: f32,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> Vec<Vec<String>> {
        if self.separator {
            return Vec::new();
        }
        let content_columns = self.content_columns(available_width, zoom, style);
        self.columns()
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let text = self
                    .cells
                    .get(index)
                    .map(|cell| parse_document_inline(self.table.format, cell.text(source)).text)
                    .unwrap_or_default();
                wrap_display_text(&text, content_columns[index])
            })
            .collect()
    }

    fn content_columns(
        &self,
        available_width: f32,
        zoom: f32,
        style: super::PreviewStyle,
    ) -> Vec<usize> {
        let layout = self.table.resolve_for_viewport(
            (available_width - TABLE_FRAME_WIDTH_PX).max(1.0),
            zoom,
            style,
        );
        let character_width = style.typography.relative_size(1.0, 12.0) * 0.65 * zoom;
        let cell_padding = style.spacing.table_cell_x * 2.0 * zoom;
        layout
            .column_widths
            .iter()
            .map(|cell_width| {
                ((cell_width - cell_padding).max(character_width) / character_width)
                    .floor()
                    .max(1.0) as usize
            })
            .collect()
    }
}

#[cfg(test)]
fn wrap_display_text(text: &str, max_columns: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let max_columns = max_columns.max(1);
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut width = 0usize;
    for (offset, character) in text.char_indices() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width > 0 && width + character_width > max_columns {
            lines.push(text[start..offset].to_owned());
            start = offset;
            width = 0;
        }
        width += character_width;
    }
    lines.push(text[start..].to_owned());
    lines
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TableCell {
    text_range: Range<usize>,
    align_right: bool,
}

impl TableCell {
    pub(crate) fn text<'a>(&self, source: &'a str) -> &'a str {
        source.get(self.text_range.clone()).unwrap_or_default()
    }

    pub(crate) fn align_right(&self) -> bool {
        self.align_right
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TableColumnSpec {
    width_chars: usize,
    alignment: Alignment,
}

impl TableColumnSpec {
    pub(crate) fn alignment(self) -> Alignment {
        self.alignment
    }

    #[cfg(test)]
    pub(crate) fn width_px(self) -> f32 {
        self.width_chars as f32 * CELL_WIDTH_PX + CELL_PADDING_PX
    }
}

#[cfg(test)]
pub(crate) fn test_table_projection() -> TableRowProjection {
    TableRowProjection {
        table: Arc::new(TableRenderProjection {
            row_count: 1,
            group_id: 0,
            format: DocumentFormat::Org,
            header: Default::default(),
            columns: Arc::from([
                TableColumnSpec {
                    width_chars: 5,
                    alignment: Alignment::Left,
                },
                TableColumnSpec {
                    width_chars: 8,
                    alignment: Alignment::Right,
                },
            ]),
        }),
        displays: Arc::default(),
        cells: Arc::from([
            TableCell {
                text_range: 1..6,
                align_right: false,
            },
            TableCell {
                text_range: 7..9,
                align_right: true,
            },
        ]),
        separator: false,
        index: 0,
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedTableColumn {
    pub(crate) start_x: f32,
    pub(crate) end_x: f32,
    pub(crate) content_start_x: f32,
    pub(crate) content_end_x: f32,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedTable {
    pub(crate) width: f32,
    pub(crate) columns: Arc<[ResolvedTableColumn]>,
    pub(crate) separators: Arc<[f32]>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingTableLayout {
    column_widths: Arc<[f32]>,
    content_width: f32,
    overflow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ProjectedTableColumn {
    pub(crate) start_x: f32,
    pub(crate) end_x: f32,
    pub(crate) content_start_x: f32,
    pub(crate) content_end_x: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectedTable {
    pub(crate) columns: SmallVec<[ProjectedTableColumn; 8]>,
    pub(crate) separators: SmallVec<[f32; 9]>,
}

/// Projects an already resolved Reading layout into minimap coordinates. Callers that also
/// measure or shape the row should use this entry point so every consumer observes one layout
/// artifact rather than independently resolving column widths.
pub(crate) fn project_resolved_table(
    layout: &ReadingTableLayout,
    zoom: f32,
    target_width: f32,
    style: super::PreviewStyle,
) -> ProjectedTable {
    let drawable = (target_width - PROJECTED_HORIZONTAL_INSET_PX * 2.0).max(1.0);
    let scale = drawable / layout.content_width.max(1.0);
    let project_x = |x: f32| PROJECTED_HORIZONTAL_INSET_PX + x * scale;
    let content_inset = style.spacing.table_cell_x * zoom;
    let mut cursor = 0.0;
    let mut separators = SmallVec::with_capacity(layout.column_widths.len() + 1);
    separators.push(project_x(0.0));
    let columns = layout
        .column_widths
        .iter()
        .map(|width| {
            let start_x = cursor;
            let end_x = cursor + width;
            cursor = end_x;
            separators.push(project_x(end_x));
            ProjectedTableColumn {
                start_x: project_x(start_x),
                end_x: project_x(end_x),
                content_start_x: project_x((start_x + content_inset).min(end_x)),
                content_end_x: project_x((end_x - content_inset).max(start_x)),
            }
        })
        .collect();
    ProjectedTable {
        columns,
        separators,
    }
}

pub(crate) fn build_table_styles(
    text: &dyn TextSnapshot,
    blocks: &BlockArena,
) -> HashMap<BlockId, TableRowProjection> {
    let rows = blocks
        .nodes()
        .iter()
        .map(|node| matches!(node.kind, BlockKind::TableRow).then_some(node.content));
    project_tables(text, DocumentFormat::Org, rows)
}

pub(crate) fn build_markdown_table_styles(
    text: &dyn TextSnapshot,
    blocks: &[MarkdownBlock],
) -> HashMap<BlockId, TableRowProjection> {
    let rows = blocks
        .iter()
        .map(|block| matches!(block.kind, MarkdownKind::TableRow).then_some(block.source));
    project_tables(text, DocumentFormat::Markdown, rows)
}

fn project_tables(
    text: &dyn TextSnapshot,
    format: DocumentFormat,
    rows: impl Iterator<Item = Option<ByteRange>>,
) -> HashMap<BlockId, TableRowProjection> {
    let mut rows = rows.enumerate();
    let mut tables = HashMap::new();
    while let Some((start, row)) = rows.next() {
        let Some(first) = row else { continue };
        // A non-table block ends this group. Enumeration preserves the next group's source ID.
        let ranges = std::iter::once(first).chain(rows.by_ref().map_while(|(_, range)| range));
        let group_id = start as BlockId;
        tables.extend((group_id..).zip(project_table_rows(text, format, group_id, ranges)));
    }
    tables
}

fn project_table_rows(
    text: &dyn TextSnapshot,
    format: DocumentFormat,
    group_id: BlockId,
    rows: impl Iterator<Item = ByteRange>,
) -> impl Iterator<Item = TableRowProjection> {
    let mut widths = Vec::new();
    let mut alignments = None;
    let mut parsed = Vec::new();
    for range in rows {
        let source = text.copy_range(range);
        let line = source_table::parse_line(&source, format);
        widths.resize(widths.len().max(line.cells.len()), 1);
        if line.separator && alignments.is_none() {
            alignments = Some(
                line.cells
                    .iter()
                    .map(|cell| cell.separator_alignment.alignment())
                    .collect::<Vec<_>>(),
            );
        }
        let cells = line
            .cells
            .into_iter()
            .zip(&mut widths)
            .map(|(cell, width)| {
                if !line.separator {
                    let display = parse_document_inline(format, &source[cell.text_range.clone()]);
                    *width = (*width)
                        .max(UnicodeWidthStr::width(display.text.as_str()))
                        .min(MAX_COLUMN_WIDTH);
                }
                TableCell {
                    text_range: cell.text_range,
                    align_right: format == DocumentFormat::Org && cell.align_right,
                }
            })
            .collect::<Arc<[_]>>();
        parsed.push((line.separator, cells));
    }
    let mut alignments = alignments.unwrap_or_default();
    alignments.resize(widths.len(), Alignment::Left);
    let table = Arc::new(TableRenderProjection {
        row_count: parsed.len(),
        group_id,
        format,
        header: source_table::TableHeader::from_separators(
            format,
            parsed.iter().map(|(separator, _)| *separator),
        ),
        columns: widths
            .into_iter()
            .zip(alignments)
            .map(|(width_chars, alignment)| TableColumnSpec {
                width_chars,
                alignment,
            })
            .collect::<Arc<[_]>>(),
    });
    parsed
        .into_iter()
        .enumerate()
        .map(move |(index, (separator, cells))| TableRowProjection {
            displays: Arc::default(),
            table: table.clone(),
            cells,
            separator,
            index,
        })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_table_row(
    source: &str,
    projection: &TableRowProjection,
    layout: &ReadingTableLayout,
    zoom: f32,
    row_id: usize,
    horizontal_scroll: Option<&ScrollHandle>,
    style: super::PreviewStyle,
    interaction: Option<&ReadingInteraction>,
) -> Div {
    let palette = style.palette;
    let ruled = style.uses_editor_style;
    let last = projection.index + 1 == projection.table.row_count;
    use crate::theme::table_ink;
    let horizontal_rules = style.variants.table == super::style::TableVariant::HorizontalRules;
    if projection.separator {
        if ruled {
            return div()
                .w_full()
                .h(px(1.))
                .bg(rgb(palette.accent).alpha(table_ink::HEADER));
        }
        return div()
            .w_full()
            .h(px(if horizontal_rules { 1.0 } else { 2.0 }))
            .bg(rgb(if horizontal_rules {
                palette.border_strong
            } else {
                palette.border
            }));
    }
    let displays = projection.display_cell_runs(source);
    let selection = interaction.and_then(|interaction| {
        let text_len = displays
            .iter()
            .map(|display| display.text.len())
            .sum::<usize>()
            + displays.len().saturating_sub(1);
        reading_row_selection(interaction, row_id, text_len)
    });
    let search_row = interaction
        .filter(|i| !i.search_ranges.is_empty())
        .and_then(|i| i.document.projection.source_row(row_id));
    let mut text_offset = 0;
    let mut elements: Vec<AnyElement> = Vec::with_capacity(projection.columns().len());
    for (index, (column, display)) in projection.columns().iter().zip(displays).enumerate() {
        let width_px = layout.column_widths[index];
        let cell = projection.cells.get(index);
        let align_right =
            column.alignment == Alignment::Right || cell.is_some_and(TableCell::align_right);
        let text_len = display.text.len();
        let styled = styled_inline_runs(display.text.clone(), display.inline_spans.clone(), style);
        let cell_text = if let Some(interaction) = interaction {
            let selection =
                reading_segment_selection(selection.clone(), text_offset..text_offset + text_len);
            let search_ranges = if let (Some(row), Some(cell)) = (&search_row, cell) {
                let raw = cell.text(source);
                let segments = super::display_map::exact_source_segments(
                    raw,
                    raw,
                    &display.text,
                    &display.inline_spans,
                    row.content.range.start.0 + cell.text_range.start as u64,
                );
                reading_search_ranges(
                    &interaction.search_ranges,
                    interaction.search_current,
                    &segments,
                )
            } else {
                Vec::new()
            };
            SelectableReadingText::new(
                format!("reading-table-cell-{row_id}-{index}"),
                styled,
                interaction.panel.clone(),
                row_id,
                selection,
            )
            .with_text_offset(text_offset)
            .with_inline_fonts(display, style, zoom, index + 1)
            .with_search_ranges(search_ranges)
            .restrict_drag_to_bounds()
            .with_links(display.inline_spans.clone(), interaction)
            .into_any_element()
        } else {
            super::view::inline_text::ReadingText::inline(styled, display, style, zoom)
                .into_any_element()
        };
        let right_rule = projection.has_right_rule(index, style);
        let content_width = projection.content_width(layout, index, zoom, style);
        let content = div()
            .w(px(content_width))
            .whitespace_normal()
            .when(column.alignment == Alignment::Center, |element| {
                element.text_center()
            })
            .when(align_right, |element| element.text_right())
            .child(cell_text);
        elements.push(
            div()
                .w(px(width_px))
                .min_w_0()
                .flex_none()
                .overflow_hidden()
                .whitespace_normal()
                .px(px(style.spacing.table_cell_x * zoom))
                .py(px(style.spacing.table_cell_y * zoom))
                .flex()
                .flex_col()
                .items_start()
                .when(right_rule, |element| {
                    element.border_r_1().border_color(if ruled {
                        rgb(palette.accent).alpha(table_ink::COLUMN)
                    } else {
                        rgb(palette.border)
                    })
                })
                .child(content)
                .into_any(),
        );
        text_offset += text_len + usize::from(index + 1 < projection.columns().len());
    }
    let table = div()
        .w(px(layout.content_width + TABLE_FRAME_WIDTH_PX))
        .flex_none()
        .flex()
        .items_stretch()
        .when(!horizontal_rules && !ruled, |element| {
            element.border_l_1().border_r_1()
        })
        .border_b_1()
        .when(projection.is_first(), |element| element.border_t_1())
        .border_color(rgb(if horizontal_rules {
            palette.border_strong
        } else {
            palette.border
        }))
        .when(ruled, |e| {
            e.border_b(px(if last {
                2.
            } else if projection.is_header() {
                0.
            } else {
                1.
            }))
            .when(projection.is_first(), |e| e.border_t_2())
            .border_color(if last || projection.is_first() {
                rgb(palette.accent).alpha(table_ink::EDGE)
            } else {
                rgb(palette.foreground).alpha(table_ink::BODY)
            })
        })
        .when(projection.is_header() && !ruled, |element| {
            element
                .bg(rgb(palette.surface))
                .font_weight(gpui::FontWeight::SEMIBOLD)
        })
        .when(horizontal_rules, |element| {
            element.hover(|hover| hover.bg(rgb(palette.hover)))
        })
        .text_size(px(style.typography.relative_size(1.0, 12.0) * zoom))
        .line_height(px(style.typography.relative_line_height(3.0, 18.0) * zoom))
        .text_color(rgb(if ruled && projection.is_header() {
            palette.accent
        } else {
            palette.foreground
        }))
        .children(elements);
    super::view::scroll_block_row(table, row_id, layout.overflow, horizontal_scroll)
}

/// Resolve against GPUI's measured list after prepaint, including wheel and minimap scrolls.
pub(super) fn sticky_header(
    state: &super::ReadingRenderState,
    available_width: f32,
    gutter: f32,
    style: super::PreviewStyle,
) -> impl IntoElement + use<> {
    let list = state.list_state.clone();
    let visible = state.visible_rows.clone();
    let doc = state.document.clone();
    let handles = state.block_scroll_handles.clone();
    let zoom = state.zoom;
    gpui::canvas(
        move |viewport, window, cx| {
            let offset = list.logical_scroll_top();
            let map = doc.display_map.as_ref()?;
            let row = *visible.get(offset.item_ix)?;
            let projection = map.table_projection(row)?;
            let pinned = projection.table.header.pinned_len();
            if pinned == 0 {
                return None;
            }
            let group = projection.group_id();
            let belongs = |row: usize| {
                map.table_projection(row)
                    .is_some_and(|r| r.group_id() == group)
            };
            let start = visible[..offset.item_ix].partition_point(|&r| !belongs(r));
            let end = offset.item_ix + visible[offset.item_ix..].partition_point(|&r| belongs(r));
            let rows = &visible[start..end];
            if pinned >= rows.len()
                || (start == offset.item_ix
                    && offset.offset_in_item <= px(map.layout(row, style).margin_top * zoom))
                || px(projection.table.header.rows as f32
                    * style.typography.body_line_height
                    * zoom)
                    >= viewport.size.height
            {
                return None;
            }
            let last = *rows.last()?;
            let mut after = map.layout(last, style).scaled(zoom).margin_bottom;
            if end == visible.len() && last + 1 < doc.projection.rows.len() {
                after += style.spacing.content_padding_bottom * zoom;
            }
            let bottom = list
                .bounds_for_item(end - 1)
                .map_or(viewport.bottom(), |b| b.bottom() - px(after));
            let layout = map.reading_table_layout(row, available_width, zoom, style)?;
            let mut header = div().w_full().bg(rgb(style.palette.background));
            for &r in &rows[..pinned] {
                header = header.child(render_table_row(
                    &map.runs(r).text,
                    map.table_projection(r)?,
                    &layout,
                    zoom,
                    r,
                    handles.get(&group),
                    style,
                    None,
                ));
            }
            let width = px(available_width)
                .min((viewport.size.width - px(style.spacing.horizontal_padding)).max(px(0.)));
            crate::components::sticky_table_header::StickyTableHeader::prepare(
                viewport,
                viewport.center().x + px(gutter * 0.5) - width * 0.5
                    ..viewport.center().x + px(gutter * 0.5) + width * 0.5,
                bottom,
                header,
                None,
                window,
                cx,
            )
        },
        |_, header, window, cx| {
            if let Some(mut header) = header {
                header.paint(window, cx);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use crate::{
        document::{DocumentSnapshot, TextSnapshot},
        preview::{DocumentFormat, markdown::parse_markdown, parse_document_inline},
    };

    use super::{
        Alignment, CELL_PADDING_PX, CELL_WIDTH_PX, PIPE_WIDTH_PX, build_markdown_table_styles,
        project_table_rows, test_table_projection,
    };

    fn base_style() -> crate::preview::PreviewStyle {
        *crate::preview::preview_style(crate::preview::PreviewStyleId::Base)
    }

    fn project_row(source: &str, format: DocumentFormat) -> super::TableRowProjection {
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
        let range = snapshot
            .line_content_range(crate::document::LineIndex(0))
            .unwrap();
        project_table_rows(&snapshot, format, 0, std::iter::once(range))
            .next()
            .unwrap()
    }

    #[test]
    fn preserves_per_cell_org_alignment() {
        let source = "| apple |       42 |    score |";
        let cells = project_row(source, DocumentFormat::Org).cells;
        assert_eq!(cells[0].text(source), "apple");
        assert_eq!(cells[1].text(source), "42");
        assert_eq!(cells[2].text(source), "score");
        assert!(!cells[0].align_right);
        assert!(cells[1].align_right);
        assert!(cells[2].align_right);
    }

    #[test]
    fn cell_ranges_preserve_unicode_boundaries_without_copying_text() {
        let source = "  | 中文 | e\u{301} | 🦀 |  \n";
        let cells = project_row(source, DocumentFormat::Org).cells;
        assert_eq!(cells[0].text(source), "中文");
        assert_eq!(cells[1].text(source), "e\u{301}");
        assert_eq!(cells[2].text(source), "🦀");
    }

    #[test]
    fn recognizes_standard_separator() {
        assert!(
            project_row("|----------+-----------------------|", DocumentFormat::Org).is_separator()
        );
    }

    #[test]
    fn parses_markdown_separator_columns_and_alignment() {
        let row = project_row("| :--- | :---: | ---: |", DocumentFormat::Markdown);
        let alignments: Vec<_> = row
            .columns()
            .iter()
            .map(|column| column.alignment)
            .collect();
        assert_eq!(
            alignments,
            vec![Alignment::Left, Alignment::Center, Alignment::Right]
        );
    }

    #[test]
    fn inline_literal_pipes_do_not_split_reading_table_cells() {
        let markdown = "| 表格 | 显示 `|` 和分隔行，后面的内容不能丢失 |";
        let cells = project_row(markdown, DocumentFormat::Markdown).cells;
        assert_eq!(cells.len(), 2);
        assert_eq!(
            cells[1].text(markdown),
            "显示 `|` 和分隔行，后面的内容不能丢失"
        );
        assert_eq!(
            parse_document_inline(DocumentFormat::Markdown, cells[1].text(markdown)).text,
            "显示 | 和分隔行，后面的内容不能丢失"
        );

        let org = "| 表格 | 显示 =|= 和分隔行，后面的内容不能丢失 |";
        let cells = project_row(org, DocumentFormat::Org).cells;
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[1].text(org), "显示 =|= 和分隔行，后面的内容不能丢失");
    }

    #[test]
    fn resolved_geometry_is_derived_from_the_same_columns_as_preview() {
        let projection = test_table_projection();
        let resolved = projection.resolve();
        let source = "|apple|42|";
        assert_eq!(projection.cells()[0].text(source), "apple");
        assert_eq!(projection.cells()[1].text(source), "42");
        assert_eq!(resolved.columns.len(), 2);
        assert_eq!(resolved.columns[0].start_x, PIPE_WIDTH_PX);
        assert_eq!(
            resolved.columns[0].end_x,
            PIPE_WIDTH_PX + 5.0 * CELL_WIDTH_PX + CELL_PADDING_PX
        );
        assert_eq!(
            resolved.width,
            PIPE_WIDTH_PX * 3.0 + (5.0 + 8.0) * CELL_WIDTH_PX + CELL_PADDING_PX * 2.0
        );
    }

    #[test]
    fn rows_share_one_table_projection_but_separate_groups_do_not() {
        let snapshot = DocumentSnapshot::from_utf8(
            b"| name | value |\n| --- | ---: |\n| a | 42 |\n\n| x | y |\n| --- | --- |\n".to_vec(),
        )
        .expect("valid fixture");
        let (blocks, _) = parse_markdown(&snapshot);
        let rows = build_markdown_table_styles(&snapshot, &blocks);

        assert!(std::sync::Arc::ptr_eq(&rows[&0].table, &rows[&1].table));
        assert!(std::sync::Arc::ptr_eq(&rows[&1].table, &rows[&2].table));
        assert!(!std::sync::Arc::ptr_eq(&rows[&2].table, &rows[&4].table));
    }

    #[test]
    fn equal_columns_do_not_hide_a_row_geometry_change() {
        let text = b"| A |\n| --- |\n| B |\n| C |";
        let snapshot = DocumentSnapshot::from_utf8(text.to_vec()).unwrap();
        let (blocks, _) = parse_markdown(&snapshot);
        let rows = build_markdown_table_styles(&snapshot, &blocks);
        assert!(!rows[&0].same_geometry(&rows[&2]));
        assert!(!rows[&1].same_geometry(&rows[&2]));
        assert!(rows[&2].same_geometry(&rows[&3]));
    }

    #[test]
    fn reading_table_marks_header_and_wraps_only_when_width_requires_it() {
        let long = "semantic reading content ".repeat(12);
        let source = format!("| Name | Description |\n| :--- | :--- |\n| Ada | {long} |\n");
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
        let (blocks, _) = parse_markdown(&snapshot);
        let rows = build_markdown_table_styles(&snapshot, &blocks);

        assert!(rows[&0].is_header());
        assert!(rows[&1].is_separator());
        assert!(!rows[&2].is_header());
        let body_source = snapshot.copy_range(blocks[2].source);
        assert!(rows[&2].estimated_line_count(&body_source, 220.0, 1.0, base_style()) > 1);
        assert_eq!(
            rows[&2].estimated_line_count(&body_source, 4_000.0, 1.0, base_style()),
            1
        );
    }

    #[test]
    fn ultra_wide_cells_are_bounded_in_shared_geometry() {
        let source = format!("| {} | value |\n| --- | --- |\n", "x".repeat(10_000));
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
        let (blocks, _) = parse_markdown(&snapshot);
        let rows = build_markdown_table_styles(&snapshot, &blocks);
        let resolved = rows[&0].resolve();

        assert!(
            resolved.width < 1_000.0,
            "resolved width: {}",
            resolved.width
        );
        assert!(
            rows[&0].estimated_line_count(source.lines().next().unwrap(), 320.0, 1.0, base_style())
                > 100
        );
    }

    #[test]
    fn reading_columns_fill_the_viewport_without_flex_reallocation() {
        let projection = test_table_projection();
        let layout = projection
            .table
            .resolve_for_viewport(480.0, 1.0, base_style());

        assert!(!layout.overflow);
        assert!((layout.column_widths.iter().sum::<f32>() - 480.0).abs() < 0.01);
        assert_eq!(layout.column_widths.len(), 2);
        assert!(layout.column_widths.iter().all(|width| *width > 0.0));
    }

    #[test]
    fn many_columns_overflow_as_one_table_instead_of_collapsing_cells() {
        let header = (0..24)
            .map(|index| format!("column-{index}"))
            .collect::<Vec<_>>()
            .join(" | ");
        let separator = std::iter::repeat_n("---", 24)
            .collect::<Vec<_>>()
            .join(" | ");
        let source = format!("| {header} |\n| {separator} |\n");
        let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
        let (blocks, _) = parse_markdown(&snapshot);
        let rows = build_markdown_table_styles(&snapshot, &blocks);
        let layout = rows[&0]
            .table
            .resolve_for_viewport(320.0, 1.0, base_style());

        assert!(layout.overflow);
        assert!(layout.content_width > 320.0);
        assert_eq!(layout.column_widths.len(), 24);
        assert!(layout.column_widths.iter().all(|width| *width >= 50.0));
    }

    #[test]
    fn long_cjk_and_unbroken_urls_wrap_inside_their_cells() {
        let source = concat!(
            "| 类型 | 内容 |\n",
            "| --- | --- |\n",
            "| 中文 | 这是没有空格但必须在单元格内部换行的很长中文内容 |\n",
            "| URL | https://example.com/one/very/long/unbroken/path/that/must/wrap |\n",
        );
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
        let (blocks, _) = parse_markdown(&snapshot);
        let rows = build_markdown_table_styles(&snapshot, &blocks);

        let cjk = snapshot.copy_range(blocks[2].source);
        let url = snapshot.copy_range(blocks[3].source);
        assert!(rows[&2].estimated_line_count(&cjk, 240.0, 1.0, base_style()) > 1);
        assert!(rows[&3].estimated_line_count(&url, 240.0, 1.0, base_style()) > 1);
    }
}
