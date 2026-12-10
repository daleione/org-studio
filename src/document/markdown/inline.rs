use super::PARSER_OPTIONS;
use crate::org_syntax::inline::{InlineKind, InlineSpan, InlineText};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::sync::Arc;

pub(crate) fn parse_markdown_inline(source: &str) -> InlineText {
    // pulldown-cmark always starts in block context. A heading title such as `2. Design`
    // would therefore be reinterpreted as an ordered-list item and lose its marker. Prefixing
    // one ordinary paragraph fragment forces the parser into inline context; both rendered and
    // source ranges are rebased before the result leaves this function.
    const INLINE_CONTEXT_PREFIX: &str = "p: ";
    type InlineTag = (TagEnd, InlineKind, usize, usize, Option<Arc<str>>);
    let wrapped = format!("{INLINE_CONTEXT_PREFIX}{source}");
    let options = PARSER_OPTIONS.difference(Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES);
    let mut result = InlineText::default();
    let mut stack: Vec<InlineTag> = Vec::new();
    for (event, source_range) in Parser::new_ext(&wrapped, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                let kind = match &tag {
                    Tag::Strong => Some(InlineKind::Bold),
                    Tag::Emphasis => Some(InlineKind::Italic),
                    Tag::Strikethrough => Some(InlineKind::Strike),
                    Tag::Link { .. } => Some(InlineKind::Link),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let target = match &tag {
                        Tag::Link { dest_url, .. } => Some(Arc::from(dest_url.as_ref())),
                        _ => None,
                    };
                    stack.push((
                        tag.to_end(),
                        kind,
                        result.text.len(),
                        source_range.start,
                        target,
                    ));
                }
            }
            Event::End(end) => {
                if let Some(index) = stack.iter().rposition(|(expected, ..)| *expected == end) {
                    let (_, kind, start, source_start, target) = stack.remove(index);
                    if start < result.text.len() {
                        result.spans.push(InlineSpan {
                            kind,
                            source: source_start..source_range.end,
                            range: start..result.text.len(),
                            target,
                        });
                    }
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                result.text.push_str(&text)
            }
            Event::Code(text) => {
                let start = result.text.len();
                result.text.push_str(&text);
                result.spans.push(InlineSpan {
                    kind: InlineKind::Code,
                    source: source_range,
                    range: start..result.text.len(),
                    target: None,
                });
            }
            Event::InlineMath(_) | Event::DisplayMath(_) => {
                let start = result.text.len();
                result.text.push_str(&wrapped[source_range.clone()]);
                result.spans.push(InlineSpan {
                    kind: InlineKind::Latex,
                    source: source_range,
                    range: start..result.text.len(),
                    target: None,
                });
            }
            Event::SoftBreak => result.text.push(' '),
            Event::HardBreak => result.text.push('\n'),
            Event::TaskListMarker(checked) => {
                result.text.push_str(if checked { "[x] " } else { "[ ] " })
            }
            _ => {}
        }
    }
    if !result.text.starts_with(INLINE_CONTEXT_PREFIX) {
        return InlineText {
            text: source.to_owned(),
            spans: Vec::new(),
        };
    }
    result.text.drain(..INLINE_CONTEXT_PREFIX.len());
    result.spans.retain_mut(|span| {
        if span.range.start < INLINE_CONTEXT_PREFIX.len()
            || span.source.start < INLINE_CONTEXT_PREFIX.len()
        {
            return false;
        }
        span.range.start -= INLINE_CONTEXT_PREFIX.len();
        span.range.end -= INLINE_CONTEXT_PREFIX.len();
        span.source.start -= INLINE_CONTEXT_PREFIX.len();
        span.source.end -= INLINE_CONTEXT_PREFIX.len();
        true
    });
    result.spans.sort_by_key(|span| span.range.start);
    result
}

impl super::MarkdownIndex {
    /// Reading styles for one displayed line, resolved in the context of its source document.
    pub(crate) fn inline_for_row(
        &self,
        start: crate::document::ByteOffset,
        display: &crate::document::TextProjection,
        reveals: &[crate::document::ByteRange],
    ) -> InlineText {
        use super::MarkdownFace;
        let mut spans = Vec::new();
        let projection = self.project(start, display, reveals, |range, face| {
            let (kind, target) = match face {
                MarkdownFace::Bold => (InlineKind::Bold, None),
                MarkdownFace::Italic => (InlineKind::Italic, None),
                MarkdownFace::Strike => (InlineKind::Strike, None),
                MarkdownFace::Code => (InlineKind::Code, None),
                MarkdownFace::Math(_) => (InlineKind::Latex, None),
                MarkdownFace::Link(target) | MarkdownFace::Image(target) => {
                    (InlineKind::Link, Some(Arc::from(target.as_str())))
                }
                MarkdownFace::Footnote(target) => (
                    InlineKind::FootnoteReference,
                    Some(Arc::from(target.as_str())),
                ),
                _ => return false,
            };
            spans.push(InlineSpan {
                kind,
                source: display.display_to_source(range.start)
                    ..display.display_to_source(range.end),
                range,
                target,
            });
            false
        });
        spans.retain_mut(|span| {
            span.range = projection.display_range(span.range.clone());
            !span.range.is_empty()
        });
        InlineText {
            text: projection.text,
            spans,
        }
    }
}
