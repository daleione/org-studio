//! Display-only descriptions of the direct children of a folded JSON container.
use super::*;
use crate::i18n::Language;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor) enum SummaryKind {
    Items,
    Values,
    Keys,
}

pub(in crate::editor) struct SummaryEntry {
    pub(in crate::editor) label: String,
    pub(in crate::editor) offset: ByteOffset,
}

#[derive(Clone, Copy)]
pub(in crate::editor) struct InlineClose {
    pub(in crate::editor) pair: [ByteRange; 2],
    pub(in crate::editor) delimiter: &'static str,
    pub(in crate::editor) trailing_comma: bool,
}

pub(in crate::editor) struct JsonFoldSummary {
    pub(in crate::editor) kind: SummaryKind,
    pub(in crate::editor) entries: Vec<SummaryEntry>,
    pub(in crate::editor) total: usize,
    /// Punctuation represented on the opening line when the closing line can be hidden.
    pub(in crate::editor) inline_close: Option<InlineClose>,
}

const SHORT_ARRAY: usize = 6;

// In this grammar the only unnamed direct children of a valid collection
// are the two delimiters and its separating commas. Named comment extras
// therefore do not inflate counts, even on very large arrays.
fn item_count(node: Node<'_>) -> usize {
    let commas = node.child_count() - node.named_child_count() - 2;
    if commas == 0 && !node.named_children(&mut node.walk()).any(|n| !n.is_extra()) {
        0
    } else {
        commas + 1
    }
}

fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

impl SummaryKind {
    pub(in crate::editor) fn count_label(self, language: Language, count: usize) -> String {
        let key = match (self, count) {
            (Self::Keys, 1) => "editor.json.field",
            (Self::Keys, _) => "editor.json.fields",
            (_, 1) => "editor.json.item",
            _ => "editor.json.items",
        };
        language.text(key).replace("{n}", &count.to_string())
    }
}

impl JsonFoldTree {
    pub(super) fn summarize(&self, container: &JsonContainer<'_>) -> Option<JsonFoldSummary> {
        let node = container.node;
        // Incomplete values do not have a reliable count or type.
        if node.has_error() {
            return None;
        }
        let object = node.kind() == "object";
        let mut entries = Vec::new();
        let total = item_count(node);
        let limit = if object || total > SHORT_ARRAY {
            3
        } else {
            SHORT_ARRAY
        };
        let mut short_values = true;
        for child in node
            .named_children(&mut node.walk())
            .filter(|n| !n.is_extra())
            .take(limit)
        {
            let label = if object {
                let key = child.child_by_field_name("key")?;
                let raw = self.fragment(key, 48);
                serde_json::from_str::<String>(&raw)
                    .ok()
                    .filter(|key| identifier(key))
                    .unwrap_or(raw)
            } else if matches!(child.kind(), "object" | "array")
                || child.end_byte() - child.start_byte() > 32
            {
                short_values = false;
                String::new()
            } else {
                self.fragment(child, 32)
            };
            entries.push(SummaryEntry {
                label,
                offset: ByteOffset(child.start_byte() as u64),
            });
        }
        if total == 0 {
            return None;
        }
        let kind = if object {
            SummaryKind::Keys
        } else if short_values && total <= SHORT_ARRAY {
            SummaryKind::Values
        } else {
            SummaryKind::Items
        };
        if kind == SummaryKind::Items {
            for (i, entry) in entries.iter_mut().enumerate() {
                entry.label = (i + 1).to_string();
            }
        }
        Some(JsonFoldSummary {
            kind,
            entries,
            total,
            inline_close: self.inline_close(container),
        })
    }

    fn inline_close(&self, container: &JsonContainer<'_>) -> Option<InlineClose> {
        let [open, close] = container.pair;
        let line = |byte| {
            self.snapshot
                .line_content_range(LineIndex(self.snapshot.line_of_byte(byte)))
                .ok()
        };
        let opening = line(open.start)?;
        let closing = line(close.start)?;
        let content = |start, end| {
            self.snapshot
                .bytes_in(ByteRange { start, end })
                .filter(|b| !b.is_ascii_whitespace())
        };
        // Any shared content (including a comment or the start of a sibling)
        // keeps its own source line and normal editing geometry.
        if content(open.end, opening.end).next().is_some()
            || content(closing.start, close.start).next().is_some()
        {
            return None;
        }
        let mut tail = content(close.end, closing.end);
        let trailing_comma = match tail.next() {
            None => false,
            Some(b',') if tail.next().is_none() => true,
            _ => return None,
        };
        Some(InlineClose {
            pair: container.pair,
            delimiter: container.rule.close,
            trailing_comma,
        })
    }

    pub(in crate::editor::folding) fn enclosing_containers(
        &self,
        offset: ByteOffset,
    ) -> impl Iterator<Item = ByteOffset> {
        let byte = offset.0 as usize;
        let token = self
            .tree
            .as_ref()
            .and_then(|tree| tree.root_node().descendant_for_byte_range(byte, byte + 1));
        std::iter::successors(token, |node| node.parent())
            .filter(|node| matches!(node.kind(), "object" | "array"))
            .map(|node| ByteOffset(node.start_byte() as u64))
    }

    fn fragment(&self, node: Node<'_>, limit: usize) -> String {
        let start = node.start_byte();
        let mut end = node.end_byte().min(start + limit);
        while !self.snapshot.is_char_boundary(ByteOffset(end as u64)) {
            end -= 1;
        }
        let mut text = self
            .snapshot
            .copy_range(ByteRange::new(start as u64, end as u64));
        if end < node.end_byte() {
            text.push('…');
        }
        text
    }

    pub(in crate::editor::folding) fn item_hint(
        &self,
        line: u64,
        index: usize,
        language: Language,
    ) -> Option<String> {
        let array = self.container(line)?.node;
        if array.has_error() {
            return None;
        }
        let item = array
            .named_children(&mut array.walk())
            .filter(|n| !n.is_extra())
            .nth(index)?;
        let mut parts = vec![format!("[{index}]")];
        let mut current = array;
        while let Some(parent) = current.parent() {
            match parent.kind() {
                "pair" => {
                    let key = parent.child_by_field_name("key")?;
                    let raw = self.snapshot.copy_range(ByteRange::new(
                        key.start_byte() as u64,
                        key.end_byte() as u64,
                    ));
                    let name: String = serde_json::from_str(&raw).ok()?;
                    parts.push(if identifier(&name) {
                        format!(".{name}")
                    } else {
                        format!("[{raw}]")
                    });
                }
                "array" => {
                    let i = parent
                        .named_children(&mut parent.walk())
                        .filter(|n| !n.is_extra())
                        .position(|n| n == current)?;
                    parts.push(format!("[{i}]"));
                }
                _ => {}
            }
            current = parent;
        }
        let mut hint = String::from("$");
        for part in parts.iter().rev() {
            hint.push_str(part);
        }
        let detail = match item.kind() {
            "object" => {
                let mut id = None;
                for pair in item.named_children(&mut item.walk()) {
                    let (Some(k), Some(v)) = (
                        pair.child_by_field_name("key"),
                        pair.child_by_field_name("value"),
                    ) else {
                        continue;
                    };
                    if matches!(v.kind(), "array" | "object") {
                        continue;
                    }
                    match self.fragment(k, 12).as_str() {
                        "\"name\"" => {
                            id = Some(format!("name: {}", self.fragment(v, 64)));
                            break;
                        }
                        "\"id\"" => id = Some(format!("id: {}", self.fragment(v, 64))),
                        _ => {}
                    }
                }
                id
            }
            "array" => Some(SummaryKind::Items.count_label(language, item_count(item))),
            _ => Some(self.fragment(item, 64)),
        };
        if let Some(detail) = detail {
            hint.push_str("  ·  ");
            hint.push_str(&detail);
        }
        Some(hint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_count_direct_values_and_keep_paths_unambiguous() {
        let snapshot = DocumentSnapshot::from_utf8(
            br#"{
  "rack.list": [
    [
      {"id": 7, "name": "Birch"},
      [1,2],
      false
    ]
  ],
  "ports": [
    80, 443, 8080
  ],
  "note": null
}"#
            .to_vec(),
        )
        .unwrap();
        let tree = JsonFoldTree::parse(&snapshot, None);
        let root = tree.summary(0).unwrap();
        assert!(root.kind == SummaryKind::Keys);
        assert_eq!(
            root.entries
                .iter()
                .map(|i| i.label.as_str())
                .collect::<Vec<_>>(),
            ["\"rack.list\"", "ports", "note"]
        );
        let items = tree.summary(2).unwrap();
        assert!(items.kind == SummaryKind::Items);
        assert_eq!(items.total, 3);
        assert_eq!(
            tree.item_hint(2, 0, Language::English).unwrap(),
            "$[\"rack.list\"][0][0]  ·  name: \"Birch\""
        );
        assert_eq!(
            tree.item_hint(2, 1, Language::Chinese).unwrap(),
            "$[\"rack.list\"][0][1]  ·  2 项"
        );
        let ports = tree.summary(8).unwrap();
        assert!(ports.kind == SummaryKind::Values);
        assert_eq!(
            ports
                .entries
                .iter()
                .map(|e| e.label.as_str())
                .collect::<Vec<_>>(),
            ["80", "443", "8080"]
        );
    }

    #[test]
    fn inline_closers_only_replace_standalone_closing_lines() {
        for (body, expected) in [
            ("[\r\n  {}\r\n  ] \t,", Some("],")),
            ("{\n  \"x\": 1\n}", Some("}")),
            ("[\n  1, 2\n]", Some("]")),
            ("{\n  \"x\": 1\n},", Some("},")),
            ("[ {},\n  {}\n]", None),
            ("[\n  {},\n  {}]", None),
            ("[\n  {}\n], /* retain */", None),
            ("[\n  {}\n], \"sibling\": 1", None),
        ] {
            let snapshot = DocumentSnapshot::from_utf8(body.as_bytes().to_vec()).unwrap();
            let tree = JsonFoldTree::parse(&snapshot, None);
            let summary = tree.summary(0).unwrap();
            let actual = summary.inline_close.map(|c| {
                assert_eq!(snapshot.copy_range(c.pair[1]), c.delimiter);
                format!("{}{}", c.delimiter, if c.trailing_comma { "," } else { "" })
            });
            assert_eq!(actual.as_deref(), expected, "{body}");
        }
    }

    #[test]
    fn long_arrays_expose_a_bounded_prefix_and_exact_count() {
        let source = format!("[\n/* note */{}\n]", vec!["true"; 120].join(",\n"));
        let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
        let tree = JsonFoldTree::parse(&snapshot, None);
        let summary = tree.summary(0).unwrap();
        assert_eq!(summary.entries.len(), 3);
        assert_eq!(summary.total, 120);
        assert!(Arc::ptr_eq(&summary, &tree.summary(0).unwrap()));
    }
}
