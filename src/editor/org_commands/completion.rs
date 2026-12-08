//! Complete an unfinished source row before normal Tab navigation.
use super::{EditorCommandContext, TableAlignment, TableNavigation, align_table};
use crate::{
    document::{ByteOffset, DocumentFormat, DocumentSnapshot, LineIndex, TextSnapshot, table},
    editor::{SemanticEditor, syntax},
};
use std::path::Path;

impl SemanticEditor {
    pub(in crate::editor) fn table_completion(
        &self,
        snapshot: &DocumentSnapshot,
        path: &Path,
        newline: &str,
    ) -> Option<TableAlignment> {
        let format = DocumentFormat::detect(path)?;
        let caret = self.selection.head();
        let line = snapshot.line_index_at(caret).ok()?;
        let range = snapshot.line_content_range(line).ok()?;
        let text = snapshot.copy_range(range);
        let trimmed = text.trim();
        if !trimmed.starts_with('|') && !trimmed.ends_with('|') {
            return None;
        }
        let row = table::parse_line(&text, format);
        let local = (caret.0 - range.start.0) as usize;
        let nearby = || {
            [line.0.checked_sub(1), line.0.checked_add(1)]
                .into_iter()
                .flatten()
                .find_map(|n| self.table_columns(snapshot, LineIndex(n), format))
        };
        let expected = if row.opening_pipe {
            self.table_columns(snapshot, line, format)
                .or_else(nearby)
                .map_or(row.cells.len(), |columns| columns.expected_columns)
        } else if row.closing_pipe {
            let at_opener = local <= text.len() - text.trim_start().len();
            match nearby() {
                Some(columns) if row.cells.len() > 1 || at_opener => columns.expected_columns,
                // An isolated row still has an interior divider after deleting its opener.
                None if row.cells.len() > 1 && at_opener => row.cells.len(),
                _ => return None,
            }
        } else {
            return None;
        };
        if row.complete(&text, expected) {
            return None;
        }
        let styles = syntax::SparseEditorStyleSnapshot::query_lines(
            path,
            snapshot,
            &[line.0],
            &self.syntax_service,
        );
        if !matches!(
            styles.snapshot.line(line.0)?.id,
            syntax::EditorStyleId::Table | syntax::EditorStyleId::Plain
        ) {
            return None;
        }
        if row.opening_pipe && row.closing_pipe && row.cells.len() > expected {
            // A new column expands the other rows via the ordinary table formatter.
            let context = EditorCommandContext::at(path, snapshot, caret)?;
            return align_table(snapshot, &context, newline, TableNavigation::Stay);
        }
        let (replacement, local) = complete_row(text, row, local, expected, format);
        Some(TableAlignment {
            range,
            replacement,
            caret: ByteOffset(range.start.0 + local as u64),
        })
    }
}

fn complete_row(
    mut text: String,
    row: table::ParsedTableLine,
    mut caret: usize,
    columns: usize,
    format: DocumentFormat,
) -> (String, usize) {
    let bounded = row.opening_pipe && row.closing_pipe;
    if !row.opening_pipe {
        let at = caret.min(text.len() - text.trim_start().len());
        text.insert(at, '|');
        caret += 1;
    }
    if !row.closing_pipe {
        if !text.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        text.push('|');
    }
    let row = if bounded {
        row
    } else {
        table::parse_line(&text, format)
    };
    let mut missing = columns.saturating_sub(row.cells.len());
    let marker = if row.separator && format == DocumentFormat::Org {
        '+'
    } else {
        '|'
    };
    if missing > 0 {
        // In a joined field the caret is the explicit split point. Elsewhere append empty fields.
        let mut end = row
            .cells
            .last()
            .expect("a table draft has a field")
            .raw_range
            .end;
        if bounded {
            text.insert(caret, marker);
            // Inside a literal or after an escape, this would change the data.
            let trial = table::parse_line(&text, format);
            if trial.opening_pipe && trial.closing_pipe && trial.cells.len() == row.cells.len() + 1
            {
                missing -= 1;
                end += usize::from(caret <= end);
                caret += 1;
            } else {
                text.remove(caret);
            }
        }
        text.insert_str(end, &marker.to_string().repeat(missing));
        if end <= caret {
            caret += missing;
        }
    }
    if row.separator {
        for cell in table::parse_line(&text, format).cells.into_iter().rev() {
            let raw = &text[cell.raw_range.clone()];
            if !raw.contains('-') {
                let at = cell.raw_range.start + raw.len() - raw.trim_start().len()
                    + usize::from(cell.separator_alignment.left);
                text.insert(at, '-');
                if at < caret {
                    caret += 1;
                }
            }
        }
    }
    (text, caret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_completion_preserves_cell_contents_and_repairs_structural_markers() {
        use DocumentFormat::{Markdown, Org};
        // The cursor marker is removed before parsing. Numeric counts come from the table.
        for (format, draft, columns, expected) in [
            (Org, "|¦", 1, "|¦ |"),
            (Org, "  ¦ Fir | Oak |", 2, "  |¦ Fir | Oak |"),
            (Markdown, "| 南¦ 北 |", 2, "| 南|¦ 北 |"),
            (Markdown, "| `a¦|b` |", 2, "| `a¦|b` ||"),
            (Org, "|=a¦|b=|", 2, "|=a¦|b=||"),
            (Org, r"| oak\|¦", 1, r"| oak\|¦ |"),
            (Org, r"| oak\¦", 2, r"| oak\¦ ||"),
            (Org, "| a | ¦", 2, "| a | |¦"),
            (Org, "|---+¦+---|", 3, "|---+¦-+---|"),
            (Markdown, "|---|  ::¦  |", 2, "|---|  :-:¦  |"),
        ] {
            let cursor = draft.find('¦').unwrap();
            let draft = draft.replace('¦', "");
            let row = table::parse_line(&draft, format);
            assert!(!row.complete(&draft, columns), "{draft:?}");
            let (mut repaired, caret) = complete_row(draft, row, cursor, columns, format);
            assert!(table::parse_line(&repaired, format).complete(&repaired, columns));
            repaired.insert(caret, '¦');
            assert_eq!(repaired, expected);
        }
    }
}
