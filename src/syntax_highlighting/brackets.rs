//! Bracket queries over a language's existing syntax tree, in document byte coordinates.
use crate::document::{ByteOffset, ByteRange};
use tree_sitter::{Node, Tree};

#[derive(Clone, Copy)]
pub(crate) struct BracketRule {
    pub container: &'static str,
    pub open: &'static str,
    pub close: &'static str,
}

impl BracketRule {
    pub(crate) fn pair(self, node: Node<'_>) -> Option<[ByteRange; 2]> {
        let open = node.child(0)?;
        let close = node.child(node.child_count().checked_sub(1)? as u32)?;
        (open.kind() == self.open
            && close.kind() == self.close
            && !open.is_missing()
            && !close.is_missing())
        .then(|| {
            [open, close]
                .map(|token| ByteRange::new(token.start_byte() as u64, token.end_byte() as u64))
        })
    }
}

pub(crate) struct BracketSyntax<'a> {
    pub tree: &'a Tree,
    pub rules: &'static [BracketRule],
}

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

impl<'a> BracketSyntax<'a> {
    pub(crate) fn json(tree: &'a Tree) -> Self {
        Self { tree, rules: RULES }
    }

    pub(crate) fn rule(&self, node: Node<'_>) -> Option<BracketRule> {
        self.rules
            .iter()
            .copied()
            .find(|r| r.container == node.kind())
    }

    pub(crate) fn pair_at(&self, byte: ByteOffset) -> Option<[ByteRange; 2]> {
        let pos = usize::try_from(byte.0).ok()?;
        let token = self
            .tree
            .root_node()
            .descendant_for_byte_range(pos, pos.checked_add(1)?)?;
        let container = token.parent()?;
        let pair = self.rule(container)?.pair(container)?;
        pair.iter()
            .any(|r| r.start <= byte && byte < r.end)
            .then_some(pair)
    }

    /// Seek into the requested range, counting structural ancestors even when
    /// both endpoints of an outer pair are off screen. Avoid recursion on user input.
    pub(crate) fn in_range(&self, range: ByteRange) -> Vec<(ByteRange, usize)> {
        let mut tokens = Vec::new();
        let mut cursor = self.tree.walk();
        let mut depth = 0;
        'walk: loop {
            let node = cursor.node();
            if node.start_byte() as u64 >= range.end.0 {
                break;
            }
            let rule = self.rule(node);
            if let Some(pair) = rule.and_then(|r| r.pair(node)) {
                tokens.extend(
                    pair.into_iter()
                        .filter(|r| range.start <= r.start && r.end <= range.end)
                        .map(|r| (r, depth)),
                );
            }
            if cursor
                .goto_first_child_for_byte(range.start.0 as usize)
                .is_some()
            {
                depth += usize::from(rule.is_some());
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break 'walk;
                }
                depth -= usize::from(self.rule(cursor.node()).is_some());
            }
        }
        tokens.sort_unstable_by_key(|(r, _)| r.start);
        tokens
    }
}
