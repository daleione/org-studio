//! Geometry of a fold transition in the editor's measured source-line layout.
use super::layout_map::EditorLayoutMap;
use std::{cell::RefCell, ops::Range, sync::Arc};

struct SlidingBlock {
    lines: Range<u64>,
    top: f32,
    height: f32,
    height_before: f32,
}

impl SlidingBlock {
    fn clip_top(&self, hidden_fraction: f32) -> f32 {
        self.top - self.height_before * hidden_fraction
    }

    fn displacement(&self, hidden_fraction: f32) -> f32 {
        (self.height_before + self.height) * hidden_fraction
    }
}

/// A transition keeps its measured block extents across animation frames.
/// Wrapping, image measurements and other height changes invalidate them.
pub(super) struct FoldBlocks {
    pub(super) lines: Vec<Range<u64>>,
    measured: RefCell<Option<(u64, Arc<[SlidingBlock]>)>>,
}

impl FoldBlocks {
    pub(super) fn new(lines: Vec<Range<u64>>) -> Self {
        Self {
            lines,
            measured: RefCell::default(),
        }
    }

    pub(super) fn frame<'a>(&self, layout: &'a EditorLayoutMap, visible: f32) -> FoldFrame<'a> {
        let mut cache = self.measured.borrow_mut();
        let revision = layout.height_revision();
        if let Some((cached, blocks)) = cache.as_ref()
            && *cached == revision
        {
            return FoldFrame {
                layout,
                blocks: blocks.clone(),
                hidden_fraction: 1. - visible,
            };
        }
        let mut height_before = 0.;
        let blocks: Arc<[_]> = self
            .lines
            .iter()
            .map(|lines| {
                let top = layout.line_start_y(lines.start);
                let height = layout.line_start_y(lines.end) - top;
                let block = SlidingBlock {
                    lines: lines.clone(),
                    top,
                    height,
                    height_before,
                };
                height_before += height;
                block
            })
            .collect();
        *cache = Some((revision, blocks.clone()));
        FoldFrame {
            layout,
            blocks,
            hidden_fraction: 1. - visible,
        }
    }
}

pub(super) struct FoldFrame<'a> {
    layout: &'a EditorLayoutMap,
    blocks: Arc<[SlidingBlock]>,
    hidden_fraction: f32,
}

impl<'a> FoldFrame<'a> {
    pub(super) fn unfolded(layout: &'a EditorLayoutMap) -> Self {
        Self {
            layout,
            blocks: Arc::default(),
            hidden_fraction: 0.,
        }
    }

    /// The origin moves with the whole block. Only its intersection with the
    /// block's clip is visible or available for hit testing.
    pub(super) fn row(&self, line: u64) -> (f32, Option<Range<f32>>) {
        let y = self.layout.line_start_y(line);
        let next = self
            .blocks
            .partition_point(|block| block.lines.start <= line);
        match self.blocks[..next].last() {
            Some(block) => (
                y - block.displacement(self.hidden_fraction),
                (line < block.lines.end).then(|| {
                    let top = block.clip_top(self.hidden_fraction);
                    top..top + block.height * (1. - self.hidden_fraction)
                }),
            ),
            None => (y, None),
        }
    }

    pub(super) fn line_start_y(&self, line: u64) -> f32 {
        let (y, clip) = self.row(line);
        clip.map_or(y, |clip| y.max(clip.start))
    }

    pub(super) fn line_at_y(&self, y: f32) -> u64 {
        let y = y.max(0.);
        let next = self
            .blocks
            .partition_point(|block| block.clip_top(self.hidden_fraction) <= y);
        let offset = self.blocks[..next]
            .last()
            .map_or(0., |block| block.displacement(self.hidden_fraction));
        self.layout.line_at_y(y + offset)
    }

    pub(super) fn visible_lines(&self, scroll_y: f32, height: f32) -> Vec<u64> {
        let mut start = self.line_at_y(scroll_y);
        let end =
            (self.line_at_y(scroll_y.max(0.) + height.max(0.)) + 2).min(self.layout.line_count());
        let mut lines = Vec::new();
        let first = self
            .blocks
            .partition_point(|block| block.lines.end <= start);
        for block in self.blocks[first..]
            .iter()
            .take_while(|block| block.lines.start < end)
        {
            lines.extend(self.layout.visible_lines(start..block.lines.start.min(end)));
            // The top of the shell reveals a suffix of the original content.
            // Jump directly to the first exposed row, even in a very large fold.
            let first_visible = if self.hidden_fraction == 1. {
                block.lines.end
            } else {
                self.layout
                    .line_at_y(block.top + block.height * self.hidden_fraction)
            };
            start = start.max(first_visible.min(block.lines.end));
        }
        lines.extend(self.layout.visible_lines(start..end));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_blocks_follow_remeasured_paragraph_heights() {
        let mut layout = EditorLayoutMap::default();
        layout.configure(10, 640.);
        let h = layout.base_line_height();
        let blocks = FoldBlocks::new(std::iter::once(1..5).collect());
        assert_eq!(blocks.frame(&layout, 0.5).line_start_y(5), 3. * h);
        layout.update_line_layout(2, 3, h, 0., 0.);
        let frame = blocks.frame(&layout, 0.5);
        assert_eq!(frame.line_start_y(5), 4. * h);
        assert_eq!(frame.line_at_y(h), 2);
    }

    #[test]
    fn viewport_keeps_contiguous_rows_across_large_sliding_blocks() {
        let mut layout = EditorLayoutMap::default();
        layout.configure(70_000, 640.);
        let blocks = FoldBlocks::new(vec![1..20_001, 20_002..60_002]);
        let h = layout.base_line_height();
        let frame = blocks.frame(&layout, 0.0001);
        // Two lines remain in the first shell, four in the second.
        let rows = frame.visible_lines(0., 7.5 * h);
        assert_eq!(
            rows,
            [
                0, 19_999, 20_000, 20_001, 59_998, 59_999, 60_000, 60_001, 60_002
            ]
        );
        for (i, &row) in rows.iter().enumerate() {
            assert_eq!(frame.line_at_y((i as f32 + 0.5) * h), row);
        }
        let closed = blocks.frame(&layout, 0.);
        assert_eq!(
            closed.visible_lines(0., 2.5 * h),
            [0, 20_001, 60_002, 60_003]
        );
    }
}
