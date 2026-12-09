use std::{collections::HashMap, ops::Range, sync::Arc};

use crate::document::{ByteOffset, ByteRange, DocumentSnapshot, LineIndex, TextSnapshot};
use unicode_width::UnicodeWidthChar;

use super::folding::{EditorFoldProjection, HeadingEdge};
use super::syntax::BlockMetrics;

const DEFAULT_MAX_SHAPED_LINE_BYTES: usize = 64 * 1024;
const CARET_CONTEXT_BYTES: u64 = 64;
const DEFAULT_TAB_SIZE: usize = 4;
const CHUNK_LINES: u64 = 256;
const PIXEL_SCALE: f32 = 64.0;

pub(crate) use crate::document::TextProjection as DisplayLineText;

fn tab_width(column: usize) -> usize {
    DEFAULT_TAB_SIZE - column % DEFAULT_TAB_SIZE
}

pub(super) fn indentation_columns(bytes: impl Iterator<Item = u8>) -> usize {
    bytes
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .fold(0, |column, b| {
            column + if b == b'\t' { tab_width(column) } else { 1 }
        })
}

pub(super) fn expand_tabs(source: String) -> DisplayLineText {
    if !source.contains('\t') {
        return DisplayLineText::new(source);
    }
    let mut column = 0usize;
    let mut edits = Vec::new();
    for (offset, ch) in source.char_indices() {
        if ch == '\t' {
            let width = tab_width(column);
            edits.push((offset..offset + 1, " ".repeat(width)));
            column += width;
        } else {
            column += ch.width().unwrap_or(0);
        }
    }
    DisplayLineText::new(source).replace(edits)
}

pub(super) struct VisibleSourceLine {
    pub(super) source_range: ByteRange,
    pub(super) visible_range: ByteRange,
    pub(super) display: DisplayLineText,
}

/// Sparse pixel-height index. Every physical line has a baseline height; only measured lines
/// consume memory. Chunk totals use a Fenwick tree, avoiding a per-line allocation.
#[derive(Clone)]
pub(super) struct EditorLayoutMap {
    line_height: f32,
    pub(super) bottom_overlay_clearance: f32,
    fold_viewport_end: f32,
    height_revision: u64,
    max_shaped_line_bytes: usize,
    soft_wrap: bool,
    line_count: u64,
    wrap_width_bits: u32,
    measured_heights: HashMap<u64, Box<[u32; CHUNK_LINES as usize]>>,
    measured_wrap_starts: HashMap<u64, Arc<[u32]>>,
    trailing_heights: std::collections::BTreeMap<u64, f32>,
    height_fenwick: Vec<i64>,
    folds: Arc<EditorFoldProjection>,
    /// For each hidden range: the next visible ordinal and total lines hidden through its end.
    fold_offsets: Arc<[(u64, u64)]>,
}

impl Default for EditorLayoutMap {
    fn default() -> Self {
        Self {
            line_height: super::LINE_HEIGHT,
            bottom_overlay_clearance: 0.0,
            fold_viewport_end: 0.0,
            height_revision: 0,
            max_shaped_line_bytes: DEFAULT_MAX_SHAPED_LINE_BYTES,
            soft_wrap: true,
            line_count: 0,
            wrap_width_bits: 0,
            measured_heights: HashMap::new(),
            measured_wrap_starts: HashMap::new(),
            trailing_heights: Default::default(),
            height_fenwick: vec![0],
            folds: Arc::default(),
            fold_offsets: Arc::default(),
        }
    }
}

impl EditorLayoutMap {
    pub(super) fn set_base_line_height(&mut self, line_height: f32) -> bool {
        let line_height = line_height.max(1.0);
        if (self.line_height - line_height).abs() < f32::EPSILON {
            return false;
        }
        // Wrapped paragraphs keep their previous row counts as estimates until
        // shaping at the new size publishes their actual heights.
        let scale = line_height / self.line_height;
        for heights in self.measured_heights.values_mut() {
            for height in heights.iter_mut().filter(|height| **height != 0) {
                *height = pixels_to_fixed(fixed_to_pixels(*height) * scale);
            }
        }
        self.line_height = line_height;
        self.measured_wrap_starts.clear();
        self.rebuild_fenwick();
        true
    }

    pub(super) fn base_line_height(&self) -> f32 {
        self.line_height
    }

    pub(super) fn soft_wrap(&self) -> bool {
        self.soft_wrap
    }

    pub(super) fn wrap_width(&self) -> f32 {
        f32::from_bits(self.wrap_width_bits).max(1.0)
    }

    pub(super) fn line_count(&self) -> u64 {
        self.line_count
    }

    pub(super) fn visible_line_count(&self) -> u64 {
        self.visible_ordinal_for_line(self.line_count)
    }

    pub(super) fn visible_ordinal_for_line(&self, line: u64) -> u64 {
        let line = line.min(self.line_count);
        line - self.hidden_before(line)
    }

    pub(super) fn visible_lines(&self, lines: Range<u64>) -> impl Iterator<Item = u64> + '_ {
        let ordinals =
            self.visible_ordinal_for_line(lines.start)..self.visible_ordinal_for_line(lines.end);
        ordinals.filter_map(|ordinal| self.source_line_for_visible_ordinal(ordinal))
    }

    pub(super) fn source_line_for_visible_ordinal(&self, ordinal: u64) -> Option<u64> {
        let target = ordinal.min(self.visible_line_count().checked_sub(1)?);
        let count = self
            .fold_offsets
            .partition_point(|&(visible, _)| visible <= target);
        Some(target + self.hidden_total(count))
    }

    pub(super) fn set_soft_wrap(&mut self, soft_wrap: bool) -> bool {
        if self.soft_wrap == soft_wrap {
            return false;
        }
        self.soft_wrap = soft_wrap;
        self.clear_layout();
        true
    }

    pub(super) fn configure(&mut self, line_count: u64, wrap_width: f32) -> bool {
        let wrap_width_bits = wrap_width.max(1.0).to_bits();
        if self.line_count == line_count && self.wrap_width_bits == wrap_width_bits {
            return false;
        }
        let width_changed = self.wrap_width_bits != wrap_width_bits;
        self.line_count = line_count;
        self.wrap_width_bits = wrap_width_bits;
        if width_changed {
            self.clear_layout();
        } else {
            let last_chunk = line_count / CHUNK_LINES;
            let last_local = (line_count % CHUNK_LINES) as usize;
            self.measured_heights
                .retain(|chunk, _| *chunk * CHUNK_LINES < line_count);
            self.measured_wrap_starts
                .retain(|line, _| *line < line_count);
            if last_local > 0
                && let Some(heights) = self.measured_heights.get_mut(&last_chunk)
            {
                heights[last_local..].fill(0);
            }
            self.rebuild_fenwick();
        }
        true
    }

    /// Keep the last measured heights as estimates during a live width change.
    /// The visible rows are measured again in the same frame; retaining their
    /// previous heights prevents the camera from jumping to baseline estimates
    /// between successive resize events.
    pub(super) fn configure_for_resize(&mut self, line_count: u64, wrap_width: f32) -> bool {
        if self.line_count != line_count {
            return self.configure(line_count, wrap_width);
        }
        let wrap_width_bits = wrap_width.max(1.0).to_bits();
        if self.wrap_width_bits == wrap_width_bits {
            return false;
        }
        self.wrap_width_bits = wrap_width_bits;
        self.measured_wrap_starts.clear();
        true
    }

    fn clear_layout(&mut self) {
        self.measured_heights.clear();
        self.measured_wrap_starts.clear();
        self.rebuild_fenwick();
    }

    pub(super) fn set_trailing_heights(
        &mut self,
        heights: std::collections::BTreeMap<u64, f32>,
    ) -> bool {
        if self.trailing_heights == heights {
            return false;
        }
        self.trailing_heights = heights;
        self.rebuild_fenwick();
        true
    }

    pub(super) fn trailing_height(&self, line: u64) -> f32 {
        self.trailing_heights.get(&line).copied().unwrap_or(0.0)
    }

    pub(super) fn invalidate_layout(&mut self) {
        self.clear_layout();
    }

    pub(super) fn row_metrics(
        &self,
        line: u64,
        mut metrics: BlockMetrics,
        scale: f32,
    ) -> BlockMetrics {
        if metrics.before != 0.0
            && self
                .folds
                .compact_edges
                .contains(&HeadingEdge::Before(line))
        {
            metrics.before = 0.0;
        }
        if metrics.after != 0.0 && self.folds.compact_edges.contains(&HeadingEdge::After(line)) {
            metrics.after = 0.0;
        }
        metrics.scaled(scale)
    }

    pub(super) fn folds(&self) -> &Arc<EditorFoldProjection> {
        &self.folds
    }

    pub(super) fn set_fold_layout(&mut self, projection: Arc<EditorFoldProjection>) -> bool {
        if self.folds == projection {
            return false;
        }
        // The wraps are still valid; only heights with a changed margin are stale.
        for edge in self
            .folds
            .compact_edges
            .symmetric_difference(&projection.compact_edges)
        {
            let &(HeadingEdge::Before(line) | HeadingEdge::After(line)) = edge;
            if let Some(heights) = self.measured_heights.get_mut(&(line / CHUNK_LINES)) {
                heights[(line % CHUNK_LINES) as usize] = 0;
            }
        }
        self.fold_offsets = projection
            .hidden_ranges
            .iter()
            .scan(0, |hidden, range| {
                let visible = range.start - *hidden;
                *hidden += range.end - range.start;
                Some((visible, *hidden))
            })
            .collect();
        self.folds = projection;
        self.fold_viewport_end = 0.0;
        self.rebuild_fenwick();
        true
    }

    #[cfg(test)]
    fn set_hidden_ranges(&mut self, hidden_ranges: Vec<Range<u64>>) -> bool {
        self.set_fold_layout(Arc::new(EditorFoldProjection {
            hidden_ranges,
            ..Default::default()
        }))
    }

    pub(super) fn is_hidden(&self, line: u64) -> bool {
        self.folds.is_hidden(line)
    }

    #[cfg(test)]
    pub(super) fn hidden_after(&self, line: u64) -> u64 {
        self.folds
            .hidden_ranges
            .iter()
            .find(|r| r.start == line + 1)
            .map_or(0, |r| r.end - r.start)
    }

    fn hidden_total(&self, range_count: usize) -> u64 {
        range_count
            .checked_sub(1)
            .map_or(0, |i| self.fold_offsets[i].1)
    }

    fn hidden_before(&self, line: u64) -> u64 {
        let ranges = &self.folds.hidden_ranges;
        let count = ranges.partition_point(|r| r.end <= line);
        self.hidden_total(count)
            + ranges
                .get(count)
                .map_or(0, |r| line.saturating_sub(r.start))
    }

    pub(super) fn invalidate_layout_from(&mut self, first_line: u64) {
        let first_chunk = first_line / CHUNK_LINES;
        let first_local = (first_line % CHUNK_LINES) as usize;
        if let Some(heights) = self.measured_heights.get_mut(&first_chunk) {
            heights[first_local..].fill(0);
        }
        self.measured_heights.retain(|chunk, heights| {
            *chunk <= first_chunk && heights.iter().any(|height| *height != 0)
        });
        self.measured_wrap_starts
            .retain(|line, _| *line < first_line);
        self.rebuild_fenwick();
    }

    /// Drops a single line's measured height without disturbing measurements on nearby lines.
    /// This is used when an editor-only decoration, such as an inline image preview, stops
    /// matching after a same-line text edit.
    pub(super) fn invalidate_line_layout(&mut self, line: u64) -> bool {
        if line >= self.line_count {
            return false;
        }
        let wraps_changed = self.measured_wrap_starts.remove(&line).is_some();
        let chunk = line / CHUNK_LINES;
        let local = (line % CHUNK_LINES) as usize;
        let Some(heights) = self.measured_heights.get_mut(&chunk) else {
            return wraps_changed;
        };
        if heights[local] == 0 {
            return wraps_changed;
        }
        heights[local] = 0;
        if heights.iter().all(|height| *height == 0) {
            self.measured_heights.remove(&chunk);
        }
        self.rebuild_fenwick();
        true
    }

    /// Applies a physical-line splice while retaining measurements whose source lines survive.
    /// The first replaced line keeps its old estimate until the next visible layout pass; rows
    /// after the splice move with their source lines instead of briefly falling back to defaults.
    pub(super) fn splice_lines(&mut self, old_range: Range<u64>, new_count: u64, new_total: u64) {
        let old_start = old_range.start.min(self.line_count);
        let old_end = old_range.end.min(self.line_count).max(old_start);
        let old_count = old_end - old_start;
        let measured = std::mem::take(&mut self.measured_heights);
        let measured_wraps = std::mem::take(&mut self.measured_wrap_starts);
        self.trailing_heights = std::mem::take(&mut self.trailing_heights)
            .into_iter()
            .filter_map(|(line, height)| {
                let mapped = if line < old_start {
                    Some(line)
                } else if line == old_start && new_count > 0 {
                    Some(old_start)
                } else if line >= old_end {
                    Some(if new_count >= old_count {
                        line.saturating_add(new_count - old_count)
                    } else {
                        line.saturating_sub(old_count - new_count)
                    })
                } else {
                    None
                };
                mapped
                    .filter(|line| *line < new_total)
                    .map(|line| (line, height))
            })
            .collect();
        self.line_count = new_total;

        for (chunk, heights) in measured {
            let chunk_start = chunk * CHUNK_LINES;
            for (local, height) in heights.into_iter().enumerate() {
                if height == 0 {
                    continue;
                }
                let old_line = chunk_start + local as u64;
                let new_line = if old_line < old_start {
                    Some(old_line)
                } else if old_line == old_start && new_count > 0 {
                    Some(old_start)
                } else if old_line >= old_end {
                    Some(if new_count >= old_count {
                        old_line.saturating_add(new_count - old_count)
                    } else {
                        old_line.saturating_sub(old_count - new_count)
                    })
                } else {
                    None
                };
                let Some(new_line) = new_line.filter(|line| *line < new_total) else {
                    continue;
                };
                let new_chunk = new_line / CHUNK_LINES;
                let new_local = (new_line % CHUNK_LINES) as usize;
                self.measured_heights
                    .entry(new_chunk)
                    .or_insert_with(|| Box::new([0; CHUNK_LINES as usize]))[new_local] = height;
            }
        }
        for (old_line, starts) in measured_wraps {
            let new_line = if old_line < old_start {
                Some(old_line)
            } else if old_line == old_start && new_count > 0 {
                Some(old_start)
            } else if old_line >= old_end {
                Some(if new_count >= old_count {
                    old_line.saturating_add(new_count - old_count)
                } else {
                    old_line.saturating_sub(old_count - new_count)
                })
            } else {
                None
            };
            if let Some(new_line) = new_line.filter(|line| *line < new_total) {
                self.measured_wrap_starts.insert(new_line, starts);
            }
        }
        self.rebuild_fenwick();
    }

    pub(super) fn height_revision(&self) -> u64 {
        self.height_revision
    }

    fn rebuild_fenwick(&mut self) {
        self.height_revision = self.height_revision.wrapping_add(1);
        self.height_fenwick = vec![0; self.line_count.div_ceil(CHUNK_LINES) as usize + 1];
        let baseline = pixels_to_fixed(self.line_height);
        for (&chunk, heights) in &self.measured_heights {
            let delta = heights
                .iter()
                .enumerate()
                .filter(|(local, _)| {
                    let line = chunk * CHUNK_LINES + *local as u64;
                    line < self.line_count && !self.is_hidden(line)
                })
                .map(|(_, height)| {
                    i64::from(measured_or_baseline(*height, baseline)) - i64::from(baseline)
                })
                .sum::<i64>();
            let mut index = chunk as usize + 1;
            while index < self.height_fenwick.len() {
                self.height_fenwick[index] += delta;
                index += index.isolate_lowest_one();
            }
        }
        for (&line, &height) in &self.trailing_heights {
            if line >= self.line_count || self.is_hidden(line) {
                continue;
            }
            let mut index = (line / CHUNK_LINES) as usize + 1;
            while index < self.height_fenwick.len() {
                self.height_fenwick[index] += i64::from(pixels_to_fixed(height));
                index += index.isolate_lowest_one();
            }
        }
    }

    pub(super) fn update_line_layout(
        &mut self,
        line: u64,
        row_count: usize,
        line_height: f32,
        before: f32,
        after: f32,
    ) -> bool {
        if line >= self.line_count {
            return false;
        }
        if self.is_hidden(line) {
            return false;
        }
        let row_count = if self.soft_wrap {
            row_count.max(1).min(u16::MAX as usize) as u16
        } else {
            1
        };
        let chunk = line / CHUNK_LINES;
        let local = (line % CHUNK_LINES) as usize;
        let baseline = pixels_to_fixed(self.line_height);
        let total_height = pixels_to_fixed(
            before.max(0.0) + after.max(0.0) + row_count as f32 * line_height.max(1.0),
        );
        let old_height = self
            .measured_heights
            .get(&chunk)
            .map_or(baseline, |heights| {
                measured_or_baseline(heights[local], baseline)
            });
        let height_changed = old_height != total_height;
        if height_changed && total_height == baseline {
            if let Some(heights) = self.measured_heights.get_mut(&chunk) {
                heights[local] = 0;
                if heights.iter().all(|height| *height == 0) {
                    self.measured_heights.remove(&chunk);
                }
            }
        } else if height_changed {
            self.measured_heights
                .entry(chunk)
                .or_insert_with(|| Box::new([0; CHUNK_LINES as usize]))[local] = total_height;
        }
        if height_changed {
            self.height_revision = self.height_revision.wrapping_add(1);
            let delta = i64::from(total_height) - i64::from(old_height);
            let mut index = chunk as usize + 1;
            while index < self.height_fenwick.len() {
                self.height_fenwick[index] += delta;
                index += index.isolate_lowest_one();
            }
        }

        height_changed
    }

    pub(super) fn update_line_wrap_starts(&mut self, line: u64, starts: &[usize]) -> bool {
        if line >= self.line_count || !self.soft_wrap || self.is_hidden(line) {
            return false;
        }
        let mut starts = starts
            .iter()
            .copied()
            .filter(|start| *start > 0)
            .map(|start| start.min(u32::MAX as usize) as u32)
            .collect::<Vec<_>>();
        starts.sort_unstable();
        starts.dedup();
        if starts.is_empty() {
            return self.measured_wrap_starts.remove(&line).is_some();
        }
        if self
            .measured_wrap_starts
            .get(&line)
            .is_some_and(|current| current.as_ref() == starts)
        {
            return false;
        }
        self.measured_wrap_starts.insert(line, Arc::from(starts));
        true
    }

    pub(super) fn line_wrap_starts(&self, line: u64) -> &[u32] {
        self.measured_wrap_starts
            .get(&line)
            .map_or(&[], |starts| starts.as_ref())
    }

    fn extra_height_before_chunk(&self, chunk: usize) -> i64 {
        let mut index = chunk;
        let mut total = 0i64;
        while index > 0 {
            total += self.height_fenwick[index];
            index &= index - 1;
        }
        total
    }

    pub(super) fn line_height_px(&self, line: u64) -> f32 {
        if self.is_hidden(line) {
            return 0.0;
        }
        let chunk = line / CHUNK_LINES;
        let local = (line % CHUNK_LINES) as usize;
        self.trailing_height(line)
            + self
                .measured_heights
                .get(&chunk)
                .map_or(self.line_height, |heights| {
                    fixed_to_pixels(measured_or_baseline(
                        heights[local],
                        pixels_to_fixed(self.line_height),
                    ))
                })
    }

    pub(super) fn line_start_y(&self, line: u64) -> f32 {
        let line = line.min(self.line_count);
        let chunk = line / CHUNK_LINES;
        let local = (line % CHUNK_LINES) as usize;
        let baseline = pixels_to_fixed(self.line_height);
        let local_extra = self.measured_heights.get(&chunk).map_or(0i64, |heights| {
            heights[..local]
                .iter()
                .enumerate()
                .filter(|(local, _)| !self.is_hidden(chunk * CHUNK_LINES + *local as u64))
                .map(|(_, height)| {
                    i64::from(measured_or_baseline(*height, baseline)) - i64::from(baseline)
                })
                .sum()
        });
        fixed_to_pixels_i64(
            (line - self.hidden_before(line)) as i64 * i64::from(baseline)
                + self.extra_height_before_chunk(chunk as usize)
                + local_extra
                + self
                    .trailing_heights
                    .range(chunk * CHUNK_LINES..line)
                    .filter(|(line, _)| !self.is_hidden(**line))
                    .map(|(_, height)| i64::from(pixels_to_fixed(*height)))
                    .sum::<i64>(),
        )
    }

    /// A fold near EOF can remove the rows supporting the current viewport.
    /// Keep exactly the space the anchored viewport still needs below the text.
    pub(super) fn fit_fold_viewport(&mut self, scroll_y: f32, viewport_height: f32, text_end: f32) {
        let viewport_end = scroll_y + viewport_height;
        self.fold_viewport_end =
            if scroll_y > 0.0 && viewport_end > text_end + self.bottom_overlay_clearance {
                viewport_end
            } else {
                0.0
            };
    }

    pub(super) fn scrollable_height(&self, text_end: f32) -> f32 {
        (text_end + self.bottom_overlay_clearance).max(self.fold_viewport_end)
    }

    pub(super) fn total_height(&self) -> f32 {
        self.scrollable_height(self.line_start_y(self.line_count))
    }

    pub(super) fn line_at_y(&self, y: f32) -> u64 {
        if self.line_count == 0 {
            return 0;
        }
        let target = y.max(0.0).min((self.total_height() - 0.01).max(0.0));
        let (mut low, mut high) = (0u64, self.line_count);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.line_start_y(middle + 1) <= target {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low.min(self.line_count - 1)
    }

    #[cfg(test)]
    pub(super) fn visible_line_range(
        &self,
        snapshot: &DocumentSnapshot,
        scroll_y: f32,
        viewport_height: f32,
    ) -> Range<u64> {
        let first = self.line_at_y(scroll_y).min(snapshot.len_lines());
        let last = self
            .line_at_y(scroll_y.max(0.0) + viewport_height.max(0.0))
            .saturating_add(2)
            .min(snapshot.len_lines());
        first..last.max(first)
    }

    pub(super) fn source_line(
        &self,
        snapshot: &DocumentSnapshot,
        line: LineIndex,
        anchor: Option<ByteOffset>,
    ) -> Option<VisibleSourceLine> {
        let source_range = snapshot.line_content_range(line).ok()?;
        let mut visible_start = source_range.start.0;
        if source_range.len() > self.max_shaped_line_bytes as u64
            && let Some(anchor) =
                anchor.filter(|anchor| *anchor >= source_range.start && *anchor <= source_range.end)
        {
            visible_start = anchor
                .0
                .saturating_sub(CARET_CONTEXT_BYTES)
                .max(source_range.start.0);
            while visible_start > source_range.start.0
                && !snapshot.is_char_boundary(ByteOffset(visible_start))
            {
                visible_start -= 1;
            }
        }
        let mut visible_end =
            (visible_start + self.max_shaped_line_bytes as u64).min(source_range.end.0);
        while visible_end > visible_start && !snapshot.is_char_boundary(ByteOffset(visible_end)) {
            visible_end -= 1;
        }
        let visible_range = ByteRange::new(visible_start, visible_end);
        let display = expand_tabs(snapshot.copy_range(visible_range));
        Some(VisibleSourceLine {
            source_range,
            visible_range,
            display,
        })
    }
}

// Zero is an unmeasured row. A measured row may be shorter than the default text line.
fn measured_or_baseline(height: u32, baseline: u32) -> u32 {
    if height == 0 { baseline } else { height }
}

fn pixels_to_fixed(pixels: f32) -> u32 {
    (pixels.max(0.0) * PIXEL_SCALE).round().min(u32::MAX as f32) as u32
}

fn fixed_to_pixels(pixels: u32) -> f32 {
    pixels as f32 / PIXEL_SCALE
}

fn fixed_to_pixels_i64(pixels: i64) -> f32 {
    pixels.max(0) as f32 / PIXEL_SCALE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_measurements_survive_chunk_boundaries_and_folds() {
        let mut map = EditorLayoutMap::default();
        map.configure(CHUNK_LINES + 3, 640.);
        let h = map.base_line_height();
        let row = CHUNK_LINES - 1;
        map.update_line_layout(row, 1, h / 2., 0., 0.);
        let start = map.line_start_y(row);
        let next = start + h / 2.;
        assert_eq!(map.line_height_px(row), h / 2.);
        assert_eq!(map.line_start_y(row + 1), next);
        assert_eq!(map.line_at_y(next - 1.), row);
        assert_eq!(map.line_at_y(next), row + 1);
        map.set_hidden_ranges(std::iter::once(row..row + 1).collect());
        assert_eq!(map.line_start_y(row + 1), start);
        map.set_hidden_ranges(Vec::new());
        assert_eq!(map.line_start_y(row + 1), next);
        map.invalidate_line_layout(row);
        assert_eq!(map.line_start_y(row + 1), start + h);
    }

    #[test]
    fn plot_trailing_height_survives_reflow_moves_with_source_and_respects_folds() {
        let mut map = EditorLayoutMap::default();
        map.configure(500, 640.0);
        let before = map.total_height();
        map.set_trailing_heights(std::collections::BTreeMap::from([(130, 300.0)]));
        assert_eq!(map.total_height(), before + 300.0);
        assert_eq!(map.line_at_y(map.line_start_y(130) + 250.0), 130);
        map.invalidate_layout();
        assert_eq!(map.total_height(), before + 300.0);
        map.splice_lines(0..0, 2, 502);
        assert_eq!(map.trailing_height(132), 300.0);
        assert_eq!(map.trailing_height(130), 0.0);
        map.set_hidden_ranges(std::iter::once(100..200).collect());
        assert_eq!(map.line_height_px(132), 0.0);
        map.set_hidden_ranges(Vec::new());
        assert_eq!(map.line_height_px(132), map.base_line_height() + 300.0);
        map.set_trailing_heights(Default::default());
        assert_eq!(map.total_height(), 502.0 * map.base_line_height());
    }

    #[test]
    fn sparse_height_index_maps_both_directions() {
        let mut map = EditorLayoutMap::default();
        map.configure(1_000_000, 640.0);
        assert!(map.update_line_layout(10, 4, 30.0, 8.0, 4.0));
        assert!(map.update_line_layout(511, 3, 24.0, 2.0, 2.0));
        assert_eq!(map.line_start_y(11), 10.0 * 22.0 + 132.0);
        assert_eq!(map.line_at_y(10.0 * 22.0 + 40.0), 10);
        assert_eq!(map.line_start_y(512), 512.0 * 22.0 + 110.0 + 54.0);
        assert_eq!(map.measured_heights.len(), 2);
    }

    #[test]
    fn live_resize_keeps_measured_heights_until_rows_are_remeasured() {
        let mut map = EditorLayoutMap::default();
        map.configure(1_000, 400.0);
        map.update_line_layout(500, 5, 22.0, 0.0, 0.0);
        map.update_line_wrap_starts(500, &[10, 20, 30, 40]);
        let before = map.total_height();

        assert!(map.configure_for_resize(1_000, 399.0));
        assert_eq!(map.total_height(), before);
        assert_eq!(map.line_height_px(500), 110.0);
        assert!(map.line_wrap_starts(500).is_empty());

        map.update_line_layout(500, 6, 22.0, 0.0, 0.0);
        assert_eq!(map.total_height(), before + 22.0);
        assert!(map.configure_for_resize(1_000, 398.0));
        assert_eq!(map.total_height(), before + 22.0);
    }

    #[test]
    fn editing_late_lines_preserves_measured_prefix() {
        let mut map = EditorLayoutMap::default();
        map.configure(1_000, 640.0);
        map.update_line_layout(10, 4, 30.0, 8.0, 4.0);
        map.update_line_layout(800, 5, 22.0, 0.0, 0.0);
        map.invalidate_layout_from(700);
        assert_eq!(map.line_start_y(11), 10.0 * 22.0 + 132.0);
        assert_eq!(map.line_start_y(801), 801.0 * 22.0 + 110.0);

        map.configure(1_001, 640.0);
        assert_eq!(map.line_start_y(11), 10.0 * 22.0 + 132.0);
    }

    #[test]
    fn invalidating_one_line_restores_its_baseline_without_touching_neighbors() {
        let mut map = EditorLayoutMap::default();
        map.configure(1_000, 640.0);
        map.update_line_layout(66, 1, 240.0, 8.0, 8.0);
        map.update_line_layout(800, 5, 22.0, 0.0, 0.0);
        let before = map.total_height();

        assert!(map.invalidate_line_layout(66));

        assert_eq!(map.line_height_px(66), super::super::LINE_HEIGHT);
        assert_eq!(map.line_height_px(800), 110.0);
        assert_eq!(
            map.total_height(),
            before - (256.0 - super::super::LINE_HEIGHT)
        );
        assert!(!map.invalidate_line_layout(66));
    }

    #[test]
    fn line_splice_moves_downstream_measurements_without_a_default_height_phase() {
        let mut map = EditorLayoutMap::default();
        map.configure(1_000, 640.0);
        map.update_line_layout(500, 3, 24.0, 2.0, 2.0);
        map.update_line_layout(800, 5, 22.0, 0.0, 0.0);
        let before = map.total_height();

        map.splice_lines(500..501, 2, 1_001);

        assert_eq!(map.line_height_px(500), 76.0);
        assert_eq!(map.line_height_px(501), super::super::LINE_HEIGHT);
        assert_eq!(map.line_height_px(801), 110.0);
        assert_eq!(map.total_height(), before + super::super::LINE_HEIGHT);

        map.splice_lines(500..502, 1, 1_000);

        assert_eq!(map.line_height_px(500), 76.0);
        assert_eq!(map.line_height_px(800), 110.0);
        assert_eq!(map.total_height(), before);
    }

    #[test]
    fn wrap_boundaries_follow_the_same_sparse_invalidation_and_splice_rules() {
        let mut map = EditorLayoutMap::default();
        map.configure(1_000, 640.0);
        assert!(map.update_line_wrap_starts(500, &[12, 29]));
        assert!(map.update_line_wrap_starts(800, &[8]));
        assert_eq!(map.line_wrap_starts(500), &[12, 29]);

        map.splice_lines(500..501, 2, 1_001);
        assert_eq!(map.line_wrap_starts(500), &[12, 29]);
        assert_eq!(map.line_wrap_starts(801), &[8]);

        map.invalidate_layout_from(700);
        assert_eq!(map.line_wrap_starts(500), &[12, 29]);
        assert!(map.line_wrap_starts(801).is_empty());
        assert!(map.invalidate_line_layout(500));
        assert!(map.line_wrap_starts(500).is_empty());
    }

    #[test]
    fn shrinking_then_growing_does_not_reuse_deleted_line_measurements() {
        let mut map = EditorLayoutMap::default();
        map.configure(300, 640.0);
        map.update_line_layout(290, 3, 30.0, 8.0, 4.0);
        map.configure(280, 640.0);
        map.configure(300, 640.0);
        assert_eq!(map.line_height_px(290), 22.0);
        assert_eq!(map.total_height(), 300.0 * 22.0);
    }

    #[test]
    fn hidden_ranges_use_zero_height_and_keep_source_mapping() {
        let mut map = EditorLayoutMap::default();
        map.configure(10, 640.0);
        assert!(map.set_hidden_ranges(std::iter::once(2..5).collect()));
        assert_eq!(map.line_start_y(5), 2.0 * 22.0);
        assert_eq!(map.line_at_y(2.0 * 22.0), 5);
        assert_eq!(map.hidden_after(1), 3);
        assert!(!map.set_hidden_ranges(std::iter::once(2..5).collect()));
        assert_eq!(map.visible_line_count(), 7);
        assert_eq!(map.visible_ordinal_for_line(5), 2);
        assert_eq!(map.source_line_for_visible_ordinal(2), Some(5));
    }

    #[test]
    fn fold_ordinals_match_visible_rows_even_when_the_document_shrinks() {
        let mut map = EditorLayoutMap::default();
        for mask in 0..128 {
            let hidden = |line: u64| mask & (1 << line) != 0;
            let mut ranges = Vec::new();
            let mut line = 0;
            while line < 7 {
                if hidden(line) {
                    let start = line;
                    while line < 7 && hidden(line) {
                        line += 1;
                    }
                    ranges.push(start..line);
                } else {
                    line += 1;
                }
            }
            map.set_hidden_ranges(ranges);
            for len in (0..=7).rev() {
                map.configure(len, 640.);
                let visible: Vec<_> = (0..len).filter(|&line| !hidden(line)).collect();
                assert_eq!(map.visible_line_count(), visible.len() as u64);
                for line in 0..=len {
                    let ordinal = visible.partition_point(|&v| v < line);
                    assert_eq!(map.visible_ordinal_for_line(line), ordinal as u64);
                }
                for ordinal in 0..=len {
                    let expected = visible.get(ordinal as usize).or(visible.last()).copied();
                    assert_eq!(map.source_line_for_visible_ordinal(ordinal), expected);
                }
            }
        }
    }

    #[test]
    fn folding_preserves_measured_heights_for_expand_without_a_baseline_frame() {
        let mut map = EditorLayoutMap::default();
        map.configure(10, 640.0);
        map.update_line_layout(1, 4, 30.0, 8.0, 4.0);
        map.update_line_layout(5, 3, 24.0, 2.0, 2.0);
        let expanded_height = map.total_height();

        assert!(map.set_hidden_ranges(std::iter::once(1..5).collect()));
        assert_eq!(map.line_height_px(1), 0.0);
        assert_eq!(map.line_start_y(5), super::super::LINE_HEIGHT);
        assert_eq!(map.total_height(), expanded_height - 4.0 * 22.0 - 110.0);

        assert!(map.set_hidden_ranges(Vec::new()));
        assert_eq!(map.line_height_px(1), 132.0);
        assert_eq!(map.line_height_px(5), 76.0);
        assert_eq!(map.total_height(), expanded_height);
    }

    #[test]
    fn tab_expansion_round_trips_source_boundaries() {
        let display = expand_tabs("a\tb".to_owned());
        assert_eq!(display.text, "a   b");
        assert_eq!(display.source_to_display(2), 4);
        assert_eq!(display.display_to_source(4), 2);
    }

    #[test]
    fn queries_only_viewport_lines_and_caps_extreme_shaping() {
        let mut source = "line\n".repeat(100_000);
        source.push_str(&"界".repeat(30_000));
        let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
        let mut map = EditorLayoutMap::default();
        map.configure(snapshot.len_lines(), 800.0);
        let visible = map.visible_line_range(&snapshot, 50_000.0, 720.0);
        assert!(visible.end - visible.start <= 40);
        let last = map
            .source_line(&snapshot, LineIndex(snapshot.len_lines() - 1), None)
            .unwrap();
        assert!(last.visible_range.end < last.source_range.end);
        assert!(last.display.text.len() <= DEFAULT_MAX_SHAPED_LINE_BYTES);
        let anchored = map
            .source_line(
                &snapshot,
                LineIndex(snapshot.len_lines() - 1),
                Some(last.source_range.end),
            )
            .unwrap();
        assert_eq!(anchored.visible_range.end, anchored.source_range.end);
    }
}
