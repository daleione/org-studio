//! Paint decorations derived from document byte ranges. Caret moves do not change text runs.
use super::*;
use crate::document::{DocumentSnapshot, TextProjection};

pub(super) fn color_runs(
    runs: Vec<TextRun>,
    tokens: Vec<(ByteRange, usize)>,
    start: ByteOffset,
    display: &TextProjection,
    palette: &[u32],
) -> Vec<TextRun> {
    if tokens.is_empty() {
        return runs;
    }
    let mut tokens = tokens
        .into_iter()
        .map(|(range, depth)| {
            let local = (range.start.0 - start.0) as usize..(range.end.0 - start.0) as usize;
            (
                display.display_range(local),
                gpui::rgb(palette[depth % palette.len()]).into(),
            )
        })
        .filter(|(range, _)| !range.is_empty())
        .peekable();
    let mut result = Vec::with_capacity(runs.len());
    let mut pos = 0;
    for run in runs {
        let end = pos + run.len;
        while pos < end {
            let mut segment = run.clone();
            let stop = match tokens.peek() {
                Some((range, _)) if pos < range.start => end.min(range.start),
                Some((range, color)) => {
                    segment.color = *color;
                    let stop = end.min(range.end);
                    if stop == range.end {
                        tokens.next();
                    }
                    stop
                }
                None => end,
            };
            segment.len = stop - pos;
            result.push(segment);
            pos = stop;
        }
    }
    result
}

pub(super) fn active_pair(
    editor: &SemanticEditor,
    snapshot: &DocumentSnapshot,
) -> Option<[ByteRange; 2]> {
    let caret = editor.selection.head();
    let line = snapshot.line_of_byte(caret);
    let source = snapshot.line_content_range(LineIndex(line)).ok()?;
    // The block caret owns the character beneath it. Only at EOL can it refer
    // to the previous character, and never across a line boundary.
    let byte = if caret == source.end && caret > source.start {
        ByteOffset(caret.0 - 1)
    } else {
        caret
    };
    editor
        .folds
        .with_brackets(line, |syntax| syntax.pair_at(byte))
        .flatten()
}

/// A source delimiter's shaped cell, clipped to the visible part of its animated row.
pub(super) fn glyph_bounds(hit: &HitRow, token: ByteRange) -> Option<Bounds<Pixels>> {
    if token.start < hit.range.start || token.end > hit.range.end {
        return None;
    }
    let local =
        (token.start.0 - hit.range.start.0) as usize..(token.end.0 - hit.range.start.0) as usize;
    let (start, end) = hit.positions_for_display_range(hit.display.display_range(local))?;
    let top = (hit.origin_y + start.y).max(hit.visible_top);
    let bottom = (hit.origin_y + start.y + hit.line_height).min(hit.visible_bottom);
    (end.x > start.x && bottom > top).then(|| {
        Bounds::from_corners(
            point(hit.text_origin_x + start.x, top),
            point(hit.text_origin_x + end.x, bottom),
        )
    })
}

pub(super) fn match_outline(cell: Bounds<Pixels>) -> Option<PaintQuad> {
    let bounds = Bounds::from_corners(
        point(cell.left(), cell.top() + px(1.)),
        point(cell.right(), cell.bottom() - px(1.)),
    );
    (bounds.size.height > px(0.) && bounds.size.width > px(0.)).then(|| {
        quad(
            bounds,
            px(2.),
            gpui::transparent_black(),
            px(1.),
            gpui::rgb(current_theme().accent),
            BorderStyle::default(),
        )
    })
}

pub(super) fn matching_outlines(
    pair: [ByteRange; 2],
    rows: &[PaintRow],
    quads: &mut Vec<PaintQuad>,
) {
    for row in rows {
        quads.extend(
            pair.into_iter()
                .filter_map(|token| glyph_bounds(&row.hit, token).and_then(match_outline)),
        );
    }
}
