//! Source-addressed Markdown structures. The parser determines structure and nesting;
//! display substitutions retain the original offsets of editable contents.
use std::{ops::Range, sync::Arc};

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Parser, Tag};

use super::{PARSER_OPTIONS, fence_close, fence_open};
use crate::document::{
    ByteOffset, ByteRange, DocumentSnapshot, TextEdit, TextProjection, TextSnapshot,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MarkdownFace {
    Bold,
    Italic,
    Strike,
    Code,
    Math(crate::org_syntax::math::Formula),
    Link(String),
    Image(String),
    Heading(u8),
    Footnote(String),
    FootnoteDefinition(String),
    Table,
    IndentedCode,
    TaskMarker(bool),
    Marker,
}

#[derive(Debug)]
struct Node {
    source: Range<usize>,
    face: MarkdownFace,
    parts: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Debug)]
struct Block {
    start: usize,
    end: usize,
    independent_block: bool,
    levels: Arc<[Vec<Node>]>,
}

#[derive(Clone, Debug)]
struct BlockChunk {
    start: usize,
    end: usize,
    blocks: Arc<[Block]>,
}

#[derive(Default, Debug)]
pub(crate) struct MarkdownIndex {
    chunks: Vec<BlockChunk>,
    has_definitions: bool,
    pub(in crate::document) parsed_range: Range<usize>,
}

fn bytes(range: Range<usize>) -> ByteRange {
    ByteRange::new(range.start as u64, range.end as u64)
}

fn hide(range: Range<usize>) -> (Range<usize>, String) {
    (range, String::new())
}

impl MarkdownIndex {
    pub(crate) fn parse(text: &str) -> Self {
        let _span = tracing::info_span!("editor.markdown_parse", bytes = text.len()).entered();
        let parser = Parser::new_ext(text, PARSER_OPTIONS);
        let mut result = Self {
            parsed_range: 0..text.len(),
            has_definitions: parser.reference_definitions().iter().next().is_some(),
            ..Self::default()
        };
        let mut blocks = Vec::new();
        let mut stack = Vec::new();
        let mut nodes = Vec::new();
        let mut block = 0..0;
        let mut independent_block = false;
        let mut previous_end = 0;
        for (event, range) in parser.into_offset_iter() {
            if stack.is_empty() {
                block = range.clone();
                independent_block = matches!(
                    event,
                    Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::Table(_))
                );
            }
            // OffsetIter omits the backslash before an escaped ASCII punctuation text event.
            if matches!(event, Event::Text(_))
                && previous_end < range.start
                && text.as_bytes().get(range.start.wrapping_sub(1)) == Some(&b'\\')
                && text
                    .as_bytes()
                    .get(range.start)
                    .is_some_and(u8::is_ascii_punctuation)
                && !stack
                    .iter()
                    .any(|(tag, _, _)| matches!(tag, Tag::CodeBlock(_)))
            {
                let slash = range.start - 1;
                nodes.push(Node {
                    source: slash..range.start + 1,
                    face: MarkdownFace::Marker,
                    parts: vec![hide(slash..range.start)],
                });
            }
            match event {
                Event::Start(tag) => {
                    if matches!(tag, Tag::FootnoteDefinition(_)) {
                        result.has_definitions = true;
                    }
                    previous_end = range.start;
                    stack.push((tag, range.clone(), range.start));
                }
                Event::End(_) => {
                    let (tag, _, content_end) = stack.pop().expect("balanced Markdown events");
                    if let Some(node) = tag_node(text, range.clone(), &tag, content_end) {
                        if stack.is_empty()
                            && matches!(tag, Tag::CodeBlock(CodeBlockKind::Fenced(_)))
                        {
                            // Only an explicit closing fence guarantees a local right boundary.
                            independent_block = true;
                        }
                        nodes.push(node);
                    }
                    previous_end = range.end;
                }
                _ => {
                    if let Event::Text(value) = &event
                        && value.as_ref() == &text[range.clone()]
                        && !stack.iter().any(|(tag, _, _)| {
                            matches!(
                                tag,
                                Tag::Link { .. }
                                    | Tag::Image { .. }
                                    | Tag::CodeBlock(_)
                                    | Tag::HtmlBlock
                            )
                        })
                    {
                        for (r, info) in crate::links::scan_plain_links(
                            value,
                            crate::links::LinkFormat::Markdown,
                        ) {
                            nodes.push(Node {
                                source: range.start + r.start..range.start + r.end,
                                face: MarkdownFace::Link(info.raw.to_string()),
                                parts: Vec::new(),
                            });
                        }
                    }
                    if let Some(node) = leaf_node(
                        text,
                        range.clone(),
                        event,
                        stack
                            .iter()
                            .any(|(tag, _, _)| matches!(tag, Tag::TableCell)),
                    ) {
                        nodes.push(node);
                    }
                    previous_end = range.end;
                }
            }
            if let Some((_, _, end)) = stack.last_mut() {
                *end = (*end).max(previous_end);
            } else {
                let start = block.start;
                for node in &mut nodes {
                    node.source = node.source.start - start..node.source.end - start;
                    for (r, _) in &mut node.parts {
                        *r = r.start - start..r.end - start;
                    }
                }
                nodes.sort_by_key(|n| (n.source.start, std::cmp::Reverse(n.source.end)));
                // Each nesting level is disjoint and binary searchable, even in a large table.
                let mut levels: Vec<Vec<Node>> = Vec::new();
                for node in nodes.drain(..) {
                    if let Some(level) = levels.iter_mut().find(|level| {
                        level
                            .last()
                            .is_none_or(|last| last.source.end <= node.source.start)
                    }) {
                        level.push(node);
                    } else {
                        levels.push(vec![node]);
                    }
                }
                blocks.push(Block {
                    start,
                    end: block.end,
                    independent_block,
                    levels: levels.into(),
                });
            }
        }
        // Block coordinates are relative to a shared chunk. A local edit copies
        // one small chunk and shifts only the origins of subsequent chunks.
        for group in blocks.chunks_mut(128) {
            let start = group[0].start;
            let end = group.last().unwrap().end;
            for b in group.iter_mut() {
                b.start -= start;
                b.end -= start;
            }
            result.chunks.push(BlockChunk {
                start,
                end,
                blocks: Arc::from(&*group),
            });
        }
        result
    }

    /// Blank lines isolate paragraphs, headings, tables and explicitly closed
    /// fences when the replacement remains one block with no external dependencies.
    pub(crate) fn updated(&self, snapshot: &DocumentSnapshot, edit: &TextEdit) -> Option<Self> {
        if edit.replacement.contains(['\r', '\n']) {
            return None;
        }
        let old = edit.range.as_usize();
        let ci = self
            .chunks
            .partition_point(|c| c.end <= old.start)
            .min(self.chunks.len().saturating_sub(1));
        let chunk = self.chunks.get(ci)?;
        let i = chunk
            .blocks
            .partition_point(|b| b.end + chunk.start <= old.start)
            .min(chunk.blocks.len().saturating_sub(1));
        let block = chunk.blocks.get(i)?;
        let start = chunk.start + block.start;
        let old_end = chunk.start + block.end;
        if !block.independent_block
            || old.start < start
            || old.end > old_end
            || (old.end == old_end && (i + 1 < chunk.blocks.len() || ci + 1 < self.chunks.len()))
        {
            return None;
        }
        let shift = edit.replacement.len() as isize - old.len() as isize;
        let end = old_end.checked_add_signed(shift)?;
        // At a block boundary parsing a new prefix can affect the preceding paragraph.
        let source = snapshot.copy_range(bytes(start..end));
        let trailing_breaks = if source.ends_with('\n') { 1 } else { 2 };
        if source.starts_with(char::is_whitespace)
            || (self.has_definitions && source.contains('['))
            || source.contains("]:")
            || snapshot
                .rope
                .bytes_at(end)
                .filter(|&c| c != b'\r')
                .take(trailing_breaks)
                .any(|c| c != b'\n')
            || (start > 0
                && snapshot
                    .rope
                    .bytes_at(start)
                    .reversed()
                    .filter(|&c| c != b'\r')
                    .take(2)
                    .any(|c| c != b'\n'))
        {
            return None;
        }
        let parsed = Self::parse(&source);
        let [parsed_chunk] = parsed.chunks.as_slice() else {
            return None;
        };
        let [new] = parsed_chunk.blocks.as_ref() else {
            return None;
        };
        if !new.independent_block
            || parsed_chunk.start != 0
            || new.start != 0
            || new.end != source.len()
            || parsed.has_definitions
        {
            return None;
        }
        let mut chunks = self.chunks.clone();
        let chunk = &mut chunks[ci];
        chunk.end = chunk.end.checked_add_signed(shift)?;
        let blocks = Arc::make_mut(&mut chunk.blocks);
        blocks[i].end = end - chunk.start;
        blocks[i].levels = new.levels.clone();
        for block in &mut blocks[i + 1..] {
            block.start = block.start.checked_add_signed(shift)?;
            block.end = block.end.checked_add_signed(shift)?;
        }
        for chunk in &mut chunks[ci + 1..] {
            chunk.start = chunk.start.checked_add_signed(shift)?;
            chunk.end = chunk.end.checked_add_signed(shift)?;
        }
        Some(Self {
            chunks,
            has_definitions: self.has_definitions,
            parsed_range: start..end,
        })
    }

    fn nodes(&self, source: ByteRange) -> impl Iterator<Item = (usize, &Node)> {
        let start = source.start.0 as usize;
        let end = source.end.0 as usize;
        let ci = self.chunks.partition_point(|c| c.end < start);
        self.chunks[ci..]
            .iter()
            .take_while(move |c| c.start <= end)
            .flat_map(move |chunk| {
                let first = chunk
                    .blocks
                    .partition_point(|b| chunk.start + b.end < start);
                chunk.blocks[first..]
                    .iter()
                    .take_while(move |b| chunk.start + b.start <= end)
                    .flat_map(move |block| {
                        let base = chunk.start + block.start;
                        block.levels.iter().flat_map(move |level| {
                            let i = level.partition_point(|n| base + n.source.end < start);
                            level[i..]
                                .iter()
                                .take_while(move |n| base + n.source.start <= end)
                                .map(move |n| (base, n))
                        })
                    })
            })
    }

    pub(crate) fn block_face(&self, r: ByteRange) -> Option<(ByteRange, &MarkdownFace)> {
        self.nodes(r).find_map(|(base, n)| {
            matches!(
                n.face,
                MarkdownFace::Heading(_) | MarkdownFace::Table | MarkdownFace::IndentedCode
            )
            .then(|| (bytes(base + n.source.start..base + n.source.end), &n.face))
        })
    }

    pub(crate) fn task_marker(&self, range: ByteRange) -> Option<(ByteRange, bool)> {
        self.nodes(range).find_map(|(base, node)| {
            let MarkdownFace::TaskMarker(checked) = node.face else {
                return None;
            };
            let marker = bytes(base + node.source.start..base + node.source.end);
            (range.start <= marker.start && marker.end <= range.end).then_some((marker, checked))
        })
    }

    pub(crate) fn table(&self, r: ByteRange) -> Option<ByteRange> {
        self.block_face(r)
            .and_then(|(range, face)| (*face == MarkdownFace::Table).then_some(range))
    }

    pub(crate) fn standalone_image(&self, range: ByteRange, text: &str) -> Option<&str> {
        let trimmed = text.trim();
        let start = range.start.0 as usize + text.len() - text.trim_start().len();
        self.nodes(range).find_map(|(b, n)| {
            if let MarkdownFace::Image(path) = &n.face
                && b + n.source.start == start
                && n.source.len() == trimmed.len()
            {
                Some(path.as_str())
            } else {
                None
            }
        })
    }

    pub(crate) fn footnote_offset(&self, label: &str) -> Option<ByteOffset> {
        let folded = label.to_lowercase();
        self.nodes(ByteRange::new(0, u64::MAX))
            .find_map(|(base, node)| {
                if let MarkdownFace::FootnoteDefinition(id) = &node.face
                    && id.to_lowercase() == folded
                {
                    Some(ByteOffset((base + node.source.start) as u64))
                } else {
                    None
                }
            })
    }

    pub(crate) fn is_link(&self, at: ByteRange) -> bool {
        self.nodes(at)
            .any(|(_, n)| matches!(n.face, MarkdownFace::Link(_) | MarkdownFace::Image(_)))
    }

    /// Destination as authored, preserving titles, escapes and reference-style spelling.
    pub(crate) fn link_destination(
        &self,
        snapshot: &DocumentSnapshot,
        at: ByteRange,
    ) -> Option<(ByteRange, ByteRange)> {
        let (base, node) = self
            .nodes(at)
            .filter(|(_, n)| matches!(n.face, MarkdownFace::Link(_) | MarkdownFace::Image(_)))
            .min_by_key(|(_, n)| n.source.len())?;
        let owner = bytes(base + node.source.start..base + node.source.end);
        let raw = snapshot.copy_range(owner);
        if raw.starts_with('<') {
            return Some((
                owner,
                bytes(owner.start.0 as usize + 1..owner.end.0 as usize - 1),
            ));
        }
        if !raw.starts_with(['[', '!']) {
            return Some((owner, owner));
        }
        let close = node
            .parts
            .last()
            .map(|(r, _)| r.start - node.source.start)
            .or_else(|| raw.find(']'))?;
        let suffix = raw.get(close + 1..)?;
        let (owner, offset, source) = if let Some(rest) = suffix.strip_prefix('(') {
            (owner, owner.start.0 as usize + close + 2, rest.to_owned())
        } else {
            let label = suffix
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .filter(|s| !s.is_empty())
                .unwrap_or(&raw[usize::from(raw.starts_with('!')) + 1..close]);
            let document = snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes()));
            let parser = Parser::new_ext(&document, PARSER_OPTIONS);
            let def = parser.reference_definitions().get(label)?;
            let raw = &document[def.span.clone()];
            let end = raw.find("]:")? + 2;
            (
                bytes(def.span.clone()),
                def.span.start + end,
                raw[end..].to_owned(),
            )
        };
        let trimmed = source.trim_start();
        let start = offset + source.len() - trimmed.len();
        let angle = trimmed.starts_with('<');
        let mut depth = 0usize;
        let mut escaped = false;
        let prefix = usize::from(angle);
        let mut end = trimmed.len();
        for (i, ch) in trimmed[prefix..].char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '>' if angle => {
                    end = i + prefix;
                    break;
                }
                '(' if !angle => depth += 1,
                ')' if !angle && depth > 0 => depth -= 1,
                ')' if !angle => {
                    end = i;
                    break;
                }
                _ if !angle && ch.is_whitespace() => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        Some((owner, bytes(start + prefix..start + end)))
    }

    pub(crate) fn formulas(
        &self,
        range: ByteRange,
    ) -> impl Iterator<Item = (ByteRange, &crate::org_syntax::math::Formula)> {
        self.nodes(range).filter_map(|(b, n)| {
            if let MarkdownFace::Math(formula) = &n.face {
                Some((bytes(b + n.source.start..b + n.source.end), formula))
            } else {
                None
            }
        })
    }

    pub(crate) fn structure(&self, source: ByteRange, marker_only: bool) -> Option<ByteRange> {
        let r = source.as_usize();
        self.nodes(source)
            .filter(|(base, n)| {
                let contains = n.source.start + base <= r.start && r.end <= n.source.end + base;
                contains
                    && (!marker_only
                        || n.parts
                            .iter()
                            .any(|(p, _)| p.start + base < r.end && r.start < p.end + base))
            })
            .min_by_key(|(_, n)| n.source.len())
            .map(|(base, n)| bytes(base + n.source.start..base + n.source.end))
    }

    pub(crate) fn exact(&self, source: ByteRange) -> bool {
        self.nodes(source)
            .any(|(b, n)| bytes(b + n.source.start..b + n.source.end) == source)
    }

    pub(crate) fn project(
        &self,
        start: ByteOffset,
        display: &TextProjection,
        reveals: &[ByteRange],
        mut face: impl FnMut(Range<usize>, &MarkdownFace) -> bool,
    ) -> TextProjection {
        let base = start.0 as usize;
        let end = base + display.display_to_source(display.text.len());
        let mut edits = Vec::new();
        for (b, n) in self.nodes(bytes(base..end)) {
            let owner = b + n.source.start..b + n.source.end;
            if reveals.iter().any(|r| {
                let r = r.as_usize();
                (matches!(n.face, MarkdownFace::Math(_))
                    && r.start < owner.end
                    && owner.start < r.end)
                    || (r.start <= owner.start && owner.end <= r.end)
                    || n.parts
                        .iter()
                        .any(|(p, _)| r.start < b + p.end && b + p.start < r.end)
            }) {
                continue;
            }
            let from = owner.start.max(base);
            let to = owner.end.min(end);
            if from < to && face(display.display_range(from - base..to - base), &n.face) {
                edits.push((
                    display.display_range(from - base..to - base),
                    if from == owner.start {
                        "\u{fffc}".to_owned()
                    } else {
                        String::new()
                    },
                ));
                continue;
            }
            let first = n.parts.partition_point(|(p, _)| b + p.end <= base);
            for (p, value) in n.parts[first..]
                .iter()
                .take_while(|(p, _)| b + p.start < end)
            {
                let from = (b + p.start).max(base);
                let to = (b + p.end).min(end);
                if from < to {
                    edits.push((
                        display.display_range(from - base..to - base),
                        if from == b + p.start {
                            value.clone()
                        } else {
                            String::new()
                        },
                    ));
                }
            }
        }
        edits.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
        // A replaced parent prefix can contain a child marker (e.g. a task bullet).
        let mut cursor = 0;
        TextProjection::new(&*display.text).replace(edits.into_iter().filter(|(r, _)| {
            if r.start < cursor || r.is_empty() {
                return false;
            }
            cursor = r.end;
            true
        }))
    }
}

fn tag_node(text: &str, range: Range<usize>, tag: &Tag<'_>, content_end: usize) -> Option<Node> {
    let raw = &text[range.clone()];
    let start = range.start;
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let end = start + trimmed.len();
    let mut parts = Vec::new();
    let face = match tag {
        Tag::Strong | Tag::Emphasis | Tag::Strikethrough => {
            let n = match tag {
                Tag::Strong => 2,
                Tag::Emphasis => 1,
                _ => raw.bytes().take_while(|&b| b == b'~').count().min(2),
            };
            parts.extend([hide(start..start + n), hide(end - n..end)]);
            match tag {
                Tag::Strong => MarkdownFace::Bold,
                Tag::Emphasis => MarkdownFace::Italic,
                _ => MarkdownFace::Strike,
            }
        }
        Tag::Link {
            link_type,
            dest_url,
            ..
        }
        | Tag::Image {
            link_type,
            dest_url,
            ..
        } => {
            let image = matches!(tag, Tag::Image { .. });
            let auto = matches!(link_type, LinkType::Autolink | LinkType::Email);
            let opening = if image { 2 } else { 1 };
            if !raw.starts_with(if auto {
                "<"
            } else if image {
                "!["
            } else {
                "["
            }) {
                return None;
            }
            let close = if auto {
                end - 1
            } else {
                let pos = content_end.max(start + opening);
                pos + text.get(pos..end)?.find(']')?
            };
            if close > start + opening {
                parts.extend([hide(start..start + opening), hide(close..end)]);
            }
            if image {
                MarkdownFace::Image(dest_url.to_string())
            } else {
                MarkdownFace::Link(dest_url.to_string())
            }
        }
        Tag::Heading { level, .. } => {
            if raw.starts_with('#') {
                let count = raw.bytes().take_while(|&c| c == b'#').count();
                let title =
                    start + count + trimmed[count..].len() - trimmed[count..].trim_start().len();
                // Leave an editable marker for empty headings.
                if title < end {
                    parts.push(hide(start..title));
                }
                if content_end >= title
                    && content_end < end
                    && text[content_end..end].trim().bytes().all(|c| c == b'#')
                {
                    parts.push(hide(content_end..end));
                }
            } else if let Some((_, marker)) = trimmed.rsplit_once('\n') {
                parts.push(hide(end - marker.len()..end));
            }
            MarkdownFace::Heading(*level as u8)
        }
        Tag::BlockQuote(_) => {
            // A nested quote has a separate parser event. Address each depth on continuation lines.
            let line_start = text[..start].rfind('\n').map_or(0, |p| p + 1);
            let depth = text[line_start..start]
                .bytes()
                .filter(|b| *b == b'>')
                .count();
            let mut offset = start;
            for (i, line) in raw.split_inclusive('\n').enumerate() {
                let mut prefix = 0;
                for _ in 0..=if i == 0 { 0 } else { depth } {
                    prefix +=
                        line[prefix..].len() - line[prefix..].trim_start_matches([' ', '\t']).len();
                    if line.as_bytes().get(prefix) != Some(&b'>') {
                        break;
                    }
                    if i == 0 || line[..prefix].bytes().filter(|b| *b == b'>').count() == depth {
                        parts.push((offset + prefix..offset + prefix + 1, "│".into()));
                        break;
                    }
                    prefix += 1;
                }
                offset += line.len();
            }
            MarkdownFace::Marker
        }
        Tag::Item => {
            let first = raw.as_bytes().first()?;
            if matches!(first, b'*' | b'+' | b'-') {
                parts.push((start..start + 1, "•".into()));
            } else if first.is_ascii_digit() {
                let n = raw.bytes().take_while(u8::is_ascii_digit).count();
                if raw.as_bytes().get(n) == Some(&b')') {
                    parts.push((start + n..start + n + 1, ".".into()));
                }
            }
            MarkdownFace::Marker
        }
        Tag::FootnoteDefinition(id) => MarkdownFace::FootnoteDefinition(id.to_string()),
        Tag::Table(_) => MarkdownFace::Table,
        Tag::CodeBlock(CodeBlockKind::Indented) => MarkdownFace::IndentedCode,
        Tag::CodeBlock(CodeBlockKind::Fenced(_)) => {
            let (open, rest) = trimmed.split_once('\n')?;
            let (marker, count, _) = fence_open(open)?;
            let last = rest.rsplit('\n').next()?.trim_end_matches('\r');
            let ending = last.trim_start_matches([' ', '\t', '>']);
            if content_end > end - ending.len() || !fence_close(ending, marker, count) {
                return None;
            }
            MarkdownFace::Marker
        }
        _ => return None,
    };
    Some(Node {
        source: start..end,
        parts,
        face,
    })
}

fn leaf_node(text: &str, r: Range<usize>, event: Event<'_>, in_cell: bool) -> Option<Node> {
    let raw = &text[r.clone()];
    let (face, parts) = match event {
        Event::Code(code) => {
            let n = raw.bytes().take_while(|&c| c == b'`').count();
            let inner = &raw[n..raw.len() - n];
            let pad = usize::from(
                inner.starts_with([' ', '\n', '\r'])
                    && inner.ends_with([' ', '\n', '\r'])
                    && inner.bytes().any(|c| !matches!(c, b' ' | b'\n' | b'\r')),
            );
            let mut parts = vec![hide(r.start..r.start + n + pad)];
            if in_cell && inner.contains("\\|") && code.len() < inner.len() {
                parts.extend(
                    inner
                        .match_indices("\\|")
                        .map(|(i, _)| hide(r.start + n + i..r.start + n + i + 1)),
                );
            }
            parts.push(hide(r.end - n - pad..r.end));
            (MarkdownFace::Code, parts)
        }
        Event::InlineMath(_) | Event::DisplayMath(_) => {
            let formula = crate::org_syntax::math::Formula::from_delimited(raw)?;
            let n = if matches!(event, Event::DisplayMath(_)) {
                2
            } else {
                1
            };
            (
                MarkdownFace::Math(formula),
                vec![hide(r.start..r.start + n), hide(r.end - n..r.end)],
            )
        }
        Event::TaskListMarker(checked) => {
            // The parser may include indentation before the opening bracket.
            return Some(Node {
                source: r.start + raw.find('[')?..r.end,
                face: MarkdownFace::TaskMarker(checked),
                parts: Vec::new(),
            });
        }
        Event::Rule => (
            MarkdownFace::Marker,
            vec![(r.start..r.start + raw.trim_end().len(), "────────".into())],
        ),
        Event::FootnoteReference(id) => (
            MarkdownFace::Footnote(format!("[^{id}]")),
            vec![(r.clone(), format!("〔{id}〕"))],
        ),
        Event::Text(value) if raw.starts_with('&') && raw != value.as_ref() => {
            (MarkdownFace::Marker, vec![(r.clone(), value.to_string())])
        }
        Event::HardBreak => (
            MarkdownFace::Marker,
            vec![hide(
                r.start..r.start + raw.trim_end_matches(['\r', '\n']).len(),
            )],
        ),
        _ => return None,
    };
    Some(Node {
        source: r,
        face,
        parts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible(source: &str) -> String {
        let index = MarkdownIndex::parse(source);
        let mut offset = 0;
        source
            .split_inclusive('\n')
            .map(|line| {
                let text = line.strip_suffix('\n').unwrap_or(line);
                let display = index.project(
                    ByteOffset(offset),
                    &TextProjection::new(text),
                    &[],
                    |_, _| false,
                );
                offset += line.len() as u64;
                display.text + if line.ends_with('\n') { "\n" } else { "" }
            })
            .collect()
    }

    #[test]
    fn markdown_display_preserves_literal_context_and_nested_ranges() {
        for (input, expected) in [
            ("# Map #", "Map"),
            ("#   ", "#   "),
            ("Winter\n======", "Winter\n"),
            ("<https://example.org> &amp; \\*", "https://example.org & *"),
            ("[](/a) []()", "[](/a) []()"),
            ("A **red *kite*** and ~~cloud~~", "A red kite and cloud"),
            ("*across\nlines*", "across\nlines"),
            ("- [x] Ready", "• [x] Ready"),
            ("> > Wind\n> > rain", "│ │ Wind\n│ │ rain"),
            ("~~~~txt\n*literal*\n~~~~~", "~~~~txt\n*literal*\n~~~~~"),
            ("~~~txt\n*literal*\n~~", "~~~txt\n*literal*\n~~"),
            ("<div>\n**literal**\n</div>", "<div>\n**literal**\n</div>"),
            ("[$x$][eq]\n\n[eq]: /math", "x\n\n[eq]: /math"),
            ("[**A**](page \"title\")", "A"),
            ("![Map](a.png)", "Map"),
            ("$v$ and $$w$$", "v and w"),
            ("    *literal*", "    *literal*"),
            ("See [^n]\n\n[^n]: More", "See 〔n〕\n\n[^n]: More"),
            ("\\*literal\\*", "*literal*"),
            ("See [^missing]", "See [^missing]"),
            ("A | B\n---|---\n` x\\|y ` | z", "A | B\n---|---\nx|y | z"),
        ] {
            assert_eq!(visible(input), expected, "{input:?}");
        }
    }

    #[test]
    fn markdown_edits_bound_local_work_and_refresh_distant_dependencies() {
        use crate::document::{DocumentBuffer, EditTransaction};
        let long = "λ".repeat(24_000);
        let body = "Short **paragraph**.\n\n".repeat(2_000);
        let doc = format!(
            "~~~\ncode\n~~~\n\n[First][map]\n\nName | Height\n---|---\nLark | 5\n\n{body}{long}\n\n[map]: guide.md"
        );
        for (needle, replacement, budget, expected) in [
            ("paragraph", "entry", 24, "First"),
            ("code", "*literal*", 32, "First"),
            ("Lark", "Finch", 48, "First"),
            (long.as_str(), "long section", 26, "First"),
            ("~~~\n\n", "~~\n\n", doc.len(), "[First][map]"),
            ("[map]:", "[new]:", doc.len(), "[First][map]"),
        ] {
            let mut buffer = DocumentBuffer::from_utf8(doc.as_bytes().to_vec()).unwrap();
            let before = buffer.snapshot();
            before.markdown_index();
            let start = doc.find(needle).unwrap();
            buffer
                .commit(EditTransaction::new(
                    before.revision(),
                    vec![TextEdit::new(
                        bytes(start..start + needle.len()),
                        replacement,
                    )],
                ))
                .unwrap();
            let snapshot = buffer.snapshot();
            let index = snapshot.markdown_index();
            assert!(index.parsed_range.len() <= budget + replacement.len());
            let range = snapshot
                .line_content_range(crate::document::LineIndex(4))
                .unwrap();
            let row = index.project(
                range.start,
                &TextProjection::new(snapshot.copy_range(range)),
                &[],
                |_, _| false,
            );
            assert_eq!(row.text, expected);
        }
    }

    #[test]
    fn markdown_edit_index_matches_a_fresh_parse_including_edits_in_gaps() {
        use crate::document::{DocumentBuffer, EditTransaction};
        for source in [
            "Here\n\n**there**\n",
            "A\n\n\n\n中\n\nDone",
            "A\n\n[bird][id]\n\n[id]: /old",
            "    # Code\n\n*X*",
        ] {
            for (start, _) in source.char_indices().chain([(source.len(), ' ')]) {
                for replacement in ["*", "α", "\n~~", "[id]: /new"] {
                    let mut buffer = DocumentBuffer::from_utf8(source.as_bytes().to_vec()).unwrap();
                    let before = buffer.snapshot();
                    before.markdown_index();
                    buffer
                        .commit(EditTransaction::new(
                            before.revision(),
                            vec![TextEdit::new(bytes(start..start), replacement)],
                        ))
                        .unwrap();
                    let snapshot = buffer.snapshot();
                    let updated = snapshot.copy_range(bytes(0..snapshot.len_bytes() as usize));
                    let projected = snapshot
                        .markdown_index()
                        .project(
                            ByteOffset(0),
                            &TextProjection::new(&*updated),
                            &[],
                            |_, _| false,
                        )
                        .text;
                    assert_eq!(
                        projected,
                        MarkdownIndex::parse(&updated)
                            .project(
                                ByteOffset(0),
                                &TextProjection::new(&*updated),
                                &[],
                                |_, _| false
                            )
                            .text,
                        "{updated:?}"
                    );
                }
            }
        }
    }
}
