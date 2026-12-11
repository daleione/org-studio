//! Source table shaping and geometry shared by the editor and minimap.
use std::{ops::Range, sync::Arc};

use gpui::{Bounds, Pixels, Point, TextRun, WrappedLine, point, px};

use super::{
    DisplayTextPosition,
    org_commands::{TableColumns, TableRowKind},
    position_in_wrapped_line, syntax,
};
use crate::document::TextProjection;
use crate::document::{Bias, DocumentFormat};
use crate::org_semantic::display::{InlineDisplayContext, OrgDisplayOptions, project_inline};
use crate::theme::table_ink;

mod metrics;
mod shaper;
pub(super) use metrics::{TableColumnMetrics, TableGeometryCache};
pub(super) use shaper::ReadOnlyTableShaper;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TableRuleInk {
    Accent(f32),
    BodyDivider,
}

impl TableRuleInk {
    pub(super) fn resolve(self, accent: u32, foreground: u32) -> (u32, f32) {
        match self {
            Self::Accent(opacity) => (accent, opacity),
            Self::BodyDivider => (foreground, table_ink::BODY),
        }
    }
}

/// Edges belong to document rows, including when just the middle of a table is visible.
#[derive(Clone, Copy, Debug)]
pub(super) struct RuledTableRow {
    pub(super) first: bool,
    pub(super) kind: TableRowKind,
    pub(super) last: bool,
}

impl RuledTableRow {
    pub(super) const EDGE: f32 = 2.;
    pub(super) const DIVIDER: f32 = 1.;

    /// The horizontal rule's ink, relative to the separator's text origin.
    pub(super) fn separator_band(line_height: Pixels) -> Range<Pixels> {
        let top = (line_height - px(Self::DIVIDER)) / 2.;
        top..top + px(Self::DIVIDER)
    }

    pub(super) fn rules(
        self,
        table: &TableVisualLayout,
        origin: Point<Pixels>,
        extent: Range<Pixels>,
        line_height: Pixels,
        mut emit: impl FnMut(Bounds<Pixels>, TableRuleInk),
    ) {
        let mut centers = table.rule_centers(origin.x);
        let (Some(left), Some(right)) = (centers.next(), centers.next_back()) else {
            return;
        };
        let top = extent.start;
        let height = extent.end - top;
        let edge = px(Self::EDGE);
        let divider = px(Self::DIVIDER);
        let mut line = |x, y, width, height, ink| {
            emit(Bounds::new(point(x, y), gpui::size(width, height)), ink);
        };
        for x in centers {
            line(
                x - px(0.5),
                top,
                px(1.),
                height,
                TableRuleInk::Accent(table_ink::COLUMN),
            );
        }
        if self.first {
            line(
                left,
                top,
                right - left,
                edge,
                TableRuleInk::Accent(table_ink::EDGE),
            );
        }
        if self.kind == TableRowKind::Separator {
            let band = Self::separator_band(line_height);
            line(
                left,
                origin.y + band.start,
                right - left,
                band.end - band.start,
                TableRuleInk::Accent(table_ink::HEADER),
            );
        }
        if matches!(self.kind, TableRowKind::Body { follows_body: true }) {
            // Anchor the divider to the content row, even when a fold clips its top.
            let start = origin.y.max(top);
            let end = (origin.y + divider).min(extent.end);
            if start < end {
                line(
                    left,
                    start,
                    right - left,
                    end - start,
                    TableRuleInk::BodyDivider,
                );
            }
        }
        if self.last {
            line(
                left,
                extent.end - edge,
                right - left,
                edge,
                TableRuleInk::Accent(table_ink::EDGE),
            );
        }
    }

    /// Leave the same space from either face of a horizontal rule to its neighboring text box.
    pub(super) fn apply_metrics(self, metrics: &mut syntax::BlockMetrics) {
        let gap = (metrics.line_height * 0.25).round();
        if self.first {
            metrics.before += Self::EDGE + gap;
        }
        if self.last {
            metrics.after += Self::EDGE + gap;
        }
        if self.kind == TableRowKind::Separator {
            metrics.line_height = gap * 2. + Self::DIVIDER;
        }
    }

    pub(super) fn for_line(
        style: crate::settings::EditorTableStyle,
        columns: &TableColumns,
        range: crate::document::ByteRange,
        line: crate::document::LineIndex,
    ) -> Option<Self> {
        (style == crate::settings::EditorTableStyle::Ruled).then(|| Self {
            first: range.start == columns.source_range.start,
            kind: columns.row_kind(line),
            last: range.end == columns.source_range.end,
        })
    }
}

/// Reserve room after the final pipe in the editor and its minimap.
pub(super) fn editor_table_width(available: Pixels) -> Pixels {
    (available - px(2.)).max(px(1.))
}

#[derive(Default)]
pub(super) struct TableLayoutOptions<'a> {
    pub(super) delimiters: Option<Vec<usize>>,
    pub(super) objects: &'a [crate::math::FormulaObject],
    pub(super) line_height: f32,
    pub(super) wrap_width: Option<Pixels>,
    pub(super) preferred_widths_em: Option<&'a [f32]>,
    pub(super) ruled: Option<RuledTableRow>,
    pub(super) resized: bool,
    pub(super) caret: Option<usize>,
    pub(super) display_options: OrgDisplayOptions,
    pub(super) reveal: &'a [Range<usize>],
}

pub(super) struct TableVisualFragment {
    pub(super) preview_runs: Vec<TextRun>,
    pub(super) display_range: Range<usize>,
    pub(super) content_range: Range<usize>,
    pub(super) x: Pixels,
    pub(super) width: Pixels,
    pub(super) layout: WrappedLine,
    pub(super) formula_layout: Option<crate::document_preview::inline::InlineLayout>,
    pub(super) delimiter: bool,
    // Separator glyphs are shortened to fit the column, while their source stays intact.
    pub(super) scaled_source: bool,
    projection: Option<TextProjection>,
}

impl TableVisualFragment {
    fn local_index(&self, index: usize) -> usize {
        let local = index.clamp(self.content_range.start, self.content_range.end)
            - self.content_range.start;
        self.projection
            .as_ref()
            .map_or(local, |projection| projection.source_to_display(local))
    }

    fn position(&self, index: usize, line_height: Pixels, bias: Bias) -> Point<Pixels> {
        if self.scaled_source {
            let fraction = index.saturating_sub(self.display_range.start) as f32
                / self.display_range.len().max(1) as f32;
            return point(self.x + self.width * fraction, Pixels::ZERO);
        }
        let local = self.local_index(index);
        if let Some(layout) = &self.formula_layout {
            return point(self.x, Pixels::ZERO)
                + layout.position_for_index(local).unwrap_or_default();
        }
        let position =
            position_in_wrapped_line(&self.layout, local, line_height, bias).unwrap_or_default();
        point(self.x + position.x, position.y)
    }

    fn closest_index(&self, position: Point<Pixels>, line_height: Pixels) -> usize {
        if self.scaled_source {
            let fraction =
                (f32::from(position.x - self.x) / f32::from(self.width).max(1.)).clamp(0., 1.);
            return self.display_range.start
                + (fraction * self.display_range.len() as f32).round() as usize;
        }
        if let Some(layout) = &self.formula_layout {
            return self.content_range.start
                + layout
                    .index_for_position(position - point(self.x, Pixels::ZERO))
                    .unwrap_or_else(|i| i);
        }
        let last_y = line_height * self.layout.wrap_boundaries().len();
        let local = self
            .layout
            .closest_index_for_position(
                point(position.x - self.x, position.y.clamp(Pixels::ZERO, last_y)),
                line_height,
            )
            .unwrap_or_else(|index| index);
        let local = self
            .projection
            .as_ref()
            .map_or(local, |projection| projection.display_to_source(local));
        self.content_range.start + local.min(self.content_range.len())
    }
}

pub(crate) struct TableVisualLayout {
    pub(super) fragments: Vec<TableVisualFragment>,
    pub(super) formula_height: Option<Pixels>,
    pub(super) width: Pixels,
    len: usize,
    pub(super) visual_rows: usize,
    pub(super) column_widths: Vec<Pixels>,
    pub(super) column_layout: bool,
    pub(super) ruled: Option<RuledTableRow>,
    revealed_delimiter: Option<usize>,
    pub(super) metrics: Arc<TableColumnMetrics>,
}

impl TableVisualLayout {
    pub(super) fn rule_centers(
        &self,
        origin_x: Pixels,
    ) -> impl DoubleEndedIterator<Item = Pixels> + '_ {
        self.delimiters()
            .map(move |pipe| origin_x + pipe.x + pipe.width / 2.)
    }

    pub(super) fn delimiters(&self) -> impl DoubleEndedIterator<Item = &TableVisualFragment> {
        self.fragments.iter().filter(|fragment| fragment.delimiter)
    }

    /// Source delimiters continue down each wrapped line of their row.
    pub(super) fn painted_fragments(&self) -> impl Iterator<Item = (&TableVisualFragment, usize)> {
        self.fragments
            .iter()
            .filter(|f| !f.delimiter || self.shows_delimiter(f))
            .map(|f| {
                let repeats = if f.delimiter && self.ruled.is_none() {
                    self.visual_rows
                } else {
                    1
                };
                (f, repeats)
            })
    }

    pub(super) fn hides_glyph_at(&self, index: usize) -> bool {
        self.ruled.is_some_and(|row| {
            row.kind == TableRowKind::Separator || {
                let fragment = self.fragment_for_index(index);
                fragment.delimiter && !self.shows_delimiter(fragment)
            }
        })
    }

    pub(super) fn shows_delimiter(&self, fragment: &TableVisualFragment) -> bool {
        self.ruled.is_none() || self.revealed_delimiter == Some(fragment.display_range.start)
    }

    fn fragment_for_index(&self, index: usize) -> &TableVisualFragment {
        self.fragments
            .iter()
            .find(|fragment| {
                fragment.display_range.contains(&index)
                    || (self
                        .ruled
                        .is_some_and(|row| row.kind != TableRowKind::Separator)
                        && !fragment.delimiter
                        && fragment.display_range.end == index
                        && fragment.display_range.start > 0
                        && fragment.content_range.end == index
                        && !fragment.layout.text.ends_with(char::is_whitespace))
            })
            .unwrap_or_else(|| self.fragments.last().expect("tables contain delimiters"))
    }

    pub(super) fn position_for_index(&self, index: usize, line_height: Pixels) -> Point<Pixels> {
        self.position_for_index_with_bias(index, line_height, Bias::Right)
    }

    pub(super) fn position_for_index_with_bias(
        &self,
        index: usize,
        line_height: Pixels,
        bias: Bias,
    ) -> Point<Pixels> {
        let index = index.min(self.len);
        self.fragment_for_index(index)
            .position(index, line_height, bias)
    }

    pub(super) fn text_position(
        &self,
        index: usize,
        line_height: Pixels,
    ) -> DisplayTextPosition<'_> {
        let index = index.min(self.len);
        let fragment = self.fragment_for_index(index);
        let position = fragment.position(index, line_height, Bias::Right);
        let local = if fragment.scaled_source {
            fragment
                .layout
                .unwrapped_layout
                .index_for_x(position.x - fragment.x)
                .unwrap_or(fragment.layout.len())
        } else {
            fragment.local_index(index)
        };
        DisplayTextPosition {
            line: &fragment.layout,
            runs: &fragment.preview_runs,
            index: local,
            position,
            origin: if fragment.scaled_source {
                point(fragment.x, Pixels::ZERO)
            } else {
                position
                    - point(
                        fragment.layout.unwrapped_layout.x_for_index(local),
                        Pixels::ZERO,
                    )
            },
        }
    }

    pub(super) fn closest_index_for_position(
        &self,
        position: Point<Pixels>,
        line_height: Pixels,
    ) -> usize {
        self.fragments
            .iter()
            .min_by(|a, b| {
                let distance = |f: &TableVisualFragment| {
                    let right = f.x + f.width;
                    f32::from((f.x - position.x).max(position.x - right).max(Pixels::ZERO))
                };
                distance(a).total_cmp(&distance(b))
            })
            .map_or(0, |fragment| fragment.closest_index(position, line_height))
    }

    /// A click in a ruled cell's padding edits that field, including a zero-byte field.
    /// Keyboard navigation can still address every literal source space and delimiter.
    pub(super) fn pointer_index(
        &self,
        text: &str,
        position: Point<Pixels>,
        line_height: Pixels,
    ) -> usize {
        let index = self.closest_index_for_position(position, line_height);
        if self
            .ruled
            .is_none_or(|row| row.kind == TableRowKind::Separator)
        {
            return index;
        }
        let mut pipes = self.delimiters();
        let Some(mut left) = pipes.next() else {
            return index;
        };
        if position.x < left.x + left.width / 2. {
            return index.min(left.display_range.start);
        }
        for right in pipes {
            if position.x < right.x + right.width / 2. {
                let field = crate::document::table::editable_range(
                    text,
                    left.display_range.end..right.display_range.start,
                );
                return index.clamp(field.start, field.end);
            }
            left = right;
        }
        index.max(left.display_range.end)
    }

    /// A source range can occupy several columns with independent wrap positions.
    pub(super) fn range_bounds(
        &self,
        range: Range<usize>,
        line_height: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        let mut bounds = Vec::new();
        for fragment in self.fragments.iter() {
            let start = range.start.max(fragment.display_range.start);
            let end = range.end.min(fragment.display_range.end);
            if start >= end {
                continue;
            }
            let first = fragment.position(start, line_height, Bias::Right);
            let last = fragment.position(end, line_height, Bias::Left);
            let first_row = (first.y / line_height).round() as usize;
            let last_row = (last.y / line_height).round() as usize;
            for row in first_row..=last_row {
                let left = if row == first_row {
                    first.x
                } else {
                    fragment.x
                };
                let right = if row == last_row {
                    last.x
                } else {
                    fragment.x + fragment.width
                };
                if right > left {
                    bounds.push(Bounds::from_corners(
                        point(left, line_height * row),
                        point(right, line_height * (row + 1)),
                    ));
                }
            }
        }
        bounds
    }

    pub(super) fn shape(
        text: &gpui::SharedString,
        runs: &[TextRun],
        columns: &TableColumns,
        metrics: &Arc<TableColumnMetrics>,
        text_system: &gpui::WindowTextSystem,
        options: TableLayoutOptions<'_>,
    ) -> Option<Arc<TableVisualLayout>> {
        let TableLayoutOptions {
            objects,
            line_height,
            delimiters,
            wrap_width,
            preferred_widths_em,
            ruled,
            resized,
            caret,
            display_options,
            reveal,
        } = options;
        let mut delimiters = delimiters
            .unwrap_or_else(|| crate::document::table::delimiter_offsets(text, columns.format));
        // GFM permits either outer pipe to be omitted. Zero-byte edge fragments
        // give the native grid a border without consuming a character of source.
        let virtual_left = columns.format == DocumentFormat::Markdown
            && ruled.is_some()
            && !text.trim_start().starts_with('|');
        let virtual_right = columns.format == DocumentFormat::Markdown
            && ruled.is_some()
            && delimiters.last().copied() != text.trim_end().len().checked_sub(1);
        if virtual_left {
            delimiters.insert(0, 0);
        }
        if virtual_right {
            delimiters.push(text.len());
        }
        if delimiters.len() < 2 || columns.widths.is_empty() {
            return None;
        }
        let mut base = runs.first()?.clone();
        base.font = metrics.font.clone();
        base.len = 1;
        let font_size = metrics.font_size;
        let advance = |glyph: &str| {
            text_system
                .shape_line(
                    glyph.to_owned().into(),
                    font_size,
                    std::slice::from_ref(&base),
                    None,
                )
                .width()
        };
        let space = metrics.space_width;
        let pipe = metrics.pipe_width;
        let indent = text_system
            .shape_line(
                text[..delimiters[0]].to_owned().into(),
                font_size,
                &slice_text_runs(runs, 0..delimiters[0]),
                None,
            )
            .width();
        let preferred = preferred_widths_em.filter(|widths| {
            widths.len() == columns.widths.len()
                && widths.iter().all(|width| width.is_finite() && *width > 0.)
        });
        // An unformatted source rule can be much shorter than its actual cells.
        // Only a formatted or explicitly resized table expresses authored widths.
        let natural_grid = ruled.is_some() && !columns.aligned && !resized;
        let source_widths = columns.source_widths.as_ref().filter(|_| !natural_grid);
        let mut widths = preferred.map_or_else(
            || {
                source_widths.map_or_else(
                    || match columns.format {
                        DocumentFormat::Org if !natural_grid => metrics.raw_widths.clone(),
                        _ => metrics.natural_widths.clone(),
                    },
                    |widths| {
                        widths
                            .iter()
                            .zip(&columns.widths)
                            .enumerate()
                            .map(|(index, (width, natural))| {
                                metrics.column_width(index, *width, *natural)
                            })
                            .collect()
                    },
                )
            },
            |widths| widths.iter().map(|width| font_size * *width).collect(),
        );
        // Source spaces use normal glyph advances; only explicitly narrowed columns wrap them.
        for (column, width) in widths.iter_mut().enumerate() {
            if wrap_width.is_none() && preferred.is_none() {
                *width = (*width).max(match columns.format {
                    DocumentFormat::Org => metrics.raw_widths[column],
                    DocumentFormat::Markdown => metrics.natural_widths[column],
                });
            } else if preferred.is_none()
                && columns.format == DocumentFormat::Org
                && source_widths.is_none_or(|requested| requested[column] >= columns.widths[column])
            {
                *width = (*width).max(metrics.raw_widths[column]);
            }
        }
        let natural_width =
            indent + pipe * (columns.widths.len() + 1) + widths.iter().copied().sum::<Pixels>();
        let markdown = columns.format == DocumentFormat::Markdown;
        // Source mode leaves unformatted rows at their authored spacing.
        let column_layout = ruled.is_some()
            || columns.aligned
            || preferred.is_some()
            || resized && source_widths.is_some();
        let constrained = column_layout && wrap_width.is_some_and(|width| natural_width > width);
        if let Some(width) = wrap_width.filter(|_| constrained) {
            let budget = (width - indent - pipe * (columns.widths.len() + 1))
                .max(px(columns.widths.len() as f32));
            fit_columns(&mut widths, budget);
        }
        let separator = crate::document::table::is_separator(text);
        let revealed_delimiter = caret.and_then(|caret| {
            // At a structural caret position, show the actual pipe beside point.
            let index = caret.clamp(delimiters[0], *delimiters.last()?);
            match delimiters.binary_search(&index) {
                Ok(i) => Some(delimiters[i]),
                Err(i) if i > 0 && delimiters[i - 1] + 1 == caret => Some(delimiters[i - 1]),
                _ => None,
            }
        });
        let mut fragments = Vec::with_capacity(delimiters.len() * 2 + 1);
        let shape = |source: gpui::SharedString, source_runs: &[TextRun], width| {
            text_system
                .shape_text(source, font_size, source_runs, width, None)
                .ok()
                .and_then(|lines| lines.into_iter().next())
                .unwrap_or_default()
        };
        if delimiters[0] > 0 {
            let range = 0..delimiters[0];
            fragments.push(TableVisualFragment {
                preview_runs: slice_text_runs(runs, range.clone()),
                display_range: range.clone(),
                content_range: range.clone(),
                x: Pixels::ZERO,
                width: indent,
                layout: shape(
                    text[range.clone()].to_owned().into(),
                    &slice_text_runs(runs, range),
                    None,
                ),
                delimiter: false,
                scaled_source: false,
                projection: None,
                formula_layout: None,
            });
        }
        let mut x = indent;
        for (column, start) in delimiters.iter().copied().enumerate() {
            let virtual_edge =
                (virtual_left && column == 0) || (virtual_right && column + 1 == delimiters.len());
            let field_start = start + usize::from(!virtual_edge);
            let range = start..field_start;
            fragments.push(TableVisualFragment {
                preview_runs: slice_text_runs(runs, range.clone()),
                display_range: range.clone(),
                content_range: range.clone(),
                x,
                width: pipe,
                layout: shape(
                    text[range.clone()].to_owned().into(),
                    &slice_text_runs(runs, range),
                    None,
                ),
                delimiter: true,
                scaled_source: false,
                projection: None,
                formula_layout: None,
            });
            let end = delimiters.get(column + 1).copied().unwrap_or(text.len());
            let range = field_start..end;
            // Spaces after the closing pipe are outside the grid. Give them their
            // actual advances so a source caret there has a distinct position.
            let after_grid = ruled.is_some() && column + 1 == delimiters.len();
            let mut width = if after_grid && !range.is_empty() {
                advance(&text[range.clone()])
            } else {
                widths.get(column).copied().unwrap_or_default()
            };
            if !range.is_empty() || (ruled.is_some() && column + 1 < delimiters.len()) {
                let raw = &text[range.clone()];
                let padding = space.min(width / 4.);
                let content_width = (width - padding * 2.).max(gpui::px(1.));
                // Org moves point through real padding when backspacing in an empty field.
                // Preserve those stops even when a manually narrowed column scales them.
                let blank_field = ruled.is_some() && !separator && raw.bytes().all(|b| b == b' ');
                let trim_padding = column_layout
                    && !after_grid
                    && !blank_field
                    && (markdown
                        || (natural_grid
                            && !(raw.starts_with(char::is_whitespace)
                                && raw.ends_with(char::is_whitespace)))
                        || metrics
                            .raw_widths
                            .get(column)
                            .is_some_and(|raw| width < *raw));
                let content_range = if trim_padding {
                    let trimmed = raw.trim();
                    let start = range.start + raw.len() - raw.trim_start().len();
                    start..start + trimmed.len()
                } else {
                    range.clone()
                };
                let content = &text[content_range.clone()];
                let text_width = if separator || trim_padding {
                    content_width
                } else {
                    width.max(px(1.))
                };
                let cell_reveal = reveal
                    .iter()
                    .filter_map(|range| {
                        let start = range.start.max(content_range.start);
                        let end = range.end.min(content_range.end);
                        (start < end)
                            .then(|| start - content_range.start..end - content_range.start)
                    })
                    .collect::<Vec<_>>();
                let projection = (!separator)
                    .then(|| {
                        cell_projection(
                            content,
                            columns.format,
                            caret
                                .filter(|caret| content_range.contains(caret))
                                .map(|caret| caret - content_range.start),
                            display_options,
                            &cell_reveal,
                        )
                    })
                    .flatten();
                let source_runs = slice_text_runs(runs, content_range.clone());
                let mut preview_runs = match &projection {
                    Some(projection) => project_runs(&source_runs, projection),
                    None => source_runs,
                };
                let (layout, scaled_source) = if separator && column_layout {
                    let count = (f32::from(content_width) / f32::from(advance("-")))
                        .floor()
                        .max(1.) as usize;
                    let mut rule = "-".repeat(count);
                    if raw.trim().starts_with(':') {
                        rule.replace_range(..1, ":");
                    }
                    if raw.trim().ends_with(':') {
                        rule.replace_range(count - 1.., ":");
                    }
                    let mut run = base.clone();
                    run.len = rule.len();
                    (shape(rule.into(), &[run], None), true)
                } else {
                    (
                        shape(
                            projection
                                .as_ref()
                                .map_or_else(
                                    || content.to_owned(),
                                    |projection| projection.text.clone(),
                                )
                                .into(),
                            &preview_runs,
                            // Floating-point sums can round down an exact fit.
                            (column_layout && wrap_width.is_some() && !blank_field && !after_grid)
                                .then_some(text_width + px(0.01)),
                        ),
                        false,
                    )
                };
                let cell_objects = super::formulas::in_cell(objects, content_range.clone());
                let formula_layout = (!cell_objects.is_empty()).then(|| {
                    let mut rich = super::formulas::shape(
                        &layout.text,
                        &preview_runs,
                        &cell_objects,
                        f32::from(font_size),
                        line_height,
                        (column_layout && wrap_width.is_some()).then_some(text_width),
                        text_system,
                    );
                    rich.set_bounds(Bounds::new(Point::default(), rich.size));
                    rich
                });
                let width_of_content = formula_layout
                    .as_ref()
                    .map_or_else(|| layout.width(), |l| l.size.width);
                let scaled_source = scaled_source || (blank_field && layout.width() > width);
                if scaled_source {
                    let mut run = runs.first().cloned().unwrap_or_default();
                    run.len = layout.text.len();
                    preview_runs = vec![run];
                }
                if !column_layout {
                    width = width_of_content;
                }
                let alignment_offset =
                    if trim_padding && !separator && layout.wrap_boundaries().is_empty() {
                        use crate::document::table::ColumnAlignment;
                        let free = (text_width - width_of_content).max(Pixels::ZERO);
                        if markdown && ruled.is_some() {
                            match columns.alignments.get(column).copied().unwrap_or_default() {
                                ColumnAlignment::Left => Pixels::ZERO,
                                ColumnAlignment::Center => free / 2.,
                                ColumnAlignment::Right => free,
                            }
                        } else if raw.len() - raw.trim_start().len()
                            > raw.len() - raw.trim_end().len()
                        {
                            free
                        } else {
                            Pixels::ZERO
                        }
                    } else {
                        Pixels::ZERO
                    };
                fragments.push(TableVisualFragment {
                    preview_runs,
                    display_range: range,
                    content_range,
                    x: x + pipe
                        + if column_layout && (separator || trim_padding) {
                            padding
                        } else {
                            Pixels::ZERO
                        }
                        + alignment_offset,
                    width: if column_layout {
                        text_width - alignment_offset
                    } else {
                        width
                    },
                    layout,
                    formula_layout,
                    delimiter: false,
                    scaled_source,
                    projection,
                });
            }
            if !column_layout && let Some(column_width) = widths.get_mut(column) {
                *column_width = width;
            }
            if delimiters.get(column + 1).is_some() {
                x += pipe + width;
            }
        }
        let visual_rows = fragments
            .iter()
            .map(|fragment| {
                fragment.formula_layout.as_ref().map_or_else(
                    || fragment.layout.wrap_boundaries().len() + 1,
                    |l| l.line_starts.len(),
                )
            })
            .max()
            .unwrap_or(1);
        let formula_height = fragments
            .iter()
            .filter_map(|f| f.formula_layout.as_ref())
            .map(|f| f.line_height)
            .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        if let Some(height) = formula_height {
            for layout in fragments
                .iter_mut()
                .filter_map(|f| f.formula_layout.as_mut())
            {
                layout.line_height = height;
            }
        }
        let width = fragments
            .iter()
            .map(|fragment| fragment.x + fragment.width)
            .max()
            .unwrap_or_default();
        Some(Arc::new(TableVisualLayout {
            fragments,
            formula_height,
            width,
            len: text.len(),
            visual_rows,
            column_widths: widths,
            column_layout,
            ruled,
            revealed_delimiter,
            metrics: metrics.clone(),
        }))
    }
}

pub(super) fn cell_projection(
    source: &str,
    format: DocumentFormat,
    caret: Option<usize>,
    options: OrgDisplayOptions,
    reveal: &[Range<usize>],
) -> Option<TextProjection> {
    (format == DocumentFormat::Org)
        .then(|| {
            project_inline(
                source,
                options,
                InlineDisplayContext {
                    table: true,
                    caret,
                    reveal,
                    ..Default::default()
                },
            )
        })
        .filter(TextProjection::has_replacements)
}

fn project_runs(runs: &[TextRun], projection: &TextProjection) -> Vec<TextRun> {
    let mut offset = 0;
    runs.iter()
        .filter_map(|run| {
            let start = projection.source_to_display(offset);
            offset += run.len;
            let end = projection.source_to_display(offset);
            (start < end).then(|| {
                let mut run = run.clone();
                run.len = end - start;
                run
            })
        })
        .collect()
}

fn slice_text_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut sliced = Vec::new();
    let mut offset = 0usize;
    for run in runs {
        let run_range = offset..offset + run.len;
        let start = run_range.start.max(range.start);
        let end = run_range.end.min(range.end);
        if start < end {
            let mut run = run.clone();
            run.len = end - start;
            sliced.push(run);
        }
        offset = run_range.end;
        if offset >= range.end {
            break;
        }
    }
    sliced
}

/// Cap long columns equally, retaining short columns at their natural width.
fn fit_columns(widths: &mut [Pixels], budget: Pixels) {
    let mut sorted = widths.to_vec();
    sorted.sort_by(|a, b| f32::from(*a).total_cmp(&f32::from(*b)));
    let mut remaining = budget;
    for (index, width) in sorted.iter().enumerate() {
        let cap = remaining / (sorted.len() - index) as f32;
        if *width >= cap {
            for width in widths {
                *width = (*width).min(cap);
            }
            break;
        }
        remaining -= *width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_budget_preserves_short_columns_and_shares_remaining_space() {
        for (budget, expected) in [
            (300., [20., 80., 200.]),
            (180., [20., 80., 80.]),
            (100., [20., 40., 40.]),
            (30., [10., 10., 10.]),
        ] {
            let mut widths = [px(20.), px(80.), px(200.)];
            fit_columns(&mut widths, px(budget));
            assert_eq!(widths, expected.map(px));
        }
    }
}
