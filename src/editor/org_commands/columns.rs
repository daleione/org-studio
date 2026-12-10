//! Column measurements shared by source formatting, resizing and editor layout.
use super::{MIN_RESIZED_COLUMN_WIDTH, ParsedRow, aligned_row, table_rows_at};
use crate::document::{
    ByteRange, DocumentFormat, DocumentSnapshot, LineIndex, TextSnapshot, table as source_table,
};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::editor) enum TableStructure {
    Incomplete,
    /// A legal source row, including an empty field left behind by a split.
    IsolatedEmptyRow,
    Grid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::editor) enum TableRowKind {
    Header,
    Separator,
    Body { follows_body: bool },
}

pub(in crate::editor) struct TableColumns {
    pub(in crate::editor) format: DocumentFormat,
    pub(in crate::editor) widths: Vec<usize>,
    pub(in crate::editor) minimum_widths: Vec<usize>,
    pub(in crate::editor) source_widths: Option<Vec<usize>>,
    pub(in crate::editor) aligned: bool,
    pub(in crate::editor) alignments: Vec<source_table::ColumnAlignment>,
    first_line: LineIndex,
    header: source_table::TableHeader,
    row_kinds: Box<[TableRowKind]>,
    pub(in crate::editor) structure: TableStructure,
    pub(in crate::editor) expected_columns: usize,
    pub(in crate::editor) source_range: ByteRange,
    pub(in crate::editor) source_fingerprint: u64,
}

impl TableColumns {
    pub(in crate::editor) fn header_lines(&self) -> std::ops::Range<u64> {
        self.first_line.0..self.first_line.0 + self.header.pinned_len() as u64
    }

    pub(in crate::editor) fn row_kind(&self, line: LineIndex) -> TableRowKind {
        self.row_kinds[(line.0 - self.first_line.0) as usize]
    }
}

pub(in crate::editor) fn table_columns(
    snapshot: &DocumentSnapshot,
    line: u64,
    format: DocumentFormat,
) -> Option<TableColumns> {
    // Geometry covers the whole editing block, even while an outer pipe is missing.
    let table = (format == DocumentFormat::Markdown)
        .then(|| {
            snapshot
                .markdown_index()
                .table(snapshot.line_content_range(LineIndex(line)).ok()?)
        })
        .flatten();
    let (start, source_rows) = if let Some(range) = table {
        let first = snapshot.line_index_at(range.start).ok()?.0;
        let last = snapshot.line_index_at(range.end).ok()?.0;
        let rows = (first..=last)
            .map(|i| Some(snapshot.copy_range(snapshot.line_content_range(LineIndex(i)).ok()?)))
            .collect::<Option<Vec<_>>>()?;
        (first, rows)
    } else {
        table_rows_at(snapshot, line, |text| {
            let trimmed = text.trim();
            trimmed.starts_with('|')
                || (trimmed.ends_with('|')
                    && source_table::delimiter_offsets(text, format).len() > 1)
        })?
    };
    let mut rows = Vec::<ParsedRow>::with_capacity(source_rows.len());
    // A container marker before a Markdown table is document structure, not a cell.
    let mut complete = if let Some(table) = table {
        let first = snapshot.line_content_range(LineIndex(start)).ok()?;
        snapshot
            .copy_range(ByteRange {
                start: first.start,
                end: table.start,
            })
            .trim()
            .is_empty()
    } else {
        true
    };
    let mut edges = None;
    for text in &source_rows {
        let parsed = source_table::parse_line(text, format);
        let expected = rows
            .first()
            .map_or(parsed.cells.len(), |first| first.cells.len());
        // Missing a previously consistent boundary leaves the grid editable as source.
        // Tables authored without exterior pipes still have real interior cell boundaries.
        complete = complete
            && if table.is_some() {
                let boundaries = (parsed.opening_pipe, parsed.closing_pipe);
                *edges.get_or_insert(boundaries) == boundaries && parsed.cells.len() == expected
            } else {
                parsed.complete(text, expected)
            };
        rows.push(ParsedRow::from_line(text, parsed));
    }
    let columns = rows.iter().map(|row| row.cells.len()).max().unwrap_or(0);
    if columns == 0 {
        return None;
    }
    // A single row being edited must not redefine the rest of the grid.
    let expected_columns = if complete {
        columns
    } else {
        let mut frequencies = vec![0; columns + 1];
        for row in &rows {
            frequencies[row.cells.len()] += 1;
        }
        (1..=columns)
            .max_by_key(|&count| frequencies[count])
            .unwrap_or(columns)
    };
    let widths = table_widths(&rows, columns, format);
    let minimum_widths = minimum_table_widths(&rows, columns, format);
    // The source table dialect also accepts an unescaped pipe inside a code span.
    let has_header_rule = rows.get(1).is_some_and(|row| row.separator);
    let structure = if !complete
        || (format == DocumentFormat::Markdown
            && table.is_none()
            && rows.len() > 1
            && !has_header_rule)
    {
        TableStructure::Incomplete
    } else if matches!(rows.as_slice(), [row] if !row.separator && row.cells.iter().all(String::is_empty))
    {
        TableStructure::IsolatedEmptyRow
    } else {
        TableStructure::Grid
    };
    let aligned = source_rows_aligned(&source_rows, columns, format);
    let source_widths = source_table_widths(&source_rows, &rows, &widths, format, aligned);
    let source_range = ByteRange {
        start: snapshot.line_content_range(LineIndex(start)).ok()?.start,
        end: snapshot
            .line_content_range(LineIndex(start + rows.len() as u64 - 1))
            .ok()?
            .end,
    };
    let mut fingerprint = std::hash::DefaultHasher::new();
    source_rows.hash(&mut fingerprint);
    let header =
        source_table::TableHeader::from_separators(format, rows.iter().map(|row| row.separator));
    let row_kinds = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            if row.separator {
                TableRowKind::Separator
            } else if index < header.rows {
                TableRowKind::Header
            } else {
                TableRowKind::Body {
                    follows_body: index > header.rows && !rows[index - 1].separator,
                }
            }
        })
        .collect();
    let alignments = rows
        .get(1)
        .filter(|row| format == DocumentFormat::Markdown && row.separator)
        .map(|row| {
            row.separator_alignments
                .iter()
                .map(|a| a.alignment())
                .collect()
        })
        .unwrap_or_default();
    Some(TableColumns {
        alignments,
        format,
        widths,
        minimum_widths,
        source_widths,
        aligned,
        expected_columns,
        structure,
        first_line: LineIndex(start),
        header,
        row_kinds,
        source_range,
        source_fingerprint: fingerprint.finish(),
    })
}

pub(super) fn minimum_table_widths(
    rows: &[ParsedRow],
    columns: usize,
    format: DocumentFormat,
) -> Vec<usize> {
    let mut widths = vec![
        if format == DocumentFormat::Markdown {
            3
        } else {
            1
        };
        columns
    ];
    for row in rows {
        if row.separator && format == DocumentFormat::Markdown {
            for (index, alignment) in row.separator_alignments.iter().enumerate() {
                widths[index] = widths[index]
                    .max(3 + usize::from(alignment.left) + usize::from(alignment.right));
            }
        }
    }
    widths
}

pub(super) fn table_widths(
    rows: &[ParsedRow],
    columns: usize,
    format: DocumentFormat,
) -> Vec<usize> {
    let mut widths = minimum_table_widths(rows, columns, format);
    for row in rows.iter().filter(|row| !row.separator) {
        for (index, cell) in row.cells.iter().enumerate() {
            widths[index] = widths[index].max(source_table::text_width(cell, format));
        }
    }
    widths
}

/// Compare display columns, not byte offsets: Chinese text and escaped/literal pipes
/// must not make an otherwise aligned table look misaligned.
pub(super) fn source_rows_aligned(rows: &[String], columns: usize, format: DocumentFormat) -> bool {
    let positions = |row: &str| {
        let mut start = 0;
        let mut position = 0;
        source_table::delimiter_offsets(row, format)
            .into_iter()
            .map(|offset| {
                position += source_table::text_width(&row[start..offset], format);
                start = offset + 1;
                let current = position;
                position += 1;
                current
            })
            .collect::<Vec<_>>()
    };
    let Some((first, rest)) = rows.split_first() else {
        return false;
    };
    let first = positions(first);
    first.len() == columns + 1 && rest.iter().all(|row| positions(row) == first)
}

/// Recover serialized widths when all rows match the formatter's source shape.
/// This validates the widths; it does not establish an intent to wrap cells.
fn source_table_widths(
    source: &[String],
    rows: &[ParsedRow],
    natural: &[usize],
    format: DocumentFormat,
    aligned: bool,
) -> Option<Vec<usize>> {
    let columns = natural.len();
    let index = rows.iter().position(|row| row.separator).unwrap_or(0);
    let widths = source_row_widths(source.get(index)?, columns, format)?;
    // Short, unfinished fields must not be mistaken for a column resize.
    if widths
        .iter()
        .zip(natural)
        .any(|(width, natural)| *width < MIN_RESIZED_COLUMN_WIDTH && width < natural)
    {
        return None;
    }
    if !aligned {
        let canonical = source.iter().zip(rows).all(|(text, row)| {
            if row.cells.len() != columns {
                return false;
            }
            let cells = source_table::parse_line(text, format).cells;
            let alignment = cells
                .iter()
                .map(|cell| cell.align_right)
                .collect::<Vec<_>>();
            aligned_row(row, &widths, None, format, Some(&alignment)).0 == *text
        });
        if !canonical {
            return None;
        }
    }
    Some(widths)
}

fn source_row_widths(text: &str, columns: usize, format: DocumentFormat) -> Option<Vec<usize>> {
    let row = source_table::parse_line(text, format);
    if row.cells.len() != columns {
        return None;
    }
    row.cells
        .iter()
        .map(|cell| source_table::text_width(&text[cell.raw_range.clone()], format).checked_sub(2))
        .collect()
}

pub(super) fn formatting_widths(
    source: &[String],
    rows: &[ParsedRow],
    columns: usize,
    format: DocumentFormat,
    aligned: bool,
) -> Vec<usize> {
    let mut widths = table_widths(rows, columns, format);
    let authored = rows
        .iter()
        .position(|row| row.separator)
        .and_then(|index| source_row_widths(&source[index], columns, format))
        .or_else(|| source_table_widths(source, rows, &widths, format, aligned));
    if let Some(authored) = authored {
        for (width, authored) in widths.iter_mut().zip(authored) {
            *width = (*width).max(authored);
        }
    }
    widths
}
