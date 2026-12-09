//! The syntax tree is also the fold index. Looking up a disclosure only visits
//! containers crossing the end of its source line, including in incomplete JSON.
mod summary;
pub(in crate::editor) use summary::{InlineClose, JsonFoldSummary, SummaryKind};

use super::BlockRegion;
use crate::document::{
    ByteOffset, ByteRange, DocumentSnapshot, LineIndex, RevisionDelta, TextSnapshot,
};
use crate::editor::brackets::{BracketRule, BracketSyntax};
use std::{cell::RefCell, collections::HashMap, sync::Arc};
use tree_sitter::{InputEdit, Node, Parser, Point, Tree};

const RULES: &[BracketRule] = &[
    BracketRule {
        container: "object",
        open: "{",
        close: "}",
    },
    BracketRule {
        container: "array",
        open: "[",
        close: "]",
    },
];

struct JsonContainer<'tree> {
    node: Node<'tree>,
    pair: [ByteRange; 2],
    rule: BracketRule,
}

#[derive(Clone)]
struct JsonFold {
    region: BlockRegion,
    summary: Option<Arc<JsonFoldSummary>>,
}

pub(super) struct JsonFoldTree {
    snapshot: DocumentSnapshot,
    tree: Option<Tree>,
    folds: RefCell<HashMap<u64, JsonFold>>,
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
            folds: RefCell::default(),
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

    pub(super) fn brackets(&self) -> Option<BracketSyntax<'_>> {
        Some(BracketSyntax {
            tree: self.tree.as_ref()?,
            rules: RULES,
        })
    }

    pub(super) fn can_fold(&self, line: u64) -> bool {
        self.folds.borrow().contains_key(&line) || self.container(line).is_some()
    }

    pub(super) fn region(&self, line: u64) -> Option<BlockRegion> {
        Some(self.fold(line)?.region)
    }

    pub(super) fn summary(&self, line: u64) -> Option<Arc<JsonFoldSummary>> {
        self.fold(line)?.summary
    }

    pub(super) fn peek_range(&self, line: u64, first_omitted: Option<usize>) -> Option<ByteRange> {
        let container = self.container(line)?;
        let [open, close] = container.pair;
        let Some(index) = first_omitted else {
            return Some(ByteRange {
                start: open.start,
                end: close.end,
            });
        };
        let first = container
            .node
            .named_children(&mut container.node.walk())
            .filter(|child| !child.is_extra())
            .nth(index)?;
        Some(ByteRange::new(first.start_byte() as u64, close.start.0))
    }

    fn fold(&self, line: u64) -> Option<JsonFold> {
        if let Some(fold) = self.folds.borrow().get(&line) {
            return Some(fold.clone());
        }
        let container = self.container(line)?;
        let [open, close] = container.pair;
        let summary = self.summarize(&container).map(Arc::new);
        let includes_close = summary.as_ref().is_some_and(|s| s.inline_close.is_some());
        let fold = JsonFold {
            region: BlockRegion {
                source: open,
                start_line: line,
                end_line: self.snapshot.line_of_byte(close.start) + u64::from(includes_close),
            },
            summary,
        };
        self.folds.borrow_mut().insert(line, fold.clone());
        Some(fold)
    }

    fn container(&self, line: u64) -> Option<JsonContainer<'_>> {
        let syntax = self.brackets()?;
        let root = syntax.tree.root_node();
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
                && node.named_child_count() > 0
                && let Some(rule) = syntax.rule(node)
                && let Some(pair) = rule.pair(node)
                && pair[1].start >= after_body
            {
                region = Some(JsonContainer { node, pair, rule });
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
                vec![(0, 6)],
            ),
            ("{\n  \"items\": [\n    1\n  ]", vec![(1, 4)]),
            (
                "[ {\n  \"a\": 1\n}, {\n  \"b\": 2\n}\n]",
                vec![(0, 5), (2, 5)],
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
            ("  \"list\"", "\r\n  \"颜色\"", Some(3..5)),
            ("2", "1,\n    2", Some(3..6)),
            ("]", "] // closing note", Some(3..5)),
            (" // closing note", "", Some(3..6)),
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

#[cfg(test)]
mod bracket_tests {
    use super::*;
    use crate::document::{DocumentBuffer, EditTransaction, TextEdit};

    #[test]
    fn bracket_queries_agree_on_empty_inline_pairs_and_ignore_literal_brackets() {
        let source = r#"{"文":"[\"}]", "v":[{},[]]}"#;
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().into()).unwrap();
        let tree = JsonFoldTree::parse(&snapshot, None);
        let syntax = tree.brackets().unwrap();
        let last = snapshot.len_bytes();
        let tokens = syntax.in_range(ByteRange::new(0, last));
        let visible: Vec<_> = tokens
            .iter()
            .map(|(r, d)| (&source[r.as_usize()], *d))
            .collect();
        assert_eq!(
            visible,
            [
                ("{", 0),
                ("[", 1),
                ("{", 2),
                ("}", 2),
                ("[", 2),
                ("]", 2),
                ("]", 1),
                ("}", 0)
            ]
        );
        for (token, depth) in &tokens {
            let pair = syntax.pair_at(token.start).unwrap();
            for end in pair {
                assert!(tokens.contains(&(end, *depth)));
            }
            assert_eq!(syntax.in_range(*token), [(*token, *depth)]);
        }
        assert!(
            syntax
                .pair_at(ByteOffset(source.find('[').unwrap() as u64))
                .is_none()
        );
        assert!(syntax.pair_at(ByteOffset(last)).is_none());
    }

    #[test]
    fn incomplete_brackets_do_not_get_synthetic_or_neighboring_partners() {
        let source = "[{}\n]\n";
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().into()).unwrap();
        let tree = JsonFoldTree::parse_range(&snapshot, ByteRange::new(0, 3), None);
        let syntax = tree.brackets().unwrap();
        assert!(syntax.pair_at(ByteOffset(0)).is_none());
        assert!(syntax.pair_at(ByteOffset(4)).is_none());
        assert_eq!(
            syntax.pair_at(ByteOffset(2)),
            Some([ByteRange::new(1, 2), ByteRange::new(2, 3)])
        );
    }

    #[test]
    fn bracket_depth_near_end_of_large_array_tracks_enclosing_edits() {
        let source = format!("[\n{}{{}}\n]", "[],\n".repeat(25_000));
        let last = source.rfind('{').unwrap() as u64;
        let mut buffer = DocumentBuffer::from_utf8(source.into_bytes()).unwrap();
        let mut tree = JsonFoldTree::parse(&buffer.snapshot(), None);
        let token = ByteRange::new(last, last + 1);
        assert_eq!(tree.brackets().unwrap().in_range(token), [(token, 1)]);
        // Introduce an outer container, then close it in a separate edit.
        for (pos, text) in [(0, "["), (buffer.snapshot().len_bytes() + 1, "]")] {
            let snap = buffer.snapshot();
            let delta = buffer
                .commit(EditTransaction::new(
                    snap.revision(),
                    vec![TextEdit::new(ByteRange::new(pos, pos), text)],
                ))
                .unwrap();
            tree.update(&delta, &buffer.snapshot());
        }
        let shifted = ByteRange::new(last + 1, last + 2);
        let syntax = tree.brackets().unwrap();
        assert_eq!(syntax.in_range(shifted), [(shifted, 2)]);
        assert_eq!(
            syntax.pair_at(shifted.start).unwrap()[1],
            ByteRange::new(last + 2, last + 3)
        );
    }
}
