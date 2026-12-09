mod json;
pub(super) use json::{InlineClose, JsonFoldSummary, SummaryEntry, SummaryKind};

use crate::document::{
    ByteOffset, DocumentFormat, DocumentId, DocumentSnapshot, HeadingIndex, LineIndex,
    LocalVisibility, OutlineHeading, Revision, RevisionDelta, RevisionRange, TextSnapshot,
    global_outline_visibility, next_local_visibility,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::Arc,
};

pub(super) use crate::document::GlobalVisibility;

pub(super) const FOLD_MARKER: &str = "...";

#[derive(Default)]
pub(super) struct EditorFoldState {
    headings: Vec<FoldedHeading>,
    blocks: Vec<FoldedBlock>,
    pub(super) global: GlobalVisibility,
    json_tree: Option<json::JsonFoldTree>,
    json_build_pending: bool,
    embedded_json: RefCell<BTreeMap<u64, (u64, json::JsonFoldTree)>>,
    heading_cache: RefCell<Option<CachedHeadingIndex>>,
}

struct FoldedHeading {
    source: RevisionRange,
    visibility: LocalVisibility,
}

struct FoldedBlock {
    json: bool,
    source: RevisionRange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct BlockRegion {
    source: crate::document::ByteRange,
    start_line: u64,
    /// Exclusive end of the lines hidden after the opening line.
    end_line: u64,
}

struct CachedHeadingIndex {
    document_id: DocumentId,
    revision: Revision,
    format: DocumentFormat,
    index: Arc<HeadingIndex>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum HeadingEdge {
    Before(u64),
    After(u64),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct EditorFoldProjection {
    pub(super) hidden_ranges: Vec<std::ops::Range<u64>>,
    pub(super) marker_lines: HashSet<u64>,
    /// Heading margins suppressed where the outline brings two titles together.
    pub(super) compact_edges: HashSet<HeadingEdge>,
}

impl EditorFoldProjection {
    fn hidden_range_at(&self, line: u64) -> Option<&std::ops::Range<u64>> {
        let next = self.hidden_ranges.partition_point(|r| r.end <= line);
        self.hidden_ranges.get(next).filter(|r| r.start <= line)
    }

    pub(super) fn is_hidden(&self, line: u64) -> bool {
        self.hidden_range_at(line).is_some()
    }

    pub(super) fn visible_anchor(&self, line: u64) -> u64 {
        self.hidden_range_at(line)
            .map_or(line, |gap| gap.start.checked_sub(1).unwrap_or(gap.end))
    }
}

impl super::SemanticEditor {
    pub(super) fn prepare_json_folds(
        &mut self,
        snapshot: &DocumentSnapshot,
        cx: &mut gpui::Context<Self>,
    ) {
        if !is_json(self.session.read(cx).syntax_path())
            || self.folds.json_build_pending
            || self
                .folds
                .json_tree
                .as_ref()
                .is_some_and(|tree| tree.matches(snapshot))
        {
            return;
        }
        self.folds.json_build_pending = true;
        let snapshot = snapshot.clone();
        let task = cx
            .background_executor()
            .spawn(async move { json::JsonFoldTree::parse(&snapshot, None) });
        cx.spawn(async move |editor, cx| {
            let tree = task.await;
            let _ = editor.update(cx, |editor, cx| {
                editor.folds.json_build_pending = false;
                if is_json(editor.session.read(cx).syntax_path())
                    && tree.matches(&editor.snapshot(cx))
                {
                    editor.folds.json_tree = Some(tree);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn has_fold_marker(&self, line: u64) -> bool {
        self.fold_animation
            .as_ref()
            .filter(|a| a.changing_markers.contains(&line))
            .map_or_else(|| self.display_map.folds(), |a| &a.target)
            .marker_lines
            .contains(&line)
    }

    pub(super) fn disclosure_openness(&self, line: u64) -> f32 {
        if let Some(animation) = &self.fold_animation
            && animation.changing_markers.contains(&line)
        {
            return if animation.target.marker_lines.contains(&line) {
                animation.remaining()
            } else {
                1. - animation.remaining()
            };
        }
        f32::from(!self.has_fold_marker(line))
    }

    pub(super) fn refresh_fold_view(
        &mut self,
        snapshot: &DocumentSnapshot,
        reveal: Option<std::ops::Range<u64>>,
        cx: &gpui::App,
    ) {
        self.finish_fold_animation();
        let path = self.session.read(cx).syntax_path();
        if DocumentFormat::detect(path).is_some() {
            let lines = self
                .folds
                .blocks
                .iter()
                .filter(|b| b.json)
                .map(|b| snapshot.line_of_byte(b.source.range.start))
                .collect::<Vec<_>>();
            self.folds
                .prepare_json_lines(path, snapshot, &lines, &self.syntax_service);
        }
        let projection = self.folds.projection_revealing(path, snapshot, reveal);
        self.apply_fold_view(Arc::new(projection));
    }

    pub(super) fn apply_fold_view(&mut self, projection: Arc<EditorFoldProjection>) {
        if self.display_map.set_fold_layout(projection) {
            self.minimap.cancel_layout_preparation();
            self.minimap.invalidate_raster();
        }
    }
}

impl EditorFoldState {
    pub(super) fn toggle_heading(
        &mut self,
        path: &Path,
        snapshot: &DocumentSnapshot,
        line: u64,
    ) -> bool {
        let Ok(range) = snapshot.line_content_range(LineIndex(line)) else {
            return false;
        };
        let index = self.heading_index(path, snapshot);
        let Some((heading_index, heading)) = index
            .as_slice()
            .iter()
            .copied()
            .enumerate()
            .find(|(_, heading)| heading.start == range.start)
        else {
            return false;
        };
        let subtree_end = heading_subtree_end(
            semantic_line_count(snapshot),
            index.as_slice(),
            heading_index,
        );
        if subtree_end == heading.line + 1 {
            return false;
        }
        let existing = self
            .headings
            .iter()
            .position(|heading| heading.source.range.start == range.start);
        let has_children =
            !direct_child_indices(index.as_slice(), heading_index, subtree_end).is_empty();
        let current = if self.global == GlobalVisibility::All {
            existing.map(|index| self.headings[index].visibility)
        } else {
            let projection = self.projection(path, snapshot);
            if projection
                .hidden_ranges
                .iter()
                .any(|hidden| hidden.start <= heading.line + 1 && hidden.end >= subtree_end)
            {
                Some(LocalVisibility::Folded)
            } else if projection
                .hidden_ranges
                .iter()
                .any(|hidden| hidden.start < subtree_end && hidden.end > heading.line + 1)
            {
                Some(LocalVisibility::Children)
            } else {
                None
            }
        };
        self.set_heading_visibility(
            snapshot,
            range,
            next_local_visibility(current, has_children),
        );
        true
    }

    fn set_heading_visibility(
        &mut self,
        snapshot: &DocumentSnapshot,
        range: crate::document::ByteRange,
        visibility: LocalVisibility,
    ) {
        self.headings
            .retain(|heading| heading.source.range.start != range.start);
        // An expanded subtree is an explicit exception to a global folded view.
        if visibility != LocalVisibility::Subtree || self.global != GlobalVisibility::All {
            self.headings.push(FoldedHeading {
                source: snapshot.revision_range(range),
                visibility,
            });
        }
    }

    pub(super) fn prepare_embedded_json(
        &self,
        path: &Path,
        snapshot: &DocumentSnapshot,
        line: u64,
        style: &super::syntax::EditorLineStyle,
    ) {
        if !style.is_json()
            || style.block.is_none()
            || self.with_json_tree(line, |_| Some(())).is_some()
        {
            return;
        }
        if DocumentFormat::detect(path).is_none() {
            return;
        }
        let Some(header) = style.source_block_header(snapshot) else {
            return;
        };
        let start = snapshot.line_of_byte(header.end);
        self.embedded_json
            .borrow_mut()
            .entry(start)
            .or_insert_with(|| {
                let body = super::syntax::source_block_body(snapshot, path, header.start)
                    .expect("classified source block");
                let last = snapshot
                    .line_of_byte(ByteOffset(body.end.0.saturating_sub(1).max(body.start.0)));
                (last, json::JsonFoldTree::parse_range(snapshot, body, None))
            });
    }

    fn with_json_tree<T>(
        &self,
        line: u64,
        f: impl FnOnce(&json::JsonFoldTree) -> Option<T>,
    ) -> Option<T> {
        if let Some(tree) = &self.json_tree {
            return f(tree);
        }
        let embedded = self.embedded_json.borrow();
        let (_, (end, tree)) = embedded.range(..=line).next_back()?;
        if line > *end {
            return None;
        }
        f(tree)
    }

    pub(super) fn prepare_json_lines(
        &self,
        path: &Path,
        snapshot: &DocumentSnapshot,
        lines: &[u64],
        syntax: &super::syntax::EditorSyntaxService,
    ) {
        if lines.is_empty() || DocumentFormat::detect(path).is_none() {
            return;
        }
        let styles =
            super::syntax::SparseEditorStyleSnapshot::query_lines(path, snapshot, lines, syntax)
                .snapshot;
        for &line in lines {
            if let Some(style) = styles.line(line) {
                self.prepare_embedded_json(path, snapshot, line, style);
            }
        }
    }

    pub(super) fn with_brackets<T>(
        &self,
        line: u64,
        f: impl FnOnce(super::brackets::BracketSyntax<'_>) -> T,
    ) -> Option<T> {
        self.with_json_tree(line, |tree| tree.brackets().map(f))
    }

    pub(super) fn json_summary(&self, line: u64) -> Option<Arc<JsonFoldSummary>> {
        self.with_json_tree(line, |tree| tree.summary(line))
    }

    pub(super) fn json_item_hint(
        &self,
        line: u64,
        index: usize,
        language: crate::i18n::Language,
    ) -> Option<String> {
        self.with_json_tree(line, |tree| tree.item_hint(line, index, language))
    }

    pub(super) fn open_json_item(&mut self, line: u64, index: usize) -> Option<ByteOffset> {
        let (target, open) = self.with_json_tree(line, |tree| {
            let target = tree.summary(line)?.entries.get(index)?.offset;
            Some((
                target,
                tree.enclosing_containers(target)
                    .collect::<std::collections::BTreeSet<_>>(),
            ))
        })?;
        self.blocks
            .retain(|block| !open.contains(&block.source.range.start));
        Some(target)
    }

    pub(super) fn json_disclosure(&self, line: u64) -> bool {
        self.with_json_tree(line, |tree| Some(tree.can_fold(line)))
            .unwrap_or(false)
    }

    pub(super) fn toggle_block(
        &mut self,
        path: &Path,
        snapshot: &DocumentSnapshot,
        line: u64,
    ) -> bool {
        if is_json(path) {
            // A keypress can arrive before the initial background parse completes.
            if !self
                .json_tree
                .as_ref()
                .is_some_and(|tree| tree.matches(snapshot))
            {
                self.json_tree = Some(json::JsonFoldTree::parse(snapshot, None));
            }
        }
        let json = self.with_json_tree(line, |tree| tree.region(line));
        let region = json.or_else(|| {
            is_block_boundary_candidate(path, snapshot, line)
                .then(|| {
                    markup_block_regions(path, snapshot)
                        .into_iter()
                        .find(|r| r.start_line == line && r.end_line > line + 1)
                })
                .flatten()
        });
        let Some(region) = region else { return false };
        if let Some(index) = self
            .blocks
            .iter()
            .position(|block| block.source.range.start == region.source.start)
        {
            self.blocks.remove(index);
        } else {
            self.blocks.push(FoldedBlock {
                json: json.is_some(),
                source: snapshot.revision_range(region.source),
            });
        }
        true
    }

    pub(super) fn apply_delta(&mut self, delta: &RevisionDelta, snapshot: &DocumentSnapshot) {
        if let Some(tree) = &mut self.json_tree {
            tree.update(delta, snapshot);
        }
        self.embedded_json
            .get_mut()
            .retain(|_, (last, tree)| tree.retain_embedded_prefix(*last, delta, snapshot));
        self.heading_cache.take();
        self.headings = self
            .headings
            .drain(..)
            .filter_map(|heading| {
                delta
                    .map_range(heading.source)
                    .ok()
                    .map(|source| FoldedHeading {
                        source,
                        visibility: heading.visibility,
                    })
            })
            .collect();
        self.blocks = self
            .blocks
            .drain(..)
            .filter_map(|block| {
                delta
                    .map_range(block.source)
                    .ok()
                    .map(|source| FoldedBlock {
                        source,
                        json: block.json,
                    })
            })
            .collect();
    }

    pub(super) fn cycle_global(&mut self, path: &Path, snapshot: &DocumentSnapshot) -> bool {
        if self.heading_index(path, snapshot).is_empty() {
            self.headings.clear();
            self.global = GlobalVisibility::All;
            return false;
        }
        self.headings.clear();
        self.global = self.global.next();
        true
    }

    pub(super) fn expand_at(&mut self, path: &Path, snapshot: &DocumentSnapshot, line: u64) {
        if let Ok(range) = snapshot.line_content_range(LineIndex(line)) {
            if self
                .heading_index(path, snapshot)
                .as_slice()
                .iter()
                .any(|heading| heading.start == range.start)
            {
                self.set_heading_visibility(snapshot, range, LocalVisibility::Subtree);
            }
            self.blocks
                .retain(|block| snapshot.line_of_byte(block.source.range.start) != line);
        }
    }

    pub(super) fn projection(
        &self,
        path: &Path,
        snapshot: &DocumentSnapshot,
    ) -> EditorFoldProjection {
        self.projection_revealing(path, snapshot, None)
    }

    pub(super) fn projection_revealing(
        &self,
        path: &Path,
        snapshot: &DocumentSnapshot,
        reveal: Option<std::ops::Range<u64>>,
    ) -> EditorFoldProjection {
        if self.global == GlobalVisibility::All
            && self.headings.is_empty()
            && self.blocks.is_empty()
        {
            return EditorFoldProjection::default();
        }
        let index = self.heading_index(path, snapshot);
        let headings = index.as_slice();
        if headings.is_empty() && self.blocks.is_empty() {
            return EditorFoldProjection::default();
        }
        let mut hidden = Vec::new();
        let mut markers = HashSet::new();
        let semantic_lines = semantic_line_count(snapshot);
        if self.global != GlobalVisibility::All {
            let outline = outline_headings(headings);
            let (visible, global_markers) =
                global_outline_visibility(semantic_lines as usize, &outline, self.global);
            hidden = complement(snapshot.len_lines(), &visible);
            markers.extend(global_markers.into_iter().map(|line| line as u64));
        }
        for folded in &self.headings {
            if let Some((index, heading)) = headings
                .iter()
                .enumerate()
                .find(|(_, heading)| heading.start == folded.source.range.start)
            {
                let end = heading_subtree_end(semantic_lines, headings, index);
                if self.global != GlobalVisibility::All {
                    // Apply local exceptions in action order, so a child can be opened
                    // after revealing its parent without expanding neighboring subtrees.
                    let body = heading.line + 1..end;
                    hidden = subtract_ranges(&hidden, std::slice::from_ref(&body));
                    markers.retain(|line| *line < heading.line || *line >= end);
                }
                if heading.line + 1 < end {
                    match folded.visibility {
                        LocalVisibility::Folded => {
                            hidden.push(heading.line + 1..end);
                            markers.insert(heading.line);
                        }
                        LocalVisibility::Children => {
                            let entry_end = headings.get(index + 1).map_or(end, |next| next.line);
                            let mut cursor = entry_end;
                            for child_index in direct_child_indices(headings, index, end) {
                                let child = headings[child_index];
                                if cursor < child.line {
                                    hidden.push(cursor..child.line);
                                }
                                let child_end =
                                    heading_subtree_end(semantic_lines, headings, child_index);
                                if child_end > child.line + 1 {
                                    markers.insert(child.line);
                                }
                                cursor = child.line + 1;
                            }
                            if cursor < end {
                                hidden.push(cursor..end);
                            }
                        }
                        LocalVisibility::Subtree => {}
                        LocalVisibility::Empty => unreachable!(),
                    }
                }
            }
        }
        if !self.blocks.is_empty() {
            let regions = std::cell::OnceCell::new();
            for folded in &self.blocks {
                let anchor = folded.source.range.start;
                let line = snapshot.line_of_byte(anchor);
                let region = if folded.json {
                    self.with_json_tree(line, |tree| tree.region(line))
                } else {
                    regions
                        .get_or_init(|| markup_block_regions(path, snapshot))
                        .iter()
                        .find(|r| r.start_line == line && r.end_line > line + 1)
                        .copied()
                };
                if let Some(region) = region
                    && region.source.start == anchor
                {
                    hidden.push(region.start_line + 1..region.end_line);
                    markers.insert(region.start_line);
                }
            }
        }
        if let Some(reveal) = reveal {
            // Remove containing folds before merging, preserving unrelated nested folds.
            hidden.retain(|range| range.end <= reveal.start || range.start >= reveal.end);
        }
        hidden.sort_by_key(|range| range.start);
        let hidden_ranges = merge(hidden);
        // A visible ellipsis must still own hidden text after search or navigation reveals a match.
        markers.retain(|line| {
            hidden_ranges
                .binary_search_by_key(&(line + 1), |r| r.start)
                .is_ok()
        });
        let mut compact_edges = HashSet::new();
        let mut gaps = hidden_ranges.iter().peekable();
        let mut previous = None;
        for heading in headings {
            let line = heading.line;
            let mut visible_start = line;
            while let Some(gap) = gaps.next_if(|gap| gap.end <= line) {
                if gap.end == line {
                    visible_start = gap.start;
                }
            }
            if gaps.peek().is_some_and(|gap| gap.start <= line) {
                continue;
            }
            if let Some(prior) = previous
                && prior + 1 == visible_start
                && (visible_start != line || self.global != GlobalVisibility::All)
            {
                compact_edges.insert(HeadingEdge::After(prior));
                compact_edges.insert(HeadingEdge::Before(line));
            }
            previous = Some(line);
        }
        EditorFoldProjection {
            hidden_ranges,
            marker_lines: markers,
            compact_edges,
        }
    }

    #[cfg(test)]
    pub(super) fn hidden_ranges(
        &self,
        path: &Path,
        snapshot: &DocumentSnapshot,
    ) -> Vec<std::ops::Range<u64>> {
        self.projection(path, snapshot).hidden_ranges
    }

    pub(super) fn heading_index(
        &self,
        path: &Path,
        snapshot: &DocumentSnapshot,
    ) -> Arc<HeadingIndex> {
        if crate::syntax_highlighting::language_for_path(path).is_some() {
            return Arc::new(HeadingIndex::default());
        }
        let format = DocumentFormat::from_path(path);
        if let Some(cached) = self.heading_cache.borrow().as_ref()
            && cached.document_id == snapshot.document_id()
            && cached.revision == snapshot.revision()
            && cached.format == format
        {
            return cached.index.clone();
        }
        let index = Arc::new(HeadingIndex::parse(format, snapshot));
        *self.heading_cache.borrow_mut() = Some(CachedHeadingIndex {
            document_id: snapshot.document_id(),
            revision: snapshot.revision(),
            format,
            index: index.clone(),
        });
        index
    }
}

pub(super) fn is_json(path: &Path) -> bool {
    crate::syntax_highlighting::language_for_path(path) == Some("json")
}

fn is_block_boundary_candidate(path: &Path, snapshot: &DocumentSnapshot, line: u64) -> bool {
    let Some(format) = DocumentFormat::detect(path) else {
        return false;
    };
    let Ok(range) = snapshot.line_content_range(LineIndex(line)) else {
        return false;
    };
    let text = snapshot.copy_range(range);
    let trimmed = text.trim_start();
    match format {
        DocumentFormat::Org => trimmed
            .get(.."#+begin_".len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("#+begin_")),
        DocumentFormat::Markdown => crate::document::markdown::fence_open(&text).is_some(),
    }
}

fn markup_block_regions(path: &Path, snapshot: &DocumentSnapshot) -> Vec<BlockRegion> {
    match DocumentFormat::detect(path) {
        Some(DocumentFormat::Org) => org_block_regions(snapshot),
        Some(DocumentFormat::Markdown) => markdown_fenced_block_regions(snapshot),
        None => Vec::new(),
    }
}

fn org_block_regions(snapshot: &DocumentSnapshot) -> Vec<BlockRegion> {
    crate::org_syntax::parse(snapshot)
        .nodes()
        .iter()
        .filter(|node| is_foldable_org_block(&node.kind))
        .filter_map(|node| block_region(snapshot, node.source))
        .collect()
}

fn is_foldable_org_block(kind: &crate::org_syntax::BlockKind) -> bool {
    use crate::org_syntax::BlockKind;
    matches!(
        kind,
        BlockKind::SourceBlock { .. }
            | BlockKind::ExampleBlock
            | BlockKind::QuoteBlock
            | BlockKind::VerseBlock
            | BlockKind::CenterBlock
            | BlockKind::CommentBlock
            | BlockKind::ExportBlock { .. }
            | BlockKind::SpecialBlock { .. }
    )
}

fn markdown_fenced_block_regions(snapshot: &DocumentSnapshot) -> Vec<BlockRegion> {
    let mut open: Option<(char, usize, crate::document::ByteRange, u64)> = None;
    let mut regions = Vec::new();
    for (line_number, line) in (0..).zip(snapshot.text_lines(0..snapshot.len_lines())) {
        let logical = line.text.trim_end_matches(['\r', '\n']);
        if let Some((marker, count, source, start_line)) = open {
            if crate::document::markdown::fence_close(logical, marker, count) {
                regions.push(BlockRegion {
                    source,
                    start_line,
                    end_line: line_number + 1,
                });
                open = None;
            }
        } else if let Some((marker, count, _)) = crate::document::markdown::fence_open(logical) {
            let source = snapshot
                .line_content_range(LineIndex(line_number))
                .unwrap_or(line.range);
            open = Some((marker, count, source, line_number));
        }
    }
    if let Some((_, _, source, start_line)) = open {
        regions.push(BlockRegion {
            source,
            start_line,
            end_line: snapshot.len_lines(),
        });
    }
    regions
}

fn block_region(
    snapshot: &DocumentSnapshot,
    source: crate::document::ByteRange,
) -> Option<BlockRegion> {
    let start_line = snapshot.line_of_byte(source.start);
    let last_byte = source.end.0.saturating_sub(1).max(source.start.0);
    let end_line = snapshot
        .line_of_byte(ByteOffset(last_byte))
        .saturating_add(1);
    let source = snapshot.line_content_range(LineIndex(start_line)).ok()?;
    Some(BlockRegion {
        source,
        start_line,
        end_line,
    })
}

fn outline_headings(headings: &[crate::document::DocumentHeading]) -> Vec<OutlineHeading<usize>> {
    headings
        .iter()
        .map(|heading| OutlineHeading {
            position: heading.line as usize,
            id: heading.line as usize,
            level: heading.level,
        })
        .collect()
}

fn heading_subtree_end(
    line_count: u64,
    headings: &[crate::document::DocumentHeading],
    index: usize,
) -> u64 {
    let heading = headings[index];
    headings[index + 1..]
        .iter()
        .find(|candidate| candidate.level <= heading.level)
        .map_or(line_count, |candidate| candidate.line)
}

fn direct_child_indices(
    headings: &[crate::document::DocumentHeading],
    index: usize,
    subtree_end: u64,
) -> Vec<usize> {
    let parent = headings[index];
    let mut stack = vec![parent.level];
    let mut children = Vec::new();
    for (heading_index, heading) in headings
        .iter()
        .enumerate()
        .skip(index + 1)
        .take_while(|(_, heading)| heading.line < subtree_end)
    {
        while stack.last().is_some_and(|level| *level >= heading.level) {
            stack.pop();
        }
        if stack.len() == 1 {
            children.push(heading_index);
        }
        stack.push(heading.level);
    }
    children
}

fn complement(line_count: u64, visible: &[usize]) -> Vec<std::ops::Range<u64>> {
    let mut hidden = Vec::new();
    let mut cursor = 0;
    for line in visible.iter().map(|line| *line as u64) {
        if cursor < line {
            hidden.push(cursor..line);
        }
        cursor = line.saturating_add(1);
    }
    if cursor < line_count {
        hidden.push(cursor..line_count);
    }
    hidden
}

fn semantic_line_count(snapshot: &DocumentSnapshot) -> u64 {
    let lines = snapshot.len_lines();
    if lines == 0 {
        return 0;
    }
    if snapshot
        .line_content_range(LineIndex(lines - 1))
        .is_ok_and(|range| range.is_empty())
    {
        lines - 1
    } else {
        lines
    }
}

pub(super) fn subtract_ranges(
    minuend: &[std::ops::Range<u64>],
    subtrahend: &[std::ops::Range<u64>],
) -> Vec<std::ops::Range<u64>> {
    let mut output = Vec::new();
    for range in minuend {
        let mut cursor = range.start;
        let first = subtrahend.partition_point(|excluded| excluded.end <= cursor);
        for excluded in subtrahend[first..]
            .iter()
            .take_while(|r| r.start < range.end)
        {
            if cursor < excluded.start {
                output.push(cursor..excluded.start.min(range.end));
            }
            cursor = cursor.max(excluded.end);
            if cursor >= range.end {
                break;
            }
        }
        if cursor < range.end {
            output.push(cursor..range.end);
        }
    }
    output
}

fn merge(ranges: Vec<std::ops::Range<u64>>) -> Vec<std::ops::Range<u64>> {
    let mut merged: Vec<std::ops::Range<u64>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_reveal_preserves_nested_sibling_folds() {
        let snapshot = crate::document::DocumentSnapshot::from_utf8(
            b"* Root\n** Left\nneedle\n** Right\nsibling\n".to_vec(),
        )
        .unwrap();
        let path = std::path::Path::new("search.org");
        let mut folds = super::EditorFoldState::default();
        folds.toggle_heading(path, &snapshot, 3);
        folds.toggle_heading(path, &snapshot, 0);
        let original = folds.projection(path, &snapshot);
        let revealed = folds.projection_revealing(path, &snapshot, Some(2..3));
        assert!(!revealed.is_hidden(2));
        assert!(revealed.is_hidden(4));
        assert_eq!(original.marker_lines, HashSet::from([0]));
        assert_eq!(revealed.marker_lines, HashSet::from([3]));
        assert_eq!(folds.projection(path, &snapshot), original);
    }
    use super::*;
    use crate::document::{ByteRange, DocumentBuffer, EditTransaction, TextEdit};

    fn org() -> &'static Path {
        Path::new("test.org")
    }

    fn markdown() -> &'static Path {
        Path::new("test.md")
    }

    #[test]
    fn local_and_global_visibility_hide_only_expected_source_lines() {
        let snapshot = DocumentSnapshot::from_utf8(
            b"intro\n* One\nbody\n** Child\nchild body\n* Two\ntail\n".to_vec(),
        )
        .unwrap();
        let mut folds = EditorFoldState::default();
        folds.toggle_heading(org(), &snapshot, 1);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![2..5]);
        folds.toggle_heading(org(), &snapshot, 1);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![4..5]);
        folds.toggle_heading(org(), &snapshot, 1);
        assert!(folds.hidden_ranges(org(), &snapshot).is_empty());
        folds.toggle_heading(org(), &snapshot, 1);
        assert!(folds.cycle_global(org(), &snapshot));
        assert_eq!(folds.global, GlobalVisibility::Overview);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 2..5, 6..8]
        );
        // After global collapse, Tab opens only the current (second) heading.
        assert!(folds.toggle_heading(org(), &snapshot, 5));
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 2..5, 7..8]
        );
        assert!(folds.projection(org(), &snapshot).marker_lines.contains(&1));
        assert!(!folds.projection(org(), &snapshot).marker_lines.contains(&5));
        folds.toggle_heading(org(), &snapshot, 5);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 2..5, 6..8]
        );
        folds.toggle_heading(org(), &snapshot, 1);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 4..5, 6..8]
        );
        folds.toggle_heading(org(), &snapshot, 3);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![0..1, 6..8]);
        folds.toggle_heading(org(), &snapshot, 3);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 4..5, 6..8]
        );
        folds.toggle_heading(org(), &snapshot, 1);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![0..1, 6..8]);
        // The child's old local fold must not override the parent's later expansion.
        folds.toggle_heading(org(), &snapshot, 3);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 4..5, 6..8]
        );
        assert!(folds.cycle_global(org(), &snapshot));
        assert_eq!(folds.global, GlobalVisibility::Contents);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 2..3, 4..5, 6..8]
        );
        folds.toggle_heading(org(), &snapshot, 3);
        assert_eq!(
            folds.hidden_ranges(org(), &snapshot),
            vec![0..1, 2..3, 6..8]
        );
        // Clicking a gutter fold marker must also leave the other heading alone.
        folds.expand_at(org(), &snapshot, 1);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![0..1, 6..8]);
        assert!(folds.cycle_global(org(), &snapshot));
        assert!(folds.hidden_ranges(org(), &snapshot).is_empty());
    }

    #[test]
    fn embedded_json_cache_survives_later_edits_and_expires_with_the_fence() {
        let source = b"```json\n[\n  {}, {}\n]\n```\nNotes";
        let path = Path::new("collections.md");
        let mut buffer = DocumentBuffer::from_utf8(source.to_vec()).unwrap();
        let mut folds = EditorFoldState::default();
        let syntax = crate::editor::syntax::EditorSyntaxService::default();
        folds.prepare_json_lines(path, &buffer.snapshot(), &[1], &syntax);
        let original = folds.json_summary(1).unwrap();
        for (line, replacement, keep) in [(5, "More notes", true), (4, "", false)] {
            let snapshot = buffer.snapshot();
            let range = snapshot.line_content_range(LineIndex(line)).unwrap();
            let delta = buffer
                .commit(EditTransaction::new(
                    snapshot.revision(),
                    vec![TextEdit::new(range, replacement)],
                ))
                .unwrap();
            folds.apply_delta(&delta, &buffer.snapshot());
            assert_eq!(
                folds
                    .json_summary(1)
                    .is_some_and(|s| Arc::ptr_eq(&s, &original)),
                keep
            );
        }
    }

    #[test]
    fn local_fold_follows_its_heading_across_edits_above_it() {
        let source = b"intro\n* One\nbody\n** Child\nchild body\n* Two\ntail\n".to_vec();
        let mut buffer = DocumentBuffer::from_utf8(source).unwrap();
        let snapshot = buffer.snapshot();
        let mut folds = EditorFoldState::default();
        folds.toggle_heading(org(), &snapshot, 1);

        let delta = buffer
            .commit(EditTransaction::new(
                snapshot.revision(),
                vec![TextEdit::new(ByteRange::new(0, 0), "new\n")],
            ))
            .unwrap();
        folds.apply_delta(&delta, &buffer.snapshot());

        assert_eq!(folds.hidden_ranges(org(), &buffer.snapshot()), vec![3..6]);
    }

    #[test]
    fn leaf_heading_cycles_directly_between_folded_and_expanded() {
        let snapshot = DocumentSnapshot::from_utf8(b"* One\nbody\n* Two\n".to_vec()).unwrap();
        let mut folds = EditorFoldState::default();

        folds.toggle_heading(org(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![1..2]);
        folds.toggle_heading(org(), &snapshot, 0);
        assert!(folds.hidden_ranges(org(), &snapshot).is_empty());
        folds.toggle_heading(org(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![1..2]);
    }

    #[test]
    fn headings_inside_example_blocks_do_not_truncate_parent_folds() {
        let snapshot = DocumentSnapshot::from_utf8(
            b"* Parent\n#+begin_example\n* literal heading\n#+end_example\n* Next\n".to_vec(),
        )
        .unwrap();
        let mut folds = EditorFoldState::default();

        folds.toggle_heading(org(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![1..4]);
    }

    #[test]
    fn markdown_headings_fold_with_the_same_local_cycle() {
        let snapshot =
            DocumentSnapshot::from_utf8(b"# Parent\nbody\n## Child\nchild body\n# Next\n".to_vec())
                .unwrap();
        let mut folds = EditorFoldState::default();

        folds.toggle_heading(markdown(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(markdown(), &snapshot), vec![1..4]);
        folds.toggle_heading(markdown(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(markdown(), &snapshot), vec![3..4]);
        folds.toggle_heading(markdown(), &snapshot, 0);
        assert!(folds.hidden_ranges(markdown(), &snapshot).is_empty());
        folds.cycle_global(markdown(), &snapshot);
        folds.toggle_heading(markdown(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(markdown(), &snapshot), vec![3..4, 5..6]);
    }

    #[test]
    fn markdown_headings_inside_fences_do_not_end_a_fold() {
        let snapshot = DocumentSnapshot::from_utf8(
            b"# Parent\n```md\n# literal heading\n```\n# Next\n".to_vec(),
        )
        .unwrap();
        let mut folds = EditorFoldState::default();

        folds.toggle_heading(markdown(), &snapshot, 0);
        assert_eq!(folds.hidden_ranges(markdown(), &snapshot), vec![1..4]);
    }

    #[test]
    fn org_begin_end_blocks_toggle_from_the_opening_boundary() {
        let snapshot = DocumentSnapshot::from_utf8(
            b"before\n#+begin_src rust\nfn main() {\n    println!(\"hi\");\n}\n#+end_src\nafter\n"
                .to_vec(),
        )
        .unwrap();
        let mut folds = EditorFoldState::default();

        assert!(folds.toggle_block(org(), &snapshot, 1));
        assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![2..6]);
        assert_eq!(
            folds.projection(org(), &snapshot).marker_lines,
            HashSet::from([1])
        );
        assert!(!folds.toggle_block(org(), &snapshot, 2));
        assert!(folds.toggle_block(org(), &snapshot, 1));
        assert!(folds.hidden_ranges(org(), &snapshot).is_empty());
    }

    #[test]
    fn org_quote_and_other_named_blocks_use_the_same_fold_projection() {
        for name in [
            "quote", "example", "verse", "center", "comment", "export", "details",
        ] {
            let source = format!("before\n#+begin_{name}\nbody\n#+end_{name}\nafter\n");
            let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
            let mut folds = EditorFoldState::default();

            assert!(folds.toggle_block(org(), &snapshot, 1), "{name}");
            assert_eq!(folds.hidden_ranges(org(), &snapshot), vec![2..4], "{name}");
            assert_eq!(
                folds.projection(org(), &snapshot).marker_lines,
                HashSet::from([1]),
                "{name}"
            );
        }
    }

    #[test]
    fn markdown_fenced_code_blocks_fold_and_unclosed_fences_reach_eof() {
        let closed =
            DocumentSnapshot::from_utf8(b"before\n```rust\nfn main() {}\n```\nafter\n".to_vec())
                .unwrap();
        let mut folds = EditorFoldState::default();
        assert!(folds.toggle_block(markdown(), &closed, 1));
        assert_eq!(folds.hidden_ranges(markdown(), &closed), vec![2..4]);

        let unclosed =
            DocumentSnapshot::from_utf8(b"```python\nprint('hi')\nmore\n".to_vec()).unwrap();
        let mut folds = EditorFoldState::default();
        assert!(folds.toggle_block(markdown(), &unclosed, 0));
        assert_eq!(folds.hidden_ranges(markdown(), &unclosed), vec![1..4]);
    }

    #[test]
    fn structural_block_fold_follows_edits_above_it() {
        let mut buffer = DocumentBuffer::from_utf8(
            b"before\n#+begin_src rust\nfn main() {}\n#+end_src\n".to_vec(),
        )
        .unwrap();
        let snapshot = buffer.snapshot();
        let mut folds = EditorFoldState::default();
        assert!(folds.toggle_block(org(), &snapshot, 1));

        let delta = buffer
            .commit(EditTransaction::new(
                snapshot.revision(),
                vec![TextEdit::new(ByteRange::new(0, 0), "new\n")],
            ))
            .unwrap();
        folds.apply_delta(&delta, &buffer.snapshot());

        assert_eq!(folds.hidden_ranges(org(), &buffer.snapshot()), vec![3..5]);
    }

    #[test]
    fn range_subtraction_preserves_only_uncovered_segments() {
        assert_eq!(
            subtract_ranges(&[2..12, 20..25], &[0..4, 7..9, 10..22]),
            vec![4..7, 9..10, 22..25]
        );
    }

    #[test]
    fn global_cycle_is_a_no_op_when_the_document_has_no_headings() {
        let snapshot = DocumentSnapshot::from_utf8(b"plain\ncontent\n".to_vec()).unwrap();
        let mut folds = EditorFoldState::default();

        assert!(!folds.cycle_global(org(), &snapshot));
        assert_eq!(folds.global, GlobalVisibility::All);
        assert_eq!(
            folds.projection(org(), &snapshot),
            EditorFoldProjection::default()
        );
    }

    #[test]
    fn source_file_does_not_treat_org_like_text_as_headings() {
        let snapshot = DocumentSnapshot::from_utf8(b"* pointer\nbody\n".to_vec()).unwrap();
        let path = std::path::Path::new("main.rs");
        let mut folds = EditorFoldState::default();
        assert!(folds.heading_index(path, &snapshot).is_empty());
        assert!(!folds.cycle_global(path, &snapshot));
        assert_eq!(
            folds.projection(path, &snapshot),
            EditorFoldProjection::default()
        );
    }

    #[test]
    fn markers_follow_shared_preview_semantics_in_children_and_contents_states() {
        let snapshot = DocumentSnapshot::from_utf8(
            b"* Parent\nbody\n** Child\nchild body\n*** Grand\ndeep\n* Next\n".to_vec(),
        )
        .unwrap();
        let mut folds = EditorFoldState::default();

        folds.toggle_heading(org(), &snapshot, 0);
        assert_eq!(
            folds.projection(org(), &snapshot).marker_lines,
            HashSet::from([0])
        );
        folds.toggle_heading(org(), &snapshot, 0);
        assert_eq!(
            folds.projection(org(), &snapshot).marker_lines,
            HashSet::from([2])
        );

        assert!(folds.cycle_global(org(), &snapshot));
        assert_eq!(folds.global, GlobalVisibility::Overview);
        assert!(folds.cycle_global(org(), &snapshot));
        assert_eq!(folds.global, GlobalVisibility::Contents);
        assert_eq!(
            folds.projection(org(), &snapshot).marker_lines,
            HashSet::from([4])
        );
    }
}
