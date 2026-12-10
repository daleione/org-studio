use std::ops::Range;

use unicode_width::UnicodeWidthStr;

use super::DocumentFormat;
use crate::org_semantic::display::{InlineDisplayContext, OrgDisplayOptions, project_inline};

/// Table padding counts the same inline text shown by the editor, while
/// keeping the original source available for editing and copying.
pub(crate) fn text_width(source: &str, format: DocumentFormat) -> usize {
    let projection = (format == DocumentFormat::Org).then(|| {
        project_inline(
            source,
            OrgDisplayOptions::default(),
            InlineDisplayContext {
                table: true,
                ..Default::default()
            },
        )
    });
    let text = projection
        .as_ref()
        .map_or(source, |projection| projection.text.as_str());
    text.split('\t').map(UnicodeWidthStr::width).sum::<usize>()
        + text.bytes().filter(|byte| *byte == b'\t').count() * 4
}

/// Org permits multiple header rows. Markdown requires the delimiter on row two.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TableHeader {
    pub(crate) rows: usize,
    has_body: bool,
}

impl TableHeader {
    pub(crate) fn from_separators(
        format: DocumentFormat,
        mut separators: impl Iterator<Item = bool>,
    ) -> Self {
        let rows = separators
            .position(|separator| separator)
            .filter(|&index| format == DocumentFormat::Org || index == 1)
            .unwrap_or(0);
        Self {
            rows,
            has_body: rows > 0 && separators.any(|separator| !separator),
        }
    }

    /// The pinned copy includes the rule beneath the last header row.
    pub(crate) fn pinned_len(self) -> usize {
        if self.has_body { self.rows + 1 } else { 0 }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SeparatorAlignment {
    pub(crate) left: bool,
    pub(crate) right: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ColumnAlignment {
    #[default]
    Left,
    Center,
    Right,
}

impl SeparatorAlignment {
    pub(crate) fn alignment(self) -> ColumnAlignment {
        match (self.left, self.right) {
            (true, true) => ColumnAlignment::Center,
            (false, true) => ColumnAlignment::Right,
            _ => ColumnAlignment::Left,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParsedTableCell {
    pub(crate) raw_range: Range<usize>,
    pub(crate) text_range: Range<usize>,
    pub(crate) align_right: bool,
    pub(crate) separator_alignment: SeparatorAlignment,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParsedTableLine {
    pub(crate) opening_pipe: bool,
    pub(crate) closing_pipe: bool,
    pub(crate) separator: bool,
    pub(crate) cells: Vec<ParsedTableCell>,
}

impl ParsedTableLine {
    pub(crate) fn column_at(&self, local: usize) -> usize {
        self.cells
            .iter()
            .position(|cell| local <= cell.raw_range.end)
            .unwrap_or(self.cells.len().saturating_sub(1))
    }

    pub(crate) fn position_at(&self, text: &str, local: usize) -> (usize, usize) {
        let column = self.column_at(local);
        let character = self.cells.get(column).map_or(0, |cell| {
            let byte = local.clamp(cell.text_range.start, cell.text_range.end);
            text[cell.text_range.start..byte].chars().count()
        });
        (column, character)
    }

    pub(crate) fn complete(&self, text: &str, columns: usize) -> bool {
        self.opening_pipe
            && self.closing_pipe
            && self.cells.len() == columns
            && (!self.separator
                || self
                    .cells
                    .iter()
                    .all(|cell| text[cell.raw_range.clone()].contains('-')))
    }
}

pub(crate) fn is_separator(source: &str) -> bool {
    let source = source.trim();
    source.contains('-')
        && source
            .chars()
            .all(|character| matches!(character, '|' | '+' | '-' | ':' | ' ' | '\t'))
}

pub(crate) fn formula_expression(source: &str) -> Option<&str> {
    let source = source.trim_start();
    source
        .get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("#+TBLFM:"))
        .map(|_| source[8..].trim())
}

pub(crate) fn is_table_row(source: &str, format: DocumentFormat) -> bool {
    let source = source.trim_start();
    source.starts_with('|')
        && source[1..].contains(['|', '+'])
        && (format != DocumentFormat::Markdown || source.trim_end().ends_with('|'))
}

pub(crate) fn parse_line(source: &str, format: DocumentFormat) -> ParsedTableLine {
    let trimmed_start = source.len() - source.trim_start().len();
    let trimmed_end = source.trim_end().len();
    let separator = is_separator(source);
    let delimiters = cell_delimiters(source, format, separator);
    let opening_pipe = delimiters.first() == Some(&(trimmed_start, '|'));
    let inner_start = trimmed_start + usize::from(opening_pipe);
    let closing_pipe = delimiters
        .last()
        .is_some_and(|&(i, ch)| ch == '|' && i >= inner_start && i + 1 == trimmed_end);
    let inner_end = trimmed_end.saturating_sub(usize::from(closing_pipe));
    let mut cells = Vec::new();
    if trimmed_start < trimmed_end {
        let mut start = inner_start;
        for (offset, _) in delimiters {
            if offset >= inner_start && offset < inner_end {
                cells.push(parsed_cell(source, start..offset, separator));
                start = offset + 1;
            }
        }
        cells.push(parsed_cell(source, start..inner_end, separator));
    }
    ParsedTableLine {
        opening_pipe,
        closing_pipe,
        separator,
        cells,
    }
}

pub(crate) fn delimiter_offsets(source: &str, format: DocumentFormat) -> Vec<usize> {
    cell_delimiters(source, format, is_separator(source))
        .into_iter()
        .map(|(offset, _)| offset)
        .collect()
}

/// Caret stops for a rendered field. An empty padded field has one insertion point.
pub(crate) fn editable_range(text: &str, range: Range<usize>) -> Range<usize> {
    let raw = &text[range.clone()];
    let trimmed = raw.trim();
    let start = range.start
        + if trimmed.is_empty() {
            raw.chars().next().map_or(0, char::len_utf8)
        } else {
            raw.len() - raw.trim_start().len()
        };
    start..start + trimmed.len()
}

fn parsed_cell(source: &str, raw_range: Range<usize>, separator: bool) -> ParsedTableCell {
    let raw = &source[raw_range.clone()];
    let marker = raw.trim();
    if separator {
        return ParsedTableCell {
            text_range: raw_range.start..raw_range.start,
            raw_range,
            align_right: false,
            separator_alignment: SeparatorAlignment {
                left: marker.starts_with(':'),
                right: marker.ends_with(':'),
            },
        };
    }
    let leading = raw.len() - raw.trim_start().len();
    let trailing = raw.len() - raw.trim_end().len();
    let content_start = raw_range.start + leading;
    ParsedTableCell {
        text_range: content_start..content_start + marker.len(),
        raw_range,
        align_right: leading > trailing,
        separator_alignment: SeparatorAlignment::default(),
    }
}

fn cell_delimiters(source: &str, format: DocumentFormat, separator: bool) -> Vec<(usize, char)> {
    if separator {
        return source
            .char_indices()
            .filter(|(_, character)| matches!(character, '+' | '|'))
            .collect();
    }
    let mut delimiters = Vec::new();
    let mut cursor = 0usize;
    while cursor < source.len() {
        let character = source[cursor..]
            .chars()
            .next()
            .expect("cursor stays on a character boundary");
        if character == '\\' {
            cursor += character.len_utf8();
            if cursor < source.len() {
                cursor += source[cursor..]
                    .chars()
                    .next()
                    .expect("escaped character exists")
                    .len_utf8();
            }
            continue;
        }
        let span_end = match format {
            DocumentFormat::Markdown if character == '`' => code_span_end(source, cursor, '`'),
            DocumentFormat::Org if matches!(character, '=' | '~') => {
                org_literal_span_end(source, cursor, character)
            }
            _ => None,
        };
        if let Some(end) = span_end {
            cursor = end;
            continue;
        }
        if character == '|' {
            delimiters.push((cursor, character));
        }
        cursor += character.len_utf8();
    }
    delimiters
}

fn code_span_end(source: &str, start: usize, marker: char) -> Option<usize> {
    let marker = marker as u8;
    let count = source[start..]
        .bytes()
        .take_while(|byte| *byte == marker)
        .count();
    let mut cursor = start + count;
    while cursor < source.len() {
        let run = source[cursor..]
            .bytes()
            .take_while(|byte| *byte == marker)
            .count();
        if run == count {
            return Some(cursor + run);
        }
        cursor += if run > 0 {
            run
        } else {
            source[cursor..].chars().next()?.len_utf8()
        };
    }
    None
}

fn org_literal_span_end(source: &str, start: usize, marker: char) -> Option<usize> {
    let opener_follows_boundary = start == 0
        || source[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_whitespace() || ch == '|');
    let content = &source[start + marker.len_utf8()..];
    if !opener_follows_boundary || content.chars().next().is_none_or(char::is_whitespace) {
        return None;
    }
    content
        .find(marker)
        .map(|offset| start + marker.len_utf8() + offset + marker.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_extent_depends_on_format_and_pinning_requires_a_body() {
        use DocumentFormat::{Markdown, Org};
        for (format, separators, rows, pinned) in [
            (Org, &[false, false, true, false][..], 2, 3),
            (Markdown, &[false, false, true, false], 0, 0),
            (Markdown, &[false, true, false], 1, 2),
            (Org, &[false, true, true], 1, 0),
            (Markdown, &[false, true], 1, 0),
            (Org, &[true, false], 0, 0),
            (Org, &[false, false], 0, 0),
        ] {
            let header = TableHeader::from_separators(format, separators.iter().copied());
            assert_eq!(
                (header.rows, header.pinned_len()),
                (rows, pinned),
                "{format:?} {separators:?}"
            );
        }
    }

    #[test]
    fn org_column_width_uses_visible_links_and_respects_literal_text() {
        for (source, width) in [
            ("[[https://example.net/handbook][Help]]", 4),
            ("[[file:guide.org][指南]]", 4),
            ("[[file:guide.org]]", 14),
            (r"\alpha{}", 1),
            ("=[[x][L]]=", 8),
            ("*bold*", 4),
        ] {
            assert_eq!(text_width(source, DocumentFormat::Org), width, "{source}");
        }
        assert_eq!(text_width("[[x][L]]", DocumentFormat::Markdown), 8);
    }

    #[test]
    fn literal_and_escaped_pipes_stay_inside_cells() {
        let markdown = "| a | `x|y` and \\| |";
        let parsed = parse_line(markdown, DocumentFormat::Markdown);
        assert_eq!(parsed.cells.len(), 2);
        assert_eq!(
            &markdown[parsed.cells[1].text_range.clone()],
            "`x|y` and \\|"
        );

        let org = "| a | =x|y= and ~z|w~ |";
        let parsed = parse_line(org, DocumentFormat::Org);
        assert_eq!(parsed.cells.len(), 2);
        assert_eq!(&org[parsed.cells[1].text_range.clone()], "=x|y= and ~z|w~");
    }

    #[test]
    fn whitespace_only_cells_keep_well_formed_empty_text_ranges() {
        // A freshly appended empty table row contains only padding spaces, so
        // every cell trims to nothing. The resulting text range must stay
        // well-formed (`start <= end`); an inverted range like `9..1` made
        // table navigation panic in `usize::clamp` when tabbing past the last
        // cell.
        for row in ["|        |       |", "|  |  |"] {
            let parsed = parse_line(row, DocumentFormat::Markdown);
            assert!(!parsed.separator);
            assert_eq!(parsed.cells.len(), 2);
            for cell in &parsed.cells {
                assert!(
                    cell.text_range.start <= cell.text_range.end,
                    "inverted text range {cell:?} in {row:?}"
                );
                assert_eq!(&row[cell.text_range.clone()], "");
            }
        }
    }
}
