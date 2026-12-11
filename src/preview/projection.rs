use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use crate::{
    document::{ByteRange, EditLog, Revision, RevisionDelta, RevisionRange, TextSnapshot},
    org_syntax::{BlockArena, BlockId, BlockKind},
};

use super::{
    DocumentFormat, PreviewRow,
    diagram::DiagramProjection,
    markdown::{MarkdownBlock, MarkdownKind},
    org_line::{CheckboxState, parse_list_item},
    style::RowStyleKind,
    table::TableRowProjection,
};

const ROW_CHUNK_CAPACITY: usize = 128;
fn visual_row_id(row: &PreviewRow, revision: Revision) -> VisualRowId {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    revision.hash(&mut hasher);
    row.block_id.hash(&mut hasher);
    row.content.range.start.0.hash(&mut hasher);
    row.content.range.end.0.hash(&mut hasher);
    VisualRowId(hasher.finish())
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct VisualRowId(pub(crate) u64);

#[derive(Clone, Debug)]
pub(crate) enum VisualRowKind {
    Text,
    Heading(u8),
    List(ReadingListMarker),
    Caption,
    Quote,
    Code(ReadingCodeRow),
    Blank,
    Table(TableRowProjection),
    Image { dimensions: Option<(u32, u32)> },
    Diagram(DiagramProjection),
    Plot(super::plot::PlotProjection),
    Rule,
    Hidden,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadingCodeRow {
    Start,
    Body,
    End,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReadingListMarker {
    pub(crate) marker: Arc<str>,
    pub(crate) checkbox: Option<CheckboxState>,
    pub(crate) indent: u16,
    /// Hash of the rendered term/body, deliberately excluding checkbox state.
    /// Checkbox state changes paint the marker but do not change row geometry.
    pub(crate) text_signature: u64,
}

impl ReadingListMarker {
    pub(crate) fn selection_prefix(&self) -> Option<String> {
        self.checkbox.is_none().then(|| {
            let label = if self.marker.ends_with('.') || self.marker.ends_with(')') {
                self.marker.as_ref()
            } else {
                "•"
            };
            format!("{label} ")
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ReadingProjectionResources<'a> {
    pub(crate) tables: &'a HashMap<BlockId, TableRowProjection>,
    pub(crate) images: &'a HashMap<BlockId, (u32, u32)>,
    pub(crate) diagrams: &'a HashMap<BlockId, DiagramProjection>,
}

#[derive(Clone, Debug)]
pub(crate) struct VisualRow {
    pub(crate) id: VisualRowId,
    pub(crate) source: RevisionRange,
    pub(crate) block_id: BlockId,
    pub(crate) semantic_revision: u64,
    pub(crate) kind: VisualRowKind,
    pub(crate) code_block: Option<Arc<ReadingCodeBlock>>,
    pub(crate) style_kind: RowStyleKind,
    // Semantic coordinates from when this row and its source block were built.
    render: PreviewRow,
}

#[derive(Debug)]
pub(crate) struct ReadingCodeBlock {
    pub(crate) owner: BlockId,
    body: ByteRange,
    columns: std::sync::OnceLock<usize>,
    brackets: std::sync::OnceLock<Vec<(ByteRange, usize)>>,
    pub(crate) language: Option<Arc<str>>,
    pub(crate) highlights: crate::syntax_highlighting::CodeBlockHighlights,
}

impl VisualRow {
    pub(crate) fn is_prose(&self) -> bool {
        matches!(
            self.kind,
            VisualRowKind::Text
                | VisualRowKind::Quote
                | VisualRowKind::List(_)
                | VisualRowKind::Blank
        )
    }
    pub(crate) fn code_width_columns(
        &self,
        text: &dyn crate::document::TextSnapshot,
        start: crate::document::ByteOffset,
    ) -> Option<usize> {
        let block = self.code_block.as_ref()?;
        let body = self.code_body_at(start)?;
        Some(*block.columns.get_or_init(|| {
            text.copy_range(body)
                .lines()
                .map(|line| {
                    line.split('\t').enumerate().fold(0, |column, (i, part)| {
                        (if i == 0 { column } else { (column / 4 + 1) * 4 })
                            + unicode_width::UnicodeWidthStr::width(part)
                    })
                })
                .max()
                .unwrap_or_default()
        }))
    }
    pub(super) fn bracket_colors(
        &self,
        text: &dyn TextSnapshot,
        source: ByteRange,
    ) -> impl Iterator<Item = (Range<usize>, usize)> + '_ {
        let body = self.code_body_at(source.start).unwrap_or_default();
        let start = source.start.0.saturating_sub(body.start.0);
        let end = start + source.len();
        let tokens = self
            .code_block
            .as_ref()
            .filter(|block| {
                block
                    .language
                    .as_deref()
                    .is_some_and(|l| l.trim().eq_ignore_ascii_case("json"))
            })
            .map(|block| {
                block
                    .brackets
                    .get_or_init(|| {
                        let mut parser = tree_sitter::Parser::new();
                        parser
                            .set_language(&tree_sitter_json::LANGUAGE.into())
                            .expect("compatible JSON grammar");
                        if body.len() > u32::MAX as u64 {
                            return Vec::new();
                        }
                        parser
                            .parse(text.copy_range(body), None)
                            .map_or_else(Vec::new, |tree| {
                                crate::syntax_highlighting::brackets::BracketSyntax::json(&tree)
                                    .in_range(ByteRange::new(0, body.len()))
                            })
                    })
                    .as_slice()
            })
            .unwrap_or_default();
        let lo = tokens.partition_point(|(r, _)| r.end.0 <= start);
        tokens[lo..]
            .iter()
            .take_while(move |(r, _)| r.end.0 <= end)
            .map(move |(r, d)| ((r.start.0 - start) as usize..(r.end.0 - start) as usize, *d))
    }

    pub(crate) fn code_language(&self) -> Option<&str> {
        self.code_block.as_ref()?.language.as_deref()
    }

    pub(crate) fn code_body_at(&self, row_start: crate::document::ByteOffset) -> Option<ByteRange> {
        let body = self.code_block.as_ref()?.body;
        let shift = i128::from(row_start.0) - i128::from(self.render.content.range.start.0);
        let start = u64::try_from(i128::from(body.start.0) + shift).ok()?;
        Some(ByteRange::new(start, start + body.len()))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct VisualRowSummary {
    pub(crate) rows: usize,
    pub(crate) source_bytes: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct VisualRowChunk {
    rows: Arc<[VisualRow]>,
    summary: VisualRowSummary,
    first_source: Option<RevisionRange>,
    last_source: Option<RevisionRange>,
}

impl VisualRowChunk {
    fn new(rows: impl Into<Arc<[VisualRow]>>) -> Self {
        let rows = rows.into();
        let first_source = rows.first().map(|row| row.source);
        let last_source = rows.last().map(|row| row.source);
        let source_bytes = rows
            .iter()
            .map(|row| {
                row.source
                    .range
                    .end
                    .0
                    .saturating_sub(row.source.range.start.0)
            })
            .sum();
        Self {
            summary: VisualRowSummary {
                rows: rows.len(),
                source_bytes,
            },
            rows,
            first_source,
            last_source,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VisualRowTree {
    chunks: Arc<[Arc<VisualRowChunk>]>,
    row_prefix: Arc<[usize]>,
    summary: VisualRowSummary,
}

#[derive(Clone, Debug)]
pub(crate) struct PresentationTree {
    chunks: Arc<[Arc<[VisualRowId]>]>,
    row_prefix: Arc<[usize]>,
    len: usize,
}

impl PresentationTree {
    fn from_visual_rows(rows: &VisualRowTree) -> Self {
        let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
        Self::from_chunks(
            ids.chunks(ROW_CHUNK_CAPACITY)
                .map(|chunk| Arc::<[VisualRowId]>::from(chunk.to_vec()))
                .collect(),
        )
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    fn replace(&self, range: Range<usize>, replacements: &[VisualRow]) -> Self {
        assert!(range.start <= range.end && range.end <= self.len);
        let (start_chunk, start_local) = self.locate_boundary(range.start);
        let (end_chunk, end_local) = self.locate_boundary(range.end);
        let mut chunks = self.chunks[..start_chunk].to_vec();
        let mut middle = Vec::new();
        if let Some(chunk) = self.chunks.get(start_chunk) {
            middle.extend_from_slice(&chunk[..start_local]);
        }
        middle.extend(replacements.iter().map(|row| row.id));
        let after_start = if let Some(chunk) = self.chunks.get(end_chunk) {
            if end_chunk == start_chunk || end_local > 0 {
                middle.extend_from_slice(&chunk[end_local..]);
                end_chunk + 1
            } else {
                end_chunk
            }
        } else {
            self.chunks.len()
        };
        chunks.extend(
            middle
                .chunks(ROW_CHUNK_CAPACITY)
                .filter(|chunk| !chunk.is_empty())
                .map(|chunk| Arc::<[VisualRowId]>::from(chunk.to_vec())),
        );
        chunks.extend_from_slice(&self.chunks[after_start..]);
        Self::from_chunks(chunks.into())
    }

    fn locate_boundary(&self, position: usize) -> (usize, usize) {
        if position >= self.len {
            return (self.chunks.len(), 0);
        }
        let chunk = self
            .row_prefix
            .partition_point(|&start| start <= position)
            .saturating_sub(1);
        (chunk, position - self.row_prefix[chunk])
    }

    fn from_chunks(chunks: Arc<[Arc<[VisualRowId]>]>) -> Self {
        let mut row_prefix = Vec::with_capacity(chunks.len() + 1);
        row_prefix.push(0usize);
        for chunk in chunks.iter() {
            row_prefix.push(row_prefix.last().copied().unwrap_or(0) + chunk.len());
        }
        let len = row_prefix.last().copied().unwrap_or(0);
        Self {
            chunks,
            row_prefix: row_prefix.into(),
            len,
        }
    }
}

impl VisualRowTree {
    pub(crate) fn from_rows(rows: Vec<VisualRow>) -> Self {
        let chunks = rows
            .chunks(ROW_CHUNK_CAPACITY)
            .map(|rows| Arc::new(VisualRowChunk::new(rows.to_vec())))
            .collect::<Arc<[_]>>();
        Self::from_chunks(chunks)
    }

    fn from_chunks(chunks: Arc<[Arc<VisualRowChunk>]>) -> Self {
        let mut row_prefix = Vec::with_capacity(chunks.len() + 1);
        row_prefix.push(0usize);
        let summary = chunks
            .iter()
            .fold(VisualRowSummary::default(), |mut sum, chunk| {
                sum.rows += chunk.summary.rows;
                sum.source_bytes += chunk.summary.source_bytes;
                row_prefix.push(sum.rows);
                sum
            });
        Self {
            chunks,
            row_prefix: row_prefix.into(),
            summary,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.summary.rows
    }

    pub(crate) fn get(&self, index: usize) -> Option<&VisualRow> {
        if index >= self.summary.rows {
            return None;
        }
        let chunk = self
            .row_prefix
            .partition_point(|&start| start <= index)
            .saturating_sub(1);
        self.chunks[chunk].rows.get(index - self.row_prefix[chunk])
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &VisualRow> {
        self.chunks.iter().flat_map(|chunk| chunk.rows.iter())
    }

    fn replace(&self, range: Range<usize>, replacements: Vec<VisualRow>) -> Self {
        assert!(range.start <= range.end && range.end <= self.len());
        let (start_chunk, start_local) = self.locate_boundary(range.start);
        let (end_chunk, end_local) = self.locate_boundary(range.end);
        let mut chunks = self.chunks[..start_chunk].to_vec();
        let mut middle = Vec::new();
        if let Some(chunk) = self.chunks.get(start_chunk) {
            middle.extend_from_slice(&chunk.rows[..start_local]);
        }
        middle.extend(replacements);
        let after_start = if let Some(chunk) = self.chunks.get(end_chunk) {
            if end_chunk == start_chunk || end_local > 0 {
                middle.extend_from_slice(&chunk.rows[end_local..]);
                end_chunk + 1
            } else {
                end_chunk
            }
        } else {
            self.chunks.len()
        };
        let rebuilt = middle
            .chunks(ROW_CHUNK_CAPACITY)
            .filter(|rows| !rows.is_empty())
            .map(|rows| Arc::new(VisualRowChunk::new(rows.to_vec())));
        chunks.extend(rebuilt);
        chunks.extend_from_slice(&self.chunks[after_start..]);
        Self::from_chunks(chunks.into())
    }

    fn locate_boundary(&self, position: usize) -> (usize, usize) {
        if position >= self.summary.rows {
            return (self.chunks.len(), 0);
        }
        let chunk = self
            .row_prefix
            .partition_point(|&start| start <= position)
            .saturating_sub(1);
        (chunk, position - self.row_prefix[chunk])
    }

    #[cfg(test)]
    fn chunks(&self) -> &[Arc<VisualRowChunk>] {
        &self.chunks
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ReadingProjection {
    pub(crate) revision: Revision,
    pub(crate) revisions: VisualRevisions,
    pub(crate) rows: VisualRowTree,
    pub(crate) presentation: PresentationTree,
    edit_log: Arc<EditLog>,
}

impl ReadingProjection {
    pub(super) fn with_plots(
        &self,
        entries: &[Arc<crate::plot::PlotEntry>],
    ) -> (Self, Vec<(usize, crate::plot::PlotId)>) {
        let mut result = self.clone();
        let mut ordered = entries.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|entry| {
            entry
                .source
                .image_link
                .map(|range| range.start)
                .unwrap_or(entry.source.table.end)
        });
        let mut inserted = Vec::with_capacity(ordered.len());
        for entry in ordered {
            let position = entry
                .source
                .image_link
                .map(|range| range.start)
                .unwrap_or(entry.source.table.end);
            let (mut low, mut high) = (0, result.rows.len());
            while low < high {
                let middle = low + (high - low) / 2;
                if result
                    .source_row(middle)
                    .is_some_and(|row| row.content.range.start < position)
                {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            if entry.source.image_link.is_none()
                && (low == 0
                    || result
                        .rows
                        .get(low - 1)
                        .is_none_or(|row| row.block_id != entry.source.owner))
            {
                continue;
            }
            if let Some(link) = entry.source.image_link {
                let Some(existing) = result.rows.get(low) else {
                    continue;
                };
                if existing.source.range.start != link.start {
                    continue;
                }
                let mut row = existing.clone();
                row.kind = VisualRowKind::Plot(super::plot::PlotProjection::new(entry.clone()));
                row.style_kind = RowStyleKind::Image;
                result.presentation = result
                    .presentation
                    .replace(low..low + 1, std::slice::from_ref(&row));
                result.rows = result.rows.replace(low..low + 1, vec![row]);
                inserted.push((low, entry.id));
                continue;
            }
            let source = RevisionRange::new(
                self.revision,
                crate::document::ByteRange {
                    start: entry.source.table.end,
                    end: entry.source.table.end,
                },
            );
            let render = PreviewRow {
                block_id: entry.source.owner,
                content: source,
                continuation: false,
                blank: false,
            };
            let plot = super::plot::PlotProjection::new(entry.clone());
            let row = VisualRow {
                id: VisualRowId(entry.id.0 ^ 0x706c6f745f726f77),
                source,
                block_id: entry.source.owner,
                semantic_revision: 0,
                kind: VisualRowKind::Plot(plot),
                code_block: None,
                style_kind: RowStyleKind::Image,
                render,
            };
            result.presentation = result
                .presentation
                .replace(low..low, std::slice::from_ref(&row));
            result.rows = result.rows.replace(low..low, vec![row]);
            inserted.push((low, entry.id));
        }
        result.revisions.geometry = result.revisions.geometry.wrapping_add(1);
        result.revisions.paint = result.revisions.paint.wrapping_add(1);
        (result, inserted)
    }
    pub(crate) fn row_count(&self) -> usize {
        self.presentation.len()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct VisualRevisions {
    pub(crate) geometry: u64,
    pub(crate) paint: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InvalidationFlags(u8);

impl InvalidationFlags {
    pub(crate) const CONTENT: Self = Self(1 << 0);
    pub(crate) const GEOMETRY: Self = Self(1 << 1);
    pub(crate) const PAINT: Self = Self(1 << 2);

    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VisualPatch {
    pub(crate) before_revision: Revision,
    pub(crate) after_revision: Revision,
    pub(crate) old_visual: Range<usize>,
    pub(crate) new_visual: Range<usize>,
    pub(crate) invalidation: InvalidationFlags,
}

/// The changed-row envelope bound to the exact revision chain that produced it.
///
/// Keeping this opaque prevents callers from accidentally pairing a range calculated for one
/// delta chain with a different patch operation.
#[derive(Clone, Debug)]
pub(crate) struct VisualPatchPlan {
    before_revision: Revision,
    after_revision: Revision,
    affected: Range<usize>,
}

impl VisualPatchPlan {
    pub(crate) fn affected(&self) -> Range<usize> {
        self.affected.clone()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectionPatchError {
    StaleSnapshot,
    InvalidVisualRange,
    ReplacementRevision,
    UncoveredChangedRow,
}

impl ReadingProjection {
    fn rebased(&self) -> Result<Self, ProjectionPatchError> {
        let rows = self
            .rows
            .iter()
            .map(|row| {
                let source = self
                    .edit_log
                    .map_range(row.source, self.revision)
                    .map_err(|_| ProjectionPatchError::StaleSnapshot)?;
                let mut row = row.clone();
                row.source = source;
                Ok(row)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            revision: self.revision,
            revisions: self.revisions,
            rows: VisualRowTree::from_rows(rows),
            presentation: self.presentation.clone(),
            edit_log: Arc::new(
                EditLog::new(256).expect("projection edit log capacity is non-zero"),
            ),
        })
    }

    pub(crate) fn visual_row_for_source_offset(
        &self,
        offset: crate::document::ByteOffset,
    ) -> Option<usize> {
        if self.rows.len() == 0 {
            return None;
        }
        let (mut low, mut high) = (0usize, self.rows.len());
        while low < high {
            let middle = low + (high - low) / 2;
            let row = self.source_row(middle)?;
            if row.content.range.end <= offset {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        Some(low.min(self.rows.len() - 1))
    }

    pub(crate) fn source_row(&self, index: usize) -> Option<PreviewRow> {
        let visual = self.rows.get(index)?;
        let mut row = visual.render;
        row.content = self.edit_log.map_range(visual.source, self.revision).ok()?;
        Some(row)
    }

    /// Org body rows share their source block ID. In Markdown the opening fence owns the action.
    pub(crate) fn copyable_code_body(&self, row: &VisualRow) -> Option<ByteRange> {
        if row.code_block.as_ref()?.owner != row.block_id {
            return None;
        }
        let source = self.edit_log.map_range(row.source, self.revision).ok()?;
        row.code_body_at(source.range.start)
    }

    fn affected_visual_range_with_log(
        &self,
        delta: &RevisionDelta,
        edit_log: &EditLog,
    ) -> Result<Range<usize>, ProjectionPatchError> {
        if self.revision != delta.before && edit_log.latest_revision() != Some(delta.before) {
            return Err(ProjectionPatchError::StaleSnapshot);
        }
        let mut affected_start = self.rows.len();
        let mut affected_end = 0usize;
        for edit in delta.edits.iter().copied() {
            let mut offset = 0usize;
            let mut edit_found = false;
            for chunk in self.rows.chunks.iter() {
                let chunk_len = chunk.rows.len();
                let envelope =
                    chunk
                        .first_source
                        .zip(chunk.last_source)
                        .and_then(|(first, last)| {
                            let first = edit_log.map_range(first, delta.before).ok()?;
                            let last = edit_log.map_range(last, delta.before).ok()?;
                            Some(first.range.start.0..last.range.end.0)
                        });
                let Some(envelope) = envelope else {
                    affected_start = affected_start.min(offset);
                    affected_end = affected_end.max(offset + chunk_len);
                    edit_found = true;
                    offset += chunk_len;
                    continue;
                };
                if edit.old.end.0 < envelope.start {
                    affected_start = affected_start.min(offset);
                    edit_found = true;
                    break;
                }
                if edit.old.start.0 > envelope.end {
                    offset += chunk_len;
                    continue;
                }
                for (local, row) in chunk.rows.iter().enumerate() {
                    let Ok(mapped) = edit_log.map_range(row.source, delta.before) else {
                        affected_start = affected_start.min(offset + local);
                        affected_end = affected_end.max(offset + local + 1);
                        edit_found = true;
                        continue;
                    };
                    let range = mapped.range;
                    if edit_intersects_range(edit, range) {
                        affected_start = affected_start.min(offset + local);
                        affected_end = affected_end.max(offset + local + 1);
                        edit_found = true;
                    } else if !edit_found && edit.old.start <= range.start {
                        affected_start = affected_start.min(offset + local);
                        edit_found = true;
                        break;
                    }
                }
                offset += chunk_len;
                if edit_found {
                    break;
                }
            }
            if !edit_found {
                affected_start = affected_start.min(self.rows.len());
            }
        }
        if affected_start == self.rows.len() && affected_end == 0 {
            return Ok(self.rows.len()..self.rows.len());
        }
        Ok(affected_start..affected_end.max(affected_start))
    }

    pub(crate) fn patch_plan(
        &self,
        deltas: &[RevisionDelta],
    ) -> Result<VisualPatchPlan, ProjectionPatchError> {
        let Some(first) = deltas.first() else {
            return Err(ProjectionPatchError::StaleSnapshot);
        };
        if self.revision != first.before
            || deltas
                .windows(2)
                .any(|pair| pair[0].after != pair[1].before)
        {
            return Err(ProjectionPatchError::StaleSnapshot);
        }
        let mut edit_log = (*self.edit_log).clone();
        let mut affected_start = self.rows.len();
        let mut affected_end = 0;
        for delta in deltas {
            let next = self.affected_visual_range_with_log(delta, &edit_log)?;
            affected_start = affected_start.min(next.start);
            affected_end = affected_end.max(next.end);
            edit_log
                .push(delta.clone())
                .map_err(|_| ProjectionPatchError::StaleSnapshot)?;
        }
        let affected = if affected_start == self.rows.len() && affected_end == 0 {
            self.rows.len()..self.rows.len()
        } else {
            affected_start..affected_end.max(affected_start)
        };
        Ok(VisualPatchPlan {
            before_revision: first.before,
            after_revision: deltas
                .last()
                .expect("a patch plan has at least one delta")
                .after,
            affected,
        })
    }

    #[cfg(test)]
    pub(crate) fn apply_patch(
        &self,
        delta: &RevisionDelta,
        old_visual: Range<usize>,
        replacements: Vec<VisualRow>,
    ) -> Result<(Self, VisualPatch), ProjectionPatchError> {
        self.apply_patch_chain(std::slice::from_ref(delta), old_visual, replacements)
    }

    #[cfg(test)]
    pub(crate) fn apply_patch_chain(
        &self,
        deltas: &[RevisionDelta],
        old_visual: Range<usize>,
        replacements: Vec<VisualRow>,
    ) -> Result<(Self, VisualPatch), ProjectionPatchError> {
        let plan = self.patch_plan(deltas)?;
        self.apply_patch_chain_with_plan(deltas, old_visual, replacements, plan)
    }

    pub(crate) fn apply_patch_chain_with_plan(
        &self,
        deltas: &[RevisionDelta],
        old_visual: Range<usize>,
        replacements: Vec<VisualRow>,
        plan: VisualPatchPlan,
    ) -> Result<(Self, VisualPatch), ProjectionPatchError> {
        let Some(first) = deltas.first() else {
            return Err(ProjectionPatchError::StaleSnapshot);
        };
        let Some(last) = deltas.last() else {
            return Err(ProjectionPatchError::StaleSnapshot);
        };
        if self.revision != first.before
            || plan.before_revision != first.before
            || plan.after_revision != last.after
            || deltas
                .windows(2)
                .any(|pair| pair[0].after != pair[1].before)
        {
            return Err(ProjectionPatchError::StaleSnapshot);
        }
        if old_visual.start > old_visual.end || old_visual.end > self.rows.len() {
            return Err(ProjectionPatchError::InvalidVisualRange);
        }
        if replacements
            .iter()
            .any(|row| row.source.revision != last.after)
        {
            return Err(ProjectionPatchError::ReplacementRevision);
        }
        if old_visual.start > plan.affected.start || old_visual.end < plan.affected.end {
            return Err(ProjectionPatchError::UncoveredChangedRow);
        }
        let rebased;
        let base = if self.edit_log.can_append_without_expiring(deltas.len()) {
            self
        } else {
            rebased = self.rebased()?;
            &rebased
        };
        let mut edit_log = (*base.edit_log).clone();
        for delta in deltas {
            edit_log
                .push(delta.clone())
                .map_err(|_| ProjectionPatchError::StaleSnapshot)?;
        }
        let old_rows = old_visual
            .clone()
            .filter_map(|index| base.rows.get(index))
            .collect::<Vec<_>>();
        let invalidates_geometry = old_rows.len() != replacements.len()
            || old_rows
                .iter()
                .zip(&replacements)
                .any(|(old, new)| !geometry_compatible(old, new));
        let invalidation = if invalidates_geometry {
            InvalidationFlags::CONTENT.union(InvalidationFlags::GEOMETRY)
        } else {
            InvalidationFlags::CONTENT.union(InvalidationFlags::PAINT)
        };
        let new_start = old_visual.start;
        let new_end = new_start + replacements.len();
        let presentation = base.presentation.replace(old_visual.clone(), &replacements);
        Ok((
            Self {
                revision: last.after,
                revisions: VisualRevisions {
                    geometry: self
                        .revisions
                        .geometry
                        .wrapping_add(u64::from(invalidates_geometry)),
                    paint: self.revisions.paint.wrapping_add(1),
                },
                rows: base.rows.replace(old_visual.clone(), replacements),
                presentation,
                edit_log: Arc::new(edit_log),
            },
            VisualPatch {
                before_revision: first.before,
                after_revision: last.after,
                old_visual,
                new_visual: new_start..new_end,
                invalidation,
            },
        ))
    }

    pub(crate) fn replacement_rows(&self, range: Range<usize>) -> Option<Vec<VisualRow>> {
        (range.start <= range.end && range.end <= self.rows.len()).then(|| {
            range
                .filter_map(|index| self.rows.get(index).cloned())
                .collect()
        })
    }

    pub(crate) fn shared_chunk_count(&self, other: &Self) -> usize {
        let other_chunks = other
            .rows
            .chunks
            .iter()
            .map(Arc::as_ptr)
            .collect::<HashSet<_>>();
        self.rows
            .chunks
            .iter()
            .filter(|chunk| other_chunks.contains(&Arc::as_ptr(chunk)))
            .count()
    }

    pub(crate) fn chunk_count(&self) -> usize {
        self.rows.chunks.len()
    }
}

fn edit_intersects_range(
    edit: crate::document::TextEditSummary,
    range: crate::document::ByteRange,
) -> bool {
    if edit.old.start == edit.old.end {
        edit.old.start > range.start && edit.old.start < range.end
    } else {
        edit.old.start < range.end && edit.old.end > range.start
    }
}

pub(crate) fn build_projection_snapshot(
    text: &dyn TextSnapshot,
    revision: Revision,
    format: DocumentFormat,
    source_rows: Arc<Vec<PreviewRow>>,
    blocks: &BlockArena,
    markdown_blocks: &[MarkdownBlock],
    resources: ReadingProjectionResources<'_>,
) -> Arc<ReadingProjection> {
    let rows = build_visual_rows(
        text,
        revision,
        format,
        &source_rows,
        blocks,
        markdown_blocks,
        resources,
    );
    let rows = VisualRowTree::from_rows(rows);
    Arc::new(ReadingProjection {
        revision,
        revisions: VisualRevisions::default(),
        presentation: PresentationTree::from_visual_rows(&rows),
        edit_log: Arc::new(EditLog::new(256).expect("projection edit log capacity is non-zero")),
        rows,
    })
}

pub(crate) fn build_visual_rows(
    text: &dyn TextSnapshot,
    revision: Revision,
    format: DocumentFormat,
    source_rows: &[PreviewRow],
    blocks: &BlockArena,
    markdown_blocks: &[MarkdownBlock],
    resources: ReadingProjectionResources<'_>,
) -> Vec<VisualRow> {
    let mut code_block: Option<Arc<ReadingCodeBlock>> = None;
    source_rows
        .iter()
        .map(|row| {
            let kind = visual_kind(text, format, row, blocks, markdown_blocks, resources);
            let style_kind =
                visual_row_style_kind(format, &kind, row.block_id, blocks, markdown_blocks);
            let range = row.content.range;
            if !code_block.as_ref().is_some_and(|block| {
                (block.body.start <= range.start
                    && range.start < block.body.end
                    && range.end <= block.body.end)
                    || (range.start == block.body.end
                        && matches!(kind, VisualRowKind::Code(ReadingCodeRow::End)))
            }) {
                code_block =
                    reading_code_block(format, row.block_id, blocks, markdown_blocks).map(Arc::new);
            }
            VisualRow {
                id: visual_row_id(row, revision),
                source: row.content,
                block_id: row.block_id,
                semantic_revision: revision.0,
                kind,
                code_block: code_block.clone(),
                style_kind,
                render: *row,
            }
        })
        .collect()
}

fn visual_row_style_kind(
    format: DocumentFormat,
    visual: &VisualRowKind,
    block_id: BlockId,
    blocks: &BlockArena,
    markdown_blocks: &[MarkdownBlock],
) -> RowStyleKind {
    match visual {
        VisualRowKind::Caption => return RowStyleKind::Caption,
        VisualRowKind::Diagram(_) | VisualRowKind::Plot(_) => return RowStyleKind::Image,
        VisualRowKind::Code(ReadingCodeRow::End) | VisualRowKind::Hidden => {
            return RowStyleKind::Hidden;
        }
        _ => {}
    }
    match format {
        DocumentFormat::Org => match &blocks.nodes()[block_id as usize].kind {
            BlockKind::Heading { level } => {
                RowStyleKind::Heading((*level).min(u8::MAX as u16) as u8)
            }
            BlockKind::BlankLine => RowStyleKind::Blank,
            BlockKind::Paragraph | BlockKind::LatexFragment => RowStyleKind::Paragraph,
            BlockKind::ListItem => RowStyleKind::List,
            BlockKind::Keyword => RowStyleKind::Keyword,
            BlockKind::Image { .. } => RowStyleKind::Image,
            BlockKind::Planning | BlockKind::FixedWidth | BlockKind::FootnoteDefinition => {
                RowStyleKind::Metadata
            }
            BlockKind::SourceBlock { .. } => RowStyleKind::Code,
            BlockKind::ExampleBlock | BlockKind::Raw | BlockKind::ExportBlock { .. } => {
                RowStyleKind::RawCode
            }
            BlockKind::QuoteBlock => RowStyleKind::Quote,
            BlockKind::VerseBlock => RowStyleKind::Verse,
            BlockKind::CenterBlock => RowStyleKind::Center,
            BlockKind::SpecialBlock { .. } => RowStyleKind::Special,
            BlockKind::Drawer { .. } => RowStyleKind::Drawer,
            BlockKind::HorizontalRule => RowStyleKind::Rule,
            BlockKind::Comment | BlockKind::CommentBlock => RowStyleKind::Hidden,
            BlockKind::TableRow => RowStyleKind::Table,
        },
        DocumentFormat::Markdown => match &markdown_blocks[block_id as usize].kind {
            MarkdownKind::Heading { level } => {
                RowStyleKind::Heading((*level).min(u8::MAX as u16) as u8)
            }
            MarkdownKind::Blank => RowStyleKind::Blank,
            MarkdownKind::Paragraph | MarkdownKind::Math => RowStyleKind::Paragraph,
            MarkdownKind::ListItem => RowStyleKind::List,
            MarkdownKind::Quote => RowStyleKind::CompactQuote,
            MarkdownKind::Code { role, .. } => match role {
                crate::preview::CodeRowRole::Close => RowStyleKind::Hidden,
                _ => RowStyleKind::Code,
            },
            MarkdownKind::TableRow => RowStyleKind::Table,
            MarkdownKind::HorizontalRule => RowStyleKind::Rule,
            MarkdownKind::Image { .. } => RowStyleKind::Image,
        },
    }
}

fn reading_code_block(
    format: DocumentFormat,
    block_id: BlockId,
    blocks: &BlockArena,
    markdown_blocks: &[MarkdownBlock],
) -> Option<ReadingCodeBlock> {
    use crate::preview::CodeRowRole;
    let index = block_id as usize;
    let (owner, body, language) = match format {
        DocumentFormat::Org => {
            let node = blocks.nodes().get(index)?;
            let language = match &node.kind {
                BlockKind::SourceBlock { language } => language.as_deref(),
                BlockKind::ExampleBlock => None,
                _ => return None,
            };
            (block_id, node.content, language)
        }
        DocumentFormat::Markdown => {
            let MarkdownKind::Code { role, language } = &markdown_blocks.get(index)?.kind else {
                return None;
            };
            // A partial projection can start inside a fenced block.
            let open = if *role == CodeRowRole::Open {
                index
            } else {
                markdown_blocks[..index].iter().rposition(|block| {
                    matches!(
                        block.kind,
                        MarkdownKind::Code {
                            role: CodeRowRole::Open,
                            ..
                        }
                    )
                })?
            };
            let start = markdown_blocks[open].source.end;
            let end = markdown_blocks[open + 1..]
                .iter()
                .take_while(|block| {
                    matches!(
                        block.kind,
                        MarkdownKind::Code {
                            role: CodeRowRole::Body,
                            ..
                        }
                    )
                })
                .last()
                .map_or(start, |block| block.source.end);
            (
                open as BlockId,
                ByteRange { start, end },
                language.as_deref(),
            )
        }
    };
    Some(ReadingCodeBlock {
        columns: Default::default(),
        brackets: Default::default(),
        owner,
        body,
        language: language.map(Arc::from),
        highlights: Default::default(),
    })
}

fn geometry_compatible(old: &VisualRow, new: &VisualRow) -> bool {
    if old.style_kind != new.style_kind {
        return false;
    }
    match (&old.kind, &new.kind) {
        (VisualRowKind::List(old), VisualRowKind::List(new)) => {
            old.marker == new.marker
                && old.indent == new.indent
                && old.checkbox.is_some() == new.checkbox.is_some()
                && old.text_signature == new.text_signature
        }
        (VisualRowKind::Table(old), VisualRowKind::Table(new)) => old.same_geometry(new),
        (
            VisualRowKind::Image {
                dimensions: old_dimensions,
            },
            VisualRowKind::Image {
                dimensions: new_dimensions,
            },
        ) => old_dimensions == new_dimensions,
        (VisualRowKind::Diagram(old), VisualRowKind::Diagram(new)) => {
            old.dimensions() == new.dimensions()
        }
        (VisualRowKind::Plot(_), VisualRowKind::Plot(_)) => true,
        (VisualRowKind::Rule, VisualRowKind::Rule)
        | (VisualRowKind::Blank, VisualRowKind::Blank)
        | (VisualRowKind::Hidden, VisualRowKind::Hidden) => true,
        _ => false,
    }
}

fn visual_kind(
    text: &dyn TextSnapshot,
    format: DocumentFormat,
    row: &PreviewRow,
    blocks: &BlockArena,
    markdown_blocks: &[MarkdownBlock],
    resources: ReadingProjectionResources<'_>,
) -> VisualRowKind {
    let block_id = row.block_id;
    if let Some(table) = resources.tables.get(&block_id) {
        return VisualRowKind::Table(table.clone());
    }
    if let Some(&(width, height)) = resources.images.get(&block_id) {
        return VisualRowKind::Image {
            dimensions: Some((width, height)),
        };
    }
    if let Some(diagram) = resources.diagrams.get(&block_id) {
        return VisualRowKind::Diagram(diagram.clone());
    }
    match format {
        DocumentFormat::Org => match blocks.nodes()[block_id as usize].kind {
            BlockKind::Heading { level } => VisualRowKind::Heading(level.min(4) as u8),
            BlockKind::ListItem => list_visual_kind(&text.copy_range(row.content.range)),
            BlockKind::Keyword
                if text
                    .copy_range(row.content.range)
                    .trim_start()
                    .get(.."#+caption:".len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("#+caption:")) =>
            {
                VisualRowKind::Caption
            }
            BlockKind::QuoteBlock => VisualRowKind::Quote,
            BlockKind::Image { .. } => VisualRowKind::Image { dimensions: None },
            BlockKind::SourceBlock { .. } | BlockKind::ExampleBlock => {
                VisualRowKind::Code(ReadingCodeRow::Body)
            }
            BlockKind::BlankLine => VisualRowKind::Blank,
            BlockKind::HorizontalRule => VisualRowKind::Rule,
            BlockKind::Comment | BlockKind::CommentBlock => VisualRowKind::Hidden,
            _ => VisualRowKind::Text,
        },
        DocumentFormat::Markdown => match markdown_blocks[block_id as usize].kind {
            MarkdownKind::Heading { level } => VisualRowKind::Heading(level.min(4) as u8),
            MarkdownKind::ListItem => list_visual_kind(&text.copy_range(row.content.range)),
            MarkdownKind::Quote => VisualRowKind::Quote,
            MarkdownKind::Image { .. } => VisualRowKind::Image { dimensions: None },
            MarkdownKind::Code { ref language, .. }
                if super::diagram::is_diagram_language(language.as_deref()) =>
            {
                VisualRowKind::Hidden
            }
            MarkdownKind::Code { role, .. } => VisualRowKind::Code(match role {
                crate::preview::CodeRowRole::Open => ReadingCodeRow::Start,
                crate::preview::CodeRowRole::Body => ReadingCodeRow::Body,
                crate::preview::CodeRowRole::Close => ReadingCodeRow::End,
            }),
            MarkdownKind::Blank => VisualRowKind::Blank,
            MarkdownKind::HorizontalRule => VisualRowKind::Rule,
            _ => VisualRowKind::Text,
        },
    }
}

fn list_visual_kind(source: &str) -> VisualRowKind {
    let parts = parse_list_item(source);
    let mut text_hasher = std::collections::hash_map::DefaultHasher::new();
    parts.term.hash(&mut text_hasher);
    parts.body.hash(&mut text_hasher);
    VisualRowKind::List(ReadingListMarker {
        marker: Arc::from(parts.marker),
        checkbox: parts.checkbox,
        indent: reading_indent(&parts.indent),
        text_signature: text_hasher.finish(),
    })
}

fn reading_indent(indent: &str) -> u16 {
    indent
        .bytes()
        .fold(0usize, |column, byte| {
            if byte == b'\t' {
                (column / 4 + 1) * 4
            } else {
                column + 1
            }
        })
        .min(u16::MAX as usize) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{ByteRange, TextEditSummary};
    use crate::preview::table::test_table_projection;

    fn row(index: usize, revision: Revision) -> VisualRow {
        VisualRow {
            id: VisualRowId(index as u64),
            source: RevisionRange::new(
                revision,
                ByteRange::new(index as u64 * 10, index as u64 * 10 + 5),
            ),
            block_id: index as u32,
            semantic_revision: revision.0,
            kind: VisualRowKind::Text,
            code_block: None,
            style_kind: RowStyleKind::Paragraph,
            render: PreviewRow {
                block_id: index as u32,
                content: RevisionRange::new(
                    revision,
                    ByteRange::new(index as u64 * 10, index as u64 * 10 + 5),
                ),
                continuation: false,
                blank: false,
            },
        }
    }

    #[test]
    fn local_replacement_reuses_untouched_chunks_and_row_ids() {
        let tree =
            VisualRowTree::from_rows((0..300).map(|index| row(index, Revision(0))).collect());
        let first_chunk = tree.chunks()[0].clone();
        let last_chunk = tree.chunks()[2].clone();
        let replacement = VisualRow {
            id: VisualRowId(10_000),
            ..row(140, Revision(1))
        };
        let replaced = tree.replace(140..141, vec![replacement]);

        assert!(Arc::ptr_eq(&first_chunk, &replaced.chunks()[0]));
        assert!(Arc::ptr_eq(
            &last_chunk,
            replaced.chunks().last().expect("last chunk")
        ));
        assert_eq!(replaced.get(139).unwrap().id, VisualRowId(139));
        assert_eq!(replaced.get(140).unwrap().id, VisualRowId(10_000));
        assert_eq!(replaced.get(141).unwrap().id, VisualRowId(141));
    }

    #[test]
    fn patch_rejects_stale_and_incompletely_covered_changes() {
        let snapshot = ReadingProjection {
            revision: Revision(0),
            revisions: VisualRevisions::default(),
            rows: VisualRowTree::from_rows((0..3).map(|index| row(index, Revision(0))).collect()),
            presentation: PresentationTree::from_visual_rows(&VisualRowTree::from_rows(
                (0..3).map(|index| row(index, Revision(0))).collect(),
            )),
            edit_log: Arc::new(EditLog::new(256).unwrap()),
        };
        let delta = RevisionDelta::new(
            Revision(0),
            Revision(1),
            vec![TextEditSummary::new(ByteRange::new(11, 12), 1)],
        )
        .unwrap();
        assert!(matches!(
            snapshot.apply_patch(&delta, 0..1, vec![row(0, Revision(1))]),
            Err(ProjectionPatchError::UncoveredChangedRow)
        ));
        let stale = RevisionDelta::new(Revision(1), Revision(2), Vec::new()).unwrap();
        assert!(matches!(
            snapshot.apply_patch(&stale, 0..0, Vec::new()),
            Err(ProjectionPatchError::StaleSnapshot)
        ));
    }

    #[test]
    fn patch_advances_snapshot_and_reports_only_the_replaced_visual_range() {
        let snapshot = ReadingProjection {
            revision: Revision(0),
            revisions: VisualRevisions::default(),
            rows: VisualRowTree::from_rows((0..3).map(|index| row(index, Revision(0))).collect()),
            presentation: PresentationTree::from_visual_rows(&VisualRowTree::from_rows(
                (0..3).map(|index| row(index, Revision(0))).collect(),
            )),
            edit_log: Arc::new(EditLog::new(256).unwrap()),
        };
        let delta = RevisionDelta::new(
            Revision(0),
            Revision(1),
            vec![TextEditSummary::new(ByteRange::new(11, 12), 2)],
        )
        .unwrap();
        let replacement = VisualRow {
            id: VisualRowId(20),
            source: RevisionRange::new(Revision(1), ByteRange::new(10, 16)),
            block_id: 1,
            semantic_revision: 1,
            kind: VisualRowKind::Text,
            code_block: None,
            style_kind: RowStyleKind::Paragraph,
            render: row(1, Revision(1)).render,
        };
        let (next, patch) = snapshot
            .apply_patch(&delta, 1..2, vec![replacement])
            .unwrap();
        assert_eq!(next.revision, Revision(1));
        assert_eq!(next.presentation.len(), 3);
        assert_eq!(patch.old_visual, 1..2);
        assert_eq!(patch.new_visual, 1..2);
        assert_eq!(next.rows.get(0).unwrap().id, VisualRowId(0));
        assert_eq!(next.rows.get(2).unwrap().id, VisualRowId(2));
        assert_eq!(
            next.source_row(2).unwrap().content.range,
            ByteRange::new(21, 26)
        );

        let second_delta = RevisionDelta::new(
            Revision(1),
            Revision(2),
            vec![TextEditSummary::new(ByteRange::new(0, 0), 3)],
        )
        .unwrap();
        let (latest, _) = next.apply_patch(&second_delta, 0..0, Vec::new()).unwrap();
        assert_eq!(
            latest.source_row(2).unwrap().content.range,
            ByteRange::new(24, 29)
        );
    }

    #[test]
    fn table_content_patch_preserves_geometry_when_columns_do_not_change() {
        let mut old = row(0, Revision(0));
        old.kind = VisualRowKind::Table(test_table_projection());
        let rows = VisualRowTree::from_rows(vec![old]);
        let snapshot = ReadingProjection {
            revision: Revision(0),
            revisions: VisualRevisions::default(),
            presentation: PresentationTree::from_visual_rows(&rows),
            edit_log: Arc::new(EditLog::new(256).unwrap()),
            rows,
        };
        let delta = RevisionDelta::new(
            Revision(0),
            Revision(1),
            vec![TextEditSummary::new(ByteRange::new(2, 3), 1)],
        )
        .unwrap();
        let mut replacement = row(0, Revision(1));
        replacement.kind = VisualRowKind::Table(test_table_projection());
        let (next, patch) = snapshot
            .apply_patch(&delta, 0..1, vec![replacement])
            .unwrap();
        assert_eq!(next.revisions.geometry, snapshot.revisions.geometry);
        assert_eq!(patch.invalidation.0 & InvalidationFlags::GEOMETRY.0, 0);
    }

    #[test]
    fn projection_rebases_before_bounded_history_expires() {
        let mut original = (0..3)
            .map(|index| row(index, Revision(0)))
            .collect::<Vec<_>>();
        original[2].code_block = Some(Arc::new(ReadingCodeBlock {
            columns: Default::default(),
            brackets: Default::default(),
            owner: original[2].block_id,
            body: ByteRange::new(20, 25),
            language: Some(Arc::from("json")),
            highlights: Default::default(),
        }));
        let rows = VisualRowTree::from_rows(original);
        let mut snapshot = ReadingProjection {
            revision: Revision(0),
            revisions: VisualRevisions::default(),
            presentation: PresentationTree::from_visual_rows(&rows),
            edit_log: Arc::new(EditLog::new(256).unwrap()),
            rows,
        };
        for revision in 0..300 {
            let delta = RevisionDelta::new(
                Revision(revision),
                Revision(revision + 1),
                vec![TextEditSummary::new(ByteRange::new(1, 1), 1)],
            )
            .unwrap();
            let replacement = VisualRow {
                source: RevisionRange::new(Revision(revision + 1), ByteRange::new(0, 5)),
                semantic_revision: revision + 1,
                ..row(0, Revision(revision + 1))
            };
            snapshot = snapshot
                .apply_patch(&delta, 0..1, vec![replacement])
                .unwrap()
                .0;
        }
        assert_eq!(snapshot.revision, Revision(300));
        let current = snapshot.source_row(2).unwrap().content.range;
        assert_eq!(
            snapshot.copyable_code_body(snapshot.rows.get(2).unwrap()),
            Some(current)
        );
        assert_eq!(
            snapshot.source_row(2).unwrap().content.range,
            ByteRange::new(320, 325)
        );
    }
}
