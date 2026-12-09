//! The syntax tree is also the fold index. Looking up a disclosure only visits
//! containers crossing the end of its source line, including in incomplete JSON.
mod summary;
pub(in crate::editor) use summary::{JsonFoldSummary, SummaryEntry, SummaryKind};

use super::BlockRegion;
use crate::document::{
    ByteOffset, ByteRange, DocumentSnapshot, LineIndex, RevisionDelta, TextSnapshot,
};
use std::{cell::RefCell, collections::HashMap, sync::Arc};
use tree_sitter::{InputEdit, Parser, Point, Tree};

pub(super) struct JsonFoldTree {
    snapshot: DocumentSnapshot,
    tree: Option<Tree>,
    summaries: RefCell<HashMap<u64, Arc<JsonFoldSummary>>>,
}

impl JsonFoldTree {
    pub(super) fn parse(snapshot: &DocumentSnapshot, previous: Option<&Tree>) -> Self {
        Self::parse_range(snapshot, ByteRange::new(0, snapshot.len_bytes()), previous)
    }

    pub(super) fn parse_range(
        snapshot: &DocumentSnapshot,
        source: ByteRange,
        previous: Option<&Tree>,
    ) -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_json::LANGUAGE.into())
            .expect("compatible JSON grammar");
        // Tree-sitter's source positions are 32-bit byte offsets.
        let tree = (source.end.0 <= u64::from(u32::MAX))
            .then(|| {
                if source.start.0 != 0 || source.end.0 != snapshot.len_bytes() {
                    // One included range per tree keeps neighboring blocks isolated
                    // while every node (including its parents) uses document offsets.
                    let point = |offset: ByteOffset| {
                        let line = snapshot.line_of_byte(offset);
                        let start = snapshot.line_range(LineIndex(line)).ok()?.start;
                        Some(Point::new(line as usize, (offset.0 - start.0) as usize))
                    };
                    parser
                        .set_included_ranges(&[tree_sitter::Range {
                            start_byte: source.start.0 as usize,
                            end_byte: source.end.0 as usize,
                            start_point: point(source.start)?,
                            end_point: point(source.end)?,
                        }])
                        .ok()?;
                }
                parser.parse_with_options(&mut |offset, _| chunk(snapshot, offset), previous, None)
            })
            .flatten();
        Self {
            snapshot: snapshot.clone(),
            tree,
            summaries: RefCell::default(),
        }
    }

    pub(super) fn matches(&self, snapshot: &DocumentSnapshot) -> bool {
        self.snapshot.document_id() == snapshot.document_id()
            && self.snapshot.revision() == snapshot.revision()
    }

    /// An edit after the closing fence leaves all absolute node and summary offsets valid.
    pub(super) fn retain_embedded_prefix(
        &mut self,
        last_body_line: u64,
        delta: &RevisionDelta,
        snapshot: &DocumentSnapshot,
    ) -> bool {
        if self.snapshot.document_id() != snapshot.document_id()
            || self.snapshot.revision() != delta.before
            || snapshot.revision() != delta.after
            || delta.edits.first().is_some_and(|edit| {
                self.snapshot.line_of_byte(edit.old.start) <= last_body_line + 1
            })
        {
            return false;
        }
        self.snapshot = snapshot.clone();
        true
    }

    pub(super) fn update(&mut self, delta: &RevisionDelta, snapshot: &DocumentSnapshot) {
        // For a normal edit, retain the unaffected parse subtrees. Compound or
        // discontinuous changes can be rebuilt from the new immutable snapshot.
        let previous = self.tree.as_mut().filter(|_| {
            self.snapshot.document_id() == snapshot.document_id()
                && self.snapshot.revision() == delta.before
                && delta.after == snapshot.revision()
        });
        let edited = previous.and_then(|tree| {
            let [edit] = delta.edits.as_ref() else {
                return None;
            };
            // Ropey also recognizes Unicode line separators. Tree-sitter only
            // counts LF, so use a fresh tree if their existing row counts differ.
            let root = tree.root_node();
            if root.end_byte() as u64 != self.snapshot.len_bytes()
                || root.end_position().row as u64 + 1 != self.snapshot.len_lines()
            {
                return None;
            }
            let old_point = |byte: ByteOffset| {
                let row = self.snapshot.line_of_byte(byte);
                let line = self.snapshot.line_range(LineIndex(row)).ok()?;
                Some(Point::new(row as usize, (byte.0 - line.start.0) as usize))
            };
            let start = old_point(edit.old.start)?;
            let end = edit.old.start.0 + edit.new_len;
            let mut new_end = start;
            let mut pos = edit.old.start.0;
            while pos < end {
                let bytes = chunk(snapshot, pos as usize);
                let bytes = &bytes[..bytes.len().min((end - pos) as usize)];
                for &byte in bytes {
                    if byte == b'\n' {
                        new_end.row += 1;
                        new_end.column = 0;
                    } else {
                        new_end.column += 1;
                    }
                }
                pos += bytes.len() as u64;
            }
            tree.edit(&InputEdit {
                start_byte: edit.old.start.0 as usize,
                old_end_byte: edit.old.end.0 as usize,
                new_end_byte: end as usize,
                start_position: start,
                old_end_position: old_point(edit.old.end)?,
                new_end_position: new_end,
            });
            Some(&*tree)
        });
        *self = Self::parse(snapshot, edited);
    }

    pub(super) fn region(&self, line: u64) -> Option<BlockRegion> {
        let node = self.container(line)?;
        Some(BlockRegion {
            source: ByteRange::new(node.start_byte() as u64, node.start_byte() as u64 + 1),
            start_line: line,
            end_line: self
                .snapshot
                .line_of_byte(ByteOffset(node.end_byte() as u64 - 1)),
        })
    }

    fn container(&self, line: u64) -> Option<tree_sitter::Node<'_>> {
        let root = self.tree.as_ref()?.root_node();
        let row = self.snapshot.line_range(LineIndex(line)).ok()?;
        let after_body = self.snapshot.line_range(LineIndex(line + 2)).ok()?.start;
        let mut node = root.named_descendant_for_byte_range(
            (row.end.0.checked_sub(1)?) as usize,
            after_body.0 as usize,
        )?;
        let mut region = None;
        // A line can open several nested containers. Its single disclosure
        // controls the outermost one, preserving the whole opening line.
        loop {
            if (node.start_byte() as u64) < row.start.0 {
                break;
            }
            if (node.start_byte() as u64) < row.end.0
                && matches!(node.kind(), "object" | "array")
                && node.named_child_count() > 0
                && let Some(open) = node.child(0)
                && let Some(close) = node.child(node.child_count().checked_sub(1)? as u32)
                && matches!((open.kind(), close.kind()), ("{", "}") | ("[", "]"))
                && !open.is_missing()
                && !close.is_missing()
                && close.start_byte() as u64 >= after_body.0
            {
                region = Some(node);
            }
            let Some(parent) = node.parent() else { break };
            node = parent;
        }
        region
    }
}

fn chunk(snapshot: &DocumentSnapshot, offset: usize) -> &[u8] {
    snapshot
        .chunk_at(ByteOffset(offset as u64))
        .map_or(&[], |chunk| {
            &chunk.text.as_bytes()[offset - chunk.start.0 as usize..]
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{DocumentBuffer, EditTransaction, TextEdit};
    use crate::editor::folding::EditorFoldState;
    use std::path::Path;

    #[test]
    fn only_closed_containers_with_body_lines_have_disclosures() {
        for (source, expected) in [
            (
                "[\r\n  {},\r\n  [\r\n  ],\r\n  \"{[\\\"]}\"\r\n]",
                vec![(0, 5)],
            ),
            ("{\n  \"items\": [\n    1\n  ]", vec![(1, 3)]),
            (
                "[ {\n  \"a\": 1\n}, {\n  \"b\": 2\n}\n]",
                vec![(0, 5), (2, 4)],
            ),
            ("[1, 2, 3]", vec![]),
            ("{\n \n}", vec![]),
        ] {
            let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().into()).unwrap();
            let tree = JsonFoldTree::parse(&snapshot, None);
            assert_eq!(
                (0..snapshot.len_lines())
                    .filter_map(|n| tree.region(n).map(|r| (n, r.end_line)))
                    .collect::<Vec<_>>(),
                expected,
                "{source}"
            );
        }
    }

    #[test]
    fn json_fold_tracks_the_opening_token_through_edits() {
        let path = Path::new("colors.JSON");
        let mut buffer =
            DocumentBuffer::from_utf8(b"{\n  \"list\": [\n    2\n  ]\n}".to_vec()).unwrap();
        let mut folds = EditorFoldState::default();
        assert!(folds.toggle_block(path, &buffer.snapshot(), 1));
        for (needle, replacement, expected) in [
            ("  \"list\"", "\r\n  \"颜色\"", Some(3..4)),
            ("2", "1,\n    2", Some(3..5)),
            ("[", "null", None),
        ] {
            let snap = buffer.snapshot();
            let text = snap.copy_range(ByteRange::new(0, snap.len_bytes()));
            let offset = text.find(needle).unwrap() as u64;
            let delta = buffer
                .commit(EditTransaction::new(
                    snap.revision(),
                    vec![TextEdit::new(
                        ByteRange::new(offset, offset + needle.len() as u64),
                        replacement,
                    )],
                ))
                .unwrap();
            folds.apply_delta(&delta, &buffer.snapshot());
            assert_eq!(
                folds.hidden_ranges(path, &buffer.snapshot()),
                expected.as_slice()
            );
        }
    }
}
