//! Surface-neutral source-code highlighting shared by Editor and Reading.

pub(crate) mod brackets;

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum JsonToken {
    Key,
    String,
    Number,
    Constant,
}

// Only these native captures get a JSON face. Escapes inherit their enclosing string.
const JSON_CAPTURES: [(&str, CodeHighlightKind); 5] = {
    use CodeHighlightKind::{Comment, Json};
    use JsonToken::{Constant, Key, Number, String};
    [
        ("string.special.key", Json(Key)),
        ("string", Json(String)),
        ("number", Json(Number)),
        ("constant.builtin", Json(Constant)),
        ("comment", Comment),
    ]
};

const HIGHLIGHT_NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "conditional",
    "constant",
    "constructor",
    "delimiter",
    "embedded",
    "escape",
    "field",
    "function",
    "function.call",
    "keyword",
    "keyword.operator",
    "label",
    "number",
    "operator",
    "parameter",
    "property",
    "punctuation.bracket",
    "punctuation.delimiter",
    "string",
    "storageclass",
    "type",
    "type.builtin",
    "type.qualifier",
    "variable",
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct CodeHighlightSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: CodeHighlightKind,
}

impl CodeHighlightSpan {
    /// Restrict sorted source spans to a row or soft wrap and rebase its byte offsets.
    pub(crate) fn in_range(spans: &[Self], range: std::ops::Range<usize>) -> Vec<Self> {
        if range.is_empty() {
            return Vec::new();
        }
        let first = spans.partition_point(|span| span.end <= range.start);
        spans[first..]
            .iter()
            .take_while(|span| span.start < range.end)
            .map(|span| Self {
                start: span.start.saturating_sub(range.start),
                end: span.end.min(range.end) - range.start,
                kind: span.kind,
            })
            .collect()
    }
}

/// Native captures are relative to the block, so every row can share the same parse.
#[derive(Debug, Default)]
pub(crate) struct CodeBlockHighlights(OnceLock<Vec<CodeHighlightSpan>>);

#[cfg(test)]
thread_local! {
    pub(crate) static BLOCK_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl CodeBlockHighlights {
    pub(crate) fn row(
        &self,
        language: &str,
        bytes: std::ops::Range<usize>,
        source: impl FnOnce() -> String,
    ) -> Vec<CodeHighlightSpan> {
        let spans = self.0.get_or_init(|| {
            #[cfg(test)]
            BLOCK_PARSE_COUNT.set(BLOCK_PARSE_COUNT.get() + 1);
            highlight_code(language, &source()).unwrap_or_default()
        });
        CodeHighlightSpan::in_range(spans, bytes)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CodeHighlightKind {
    Json(JsonToken),
    Attribute,
    Boolean,
    Comment,
    Constant,
    Function,
    Keyword,
    Number,
    Operator,
    Property,
    Punctuation,
    String,
    Type,
    Variable,
}

/// Source files use the same grammars as fenced code blocks.
pub(crate) fn language_for_path(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "go" => "go",
        "py" => "python",
        "js" => "javascript",
        "jsx" => "jsx",
        "ts" => "typescript",
        "tsx" => "tsx",
        "json" => "json",
        "sh" | "bash" | "zsh" => "bash",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" => "cpp",
        "sql" => "sql",
        "typ" => "typst",
        _ => return None,
    })
}

/// Object keys need their enclosing JSON block. Other grammars use the displayed line.
pub(crate) fn highlight_code_row(
    language: &str,
    text: &str,
    block: impl FnOnce(&str) -> Option<Vec<CodeHighlightSpan>>,
) -> Result<Vec<CodeHighlightSpan>, String> {
    if language.trim().eq_ignore_ascii_case("json")
        && let Some(spans) = block(language)
    {
        return Ok(spans);
    }
    highlight_code(language, text)
}

pub(crate) fn highlight_code(
    language: &str,
    source: &str,
) -> Result<Vec<CodeHighlightSpan>, String> {
    let normalized = language.trim().to_ascii_lowercase();
    if matches!(normalized.as_str(), "typst" | "typ") {
        let _highlight = tracing::info_span!("syntax_highlight").entered();
        return Ok(highlight_typst(source));
    }
    static CONFIGURATIONS: OnceLock<Mutex<HashMap<String, Arc<HighlightConfiguration>>>> =
        OnceLock::new();
    let lock_wait = tracing::info_span!("highlighter_configuration_lock_wait").entered();
    let configurations = CONFIGURATIONS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("highlight configuration cache poisoned");
    drop(lock_wait);
    if let Some(configuration) = configurations.get(&normalized).cloned() {
        drop(configurations);
        let _highlight = tracing::info_span!("syntax_highlight").entered();
        return highlight_with_configuration(&configuration, source);
    }
    drop(configurations);
    let combined_query: String;
    let (language, name, highlights, injections, locals) = match normalized.as_str() {
        "sql" | "postgres" | "postgresql" => (
            tree_sitter_sequel::LANGUAGE.into(),
            "sql",
            tree_sitter_sequel::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        "rust" | "rs" => (
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            tree_sitter_rust::INJECTIONS_QUERY,
            "",
        ),
        "python" | "py" => (
            tree_sitter_python::LANGUAGE.into(),
            "python",
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        "sh" | "shell" | "bash" | "zsh" => (
            tree_sitter_bash::LANGUAGE.into(),
            "bash",
            tree_sitter_bash::HIGHLIGHT_QUERY,
            "",
            "",
        ),
        "javascript" | "js" => (
            tree_sitter_javascript::LANGUAGE.into(),
            "javascript",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::INJECTIONS_QUERY,
            tree_sitter_javascript::LOCALS_QUERY,
        ),
        "jsx" => {
            combined_query = format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
            );
            (
                tree_sitter_javascript::LANGUAGE.into(),
                "jsx",
                combined_query.as_str(),
                tree_sitter_javascript::INJECTIONS_QUERY,
                tree_sitter_javascript::LOCALS_QUERY,
            )
        }
        "typescript" | "ts" => {
            combined_query = format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            );
            (
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                "typescript",
                combined_query.as_str(),
                "",
                tree_sitter_typescript::LOCALS_QUERY,
            )
        }
        "tsx" => {
            combined_query = format!(
                "{}\n{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            );
            (
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                "tsx",
                combined_query.as_str(),
                "",
                tree_sitter_typescript::LOCALS_QUERY,
            )
        }
        "json" => {
            // The stock query's later generic string capture can shadow its wildcard key.
            combined_query = format!(
                "{}\n(pair key: (string) @string.special.key)",
                tree_sitter_json::HIGHLIGHTS_QUERY
            );
            (
                tree_sitter_json::LANGUAGE.into(),
                "json",
                combined_query.as_str(),
                "",
                "",
            )
        }
        "go" | "golang" => (
            tree_sitter_go::LANGUAGE.into(),
            "go",
            tree_sitter_go::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        "c" | "h" => (
            tree_sitter_c::LANGUAGE.into(),
            "c",
            tree_sitter_c::HIGHLIGHT_QUERY,
            "",
            "",
        ),
        "cpp" | "c++" | "cc" | "cxx" | "hpp" => {
            combined_query = format!(
                "{}\n{}",
                tree_sitter_c::HIGHLIGHT_QUERY,
                tree_sitter_cpp::HIGHLIGHT_QUERY
            );
            (
                tree_sitter_cpp::LANGUAGE.into(),
                "cpp",
                combined_query.as_str(),
                "",
                "",
            )
        }
        _ => return Ok(Vec::new()),
    };
    let mut configuration =
        HighlightConfiguration::new(language, name, highlights, injections, locals)
            .map_err(|error| error.to_string())?;
    if name == "json" {
        configuration.configure(&JSON_CAPTURES.map(|(capture, _)| capture));
    } else {
        configuration.configure(HIGHLIGHT_NAMES);
    }

    let configuration = Arc::new(configuration);
    let lock_wait = tracing::info_span!("highlighter_configuration_lock_wait").entered();
    let mut configurations = CONFIGURATIONS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("highlight configuration cache poisoned");
    drop(lock_wait);
    let configuration = configurations
        .entry(normalized)
        .or_insert_with(|| configuration.clone())
        .clone();
    drop(configurations);
    let _highlight = tracing::info_span!("syntax_highlight").entered();
    highlight_with_configuration(&configuration, source)
}

/// Typst's native syntax tags avoid compiling its Tree-sitter query on the
/// rendering thread (~170 ms for the upstream query). The parser is already a
/// dependency of our Typst renderer and requires no startup prewarming.
fn highlight_typst(source: &str) -> Vec<CodeHighlightSpan> {
    use typst::syntax::{LinkedNode, SyntaxKind, Tag, highlight, parse};

    fn visit(
        node: &LinkedNode<'_>,
        inherited: Option<CodeHighlightKind>,
        spans: &mut Vec<CodeHighlightSpan>,
    ) {
        let kind = match node.kind() {
            SyntaxKind::Hash => Some(CodeHighlightKind::Punctuation),
            SyntaxKind::Bool => Some(CodeHighlightKind::Boolean),
            _ => highlight(node).and_then(|tag| {
                Some(match tag {
                    Tag::Comment => CodeHighlightKind::Comment,
                    Tag::Punctuation
                    | Tag::MathDelimiter
                    | Tag::MathGroupingParens
                    | Tag::ListMarker => CodeHighlightKind::Punctuation,
                    Tag::Escape | Tag::String | Tag::Raw | Tag::Link => CodeHighlightKind::String,
                    Tag::Strong
                    | Tag::Emph
                    | Tag::Heading
                    | Tag::ListTerm
                    | Tag::Label
                    | Tag::Ref => CodeHighlightKind::Attribute,
                    Tag::MathOperator | Tag::Operator => CodeHighlightKind::Operator,
                    Tag::Keyword => CodeHighlightKind::Keyword,
                    Tag::Number => CodeHighlightKind::Number,
                    Tag::Function => CodeHighlightKind::Function,
                    Tag::Interpolated => CodeHighlightKind::Variable,
                    Tag::Error => return None,
                })
            }),
        }
        .or(inherited);
        // Inherit markup colors, but emit only leaves: consumers require sorted,
        // non-overlapping UTF-8 byte ranges, even for nested markup and code.
        if !node.leaf_text().is_empty() {
            if let Some(kind) = kind {
                let range = node.range();
                spans.push(CodeHighlightSpan {
                    start: range.start,
                    end: range.end,
                    kind,
                });
            }
        } else {
            for child in node.children() {
                visit(&child, kind, spans);
            }
        }
    }

    let root = parse(source);
    let mut spans = Vec::new();
    visit(&LinkedNode::new(&root), None, &mut spans);
    spans
}

fn highlight_with_configuration(
    configuration: &HighlightConfiguration,
    source: &str,
) -> Result<Vec<CodeHighlightSpan>, String> {
    let mut highlighter = Highlighter::new();
    let events = highlighter
        .highlight(configuration, source.as_bytes(), None, |_| None)
        .map_err(|error| error.to_string())?;
    let capture_kind = |index: usize| {
        if configuration.language_name == "json" {
            Some(JSON_CAPTURES[index].1)
        } else {
            code_highlight_kind(HIGHLIGHT_NAMES[index])
        }
    };
    let mut active = Vec::new();
    let mut spans = Vec::new();
    for event in events {
        match event.map_err(|error| error.to_string())? {
            HighlightEvent::HighlightStart(highlight) => active.push(highlight.0),
            HighlightEvent::HighlightEnd => {
                active.pop();
            }
            HighlightEvent::Source { start, end } => {
                if start < end
                    && let Some(index) = active.last()
                    && let Some(kind) = capture_kind(*index)
                {
                    spans.push(CodeHighlightSpan { start, end, kind });
                }
            }
        }
    }
    Ok(spans)
}

fn code_highlight_kind(name: &str) -> Option<CodeHighlightKind> {
    let root = name.split('.').next()?;
    Some(match root {
        "attribute" => CodeHighlightKind::Attribute,
        "boolean" => CodeHighlightKind::Boolean,
        "comment" => CodeHighlightKind::Comment,
        "constant" => CodeHighlightKind::Constant,
        "constructor" => CodeHighlightKind::Type,
        "embedded" | "escape" => CodeHighlightKind::String,
        "delimiter" | "punctuation" => CodeHighlightKind::Punctuation,
        "field" | "property" => CodeHighlightKind::Property,
        "function" => CodeHighlightKind::Function,
        "keyword" | "conditional" | "storageclass" => CodeHighlightKind::Keyword,
        "number" => CodeHighlightKind::Number,
        "operator" => CodeHighlightKind::Operator,
        "label" => CodeHighlightKind::Attribute,
        "string" => CodeHighlightKind::String,
        "type" => CodeHighlightKind::Type,
        "parameter" | "variable" => CodeHighlightKind::Variable,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_file_extensions_match_existing_grammars() {
        for (path, expected) in [
            ("main.RS", Some("rust")),
            ("main.go", Some("go")),
            ("main.py", Some("python")),
            ("main.tsx", Some("tsx")),
            ("notes.org", None),
        ] {
            assert_eq!(language_for_path(Path::new(path)), expected);
        }
    }

    #[test]
    fn typst_highlights_code_math_and_nested_unicode_markup() {
        let source = "= 标题 *粗体😀*\n#let size = 12pt\n#text(\"你好😀\") // 注释\n$ x^2 $";
        for language in ["typst", "typ", " Typst "] {
            let spans = highlight_code(language, source).unwrap();
            for (text, expected) in [
                ("标题", CodeHighlightKind::Attribute),
                ("粗体😀", CodeHighlightKind::Attribute),
                ("let", CodeHighlightKind::Keyword),
                ("12pt", CodeHighlightKind::Number),
                ("text", CodeHighlightKind::Function),
                ("\"你好😀\"", CodeHighlightKind::String),
                ("// 注释", CodeHighlightKind::Comment),
                ("^", CodeHighlightKind::Operator),
            ] {
                let start = source.find(text).unwrap();
                assert!(
                    spans.iter().any(|span| {
                        span.start <= start
                            && span.end >= start + text.len()
                            && std::mem::discriminant(&span.kind)
                                == std::mem::discriminant(&expected)
                    }),
                    "missing {expected:?} for {text} in {language}"
                );
            }
            assert!(spans.iter().all(|span| span.start < span.end
                && source.is_char_boundary(span.start)
                && source.is_char_boundary(span.end)));
            assert!(spans.windows(2).all(|pair| pair[0].end <= pair[1].start));
        }
    }

    #[test]
    fn typst_accepts_empty_and_unfinished_source() {
        assert!(highlight_code("typst", "").unwrap().is_empty());
        let source = "#text(\"未完成😀";
        let spans = highlight_code("typst", source).unwrap();
        assert!(!spans.is_empty());
        assert!(spans.iter().all(|span| span.end <= source.len()
            && source.is_char_boundary(span.start)
            && source.is_char_boundary(span.end)));
    }

    #[test]
    fn typst_nested_code_overrides_markup_without_comment_colored_hashes() {
        let source = "= 标题 #text(\"中文😀\")\n#let enabled = true";
        let spans = highlight_code("typst", source).unwrap();
        for (token, kind) in [
            ("标题", CodeHighlightKind::Attribute),
            ("#", CodeHighlightKind::Punctuation),
            ("text", CodeHighlightKind::Function),
            ("\"中文😀\"", CodeHighlightKind::String),
            ("true", CodeHighlightKind::Boolean),
        ] {
            let offset = source.find(token).unwrap();
            let span = spans
                .iter()
                .find(|span| span.start <= offset && offset < span.end)
                .unwrap();
            assert_eq!(
                std::mem::discriminant(&span.kind),
                std::mem::discriminant(&kind),
                "{token}"
            );
        }
        assert!(spans.windows(2).all(|pair| pair[0].end <= pair[1].start));
    }
}
