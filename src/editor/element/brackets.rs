//! Paint decorations derived from document byte ranges. Caret moves do not change text runs.
use super::*;
use crate::document::{DocumentId, DocumentSnapshot, Revision, TextProjection};
use crate::editor::folding::EditorFoldState;
use crate::motion::{Easing, MotionSpec};
use std::time::{Duration, Instant};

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
) -> Option<ActivePair> {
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
        .map(|pair| ActivePair {
            pair,
            from_close: pair[1].start == byte,
        })
}

/// The full shaped cell sets the mark's position; the fold clip only crops its paint.
#[derive(Clone, Copy)]
pub(super) struct GlyphCell {
    bounds: Bounds<Pixels>,
    pub(super) visible: Bounds<Pixels>,
}

impl GlyphCell {
    pub(super) fn marks(self, color: gpui::Hsla, pulse: f32) -> impl Iterator<Item = PaintQuad> {
        endpoint_marks(self.bounds, color, pulse).filter_map(move |mut mark| {
            mark.bounds = mark.bounds.intersect(&self.visible);
            (!mark.bounds.is_empty()).then_some(mark)
        })
    }
}

pub(super) fn glyph_cell(hit: &HitRow, token: ByteRange) -> Option<GlyphCell> {
    if token.start < hit.range.start || token.end > hit.range.end {
        return None;
    }
    let local =
        (token.start.0 - hit.range.start.0) as usize..(token.end.0 - hit.range.start.0) as usize;
    let (start, end) = hit.positions_for_display_range(hit.display.display_range(local))?;
    let origin = point(hit.text_origin_x + start.x, hit.origin_y + start.y);
    let bounds = Bounds::new(origin, size(end.x - start.x, hit.line_height));
    let visible = Bounds::from_corners(
        point(bounds.left(), bounds.top().max(hit.visible_top)),
        point(bounds.right(), bounds.bottom().min(hit.visible_bottom)),
    );
    (!visible.is_empty()).then_some(GlyphCell { bounds, visible })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ActivePair {
    pair: [ByteRange; 2],
    from_close: bool,
}

#[derive(Default)]
pub(in crate::editor) struct MatchMotion {
    active: Option<MatchAnimation>,
}

struct MatchAnimation {
    frame: MatchFrame,
    version: (DocumentId, Revision),
    started: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(super) struct MatchFrame {
    target: ActivePair,
    depth: Option<usize>,
    pub(super) progress: f32,
    lines: [u64; 2],
    indent: usize,
}

impl MatchMotion {
    pub(super) fn sample(
        &mut self,
        target: Option<ActivePair>,
        snapshot: &DocumentSnapshot,
        folds: &EditorFoldState,
        reduced: bool,
        now: Instant,
    ) -> Option<MatchFrame> {
        const MOTION: MotionSpec = MotionSpec::new(Duration::from_millis(460), Easing::Linear);
        let Some(target) = target else {
            self.active = None;
            return None;
        };
        let version = (snapshot.document_id(), snapshot.revision());
        if self
            .active
            .as_ref()
            .is_none_or(|a| a.frame.target != target || a.version != version)
        {
            let lines = target.pair.map(|range| snapshot.line_of_byte(range.start));
            let (indent, depth) = if lines[0] == lines[1] {
                (0, None)
            } else {
                let range = snapshot.line_content_range(LineIndex(lines[0])).ok()?;
                let depth = folds
                    .with_brackets(lines[0], |syntax| {
                        syntax
                            .in_range(target.pair[0])
                            .first()
                            .map(|(_, depth)| *depth)
                    })
                    .flatten();
                (
                    crate::editor::layout_map::indentation_columns(snapshot.bytes_in(range)),
                    depth,
                )
            };
            self.active = Some(MatchAnimation {
                frame: MatchFrame {
                    target,
                    lines,
                    indent,
                    depth,
                    progress: 0.,
                },
                version,
                started: Some(now),
            });
        }
        let active = self.active.as_mut()?;
        if reduced {
            active.started = None;
        }
        let progress = active
            .started
            .map_or(1., |start| MOTION.sample(start, now).progress);
        Some(MatchFrame {
            progress,
            ..active.frame
        })
    }
}

/// Both real glyphs and virtual folded punctuation use the same resting mark and pulse.
pub(super) fn endpoint_marks(
    cell: Bounds<Pixels>,
    color: gpui::Hsla,
    pulse: f32,
) -> impl Iterator<Item = PaintQuad> {
    let radius = cell.size.width * 0.46;
    let center = cell.center();
    let halo = (pulse > 0.).then(|| {
        fill(
            Bounds::new(
                point(center.x - radius, center.y - cell.size.height * 0.34),
                size(radius * 2., cell.size.height * 0.68),
            ),
            color.opacity(pulse * 0.24),
        )
        .corner_radii(radius)
    });
    let mark = fill(
        Bounds::new(
            point(center.x - radius, cell.bottom() - cell.size.height * 0.13),
            size(radius * 2., px(1.5).min(cell.size.height * 0.13)),
        ),
        color.opacity(0.65 + 0.35 * pulse),
    )
    .corner_radii(px(1.));
    halo.into_iter().chain(std::iter::once(mark))
}

impl MatchFrame {
    pub(super) fn closing_pulse(self, pair: [ByteRange; 2]) -> Option<f32> {
        (self.target.pair == pair).then(|| self.pulse(1))
    }

    fn pulse(self, index: usize) -> f32 {
        if index == usize::from(self.target.from_close) {
            (1. - self.progress / 0.38).max(0.)
        } else {
            let t = ((self.progress - 0.56) / 0.44).clamp(0., 1.);
            4. * t * (1. - t)
        }
    }

    pub(super) fn decorations(
        self,
        rows: &[PaintRow],
        editor: &SemanticEditor,
        viewport: Bounds<Pixels>,
        window: &Window,
    ) -> Vec<PaintQuad> {
        let mut quads = Vec::new();
        let endpoints = self.target.pair.map(|token| {
            let i = rows.partition_point(|row| row.hit.range.end <= token.start);
            let row = rows.get(i)?;
            Some((
                i,
                glyph_cell(&row.hit, token)?,
                row.run_at_byte(token.start)?,
            ))
        });
        let [open, close] = self.lines;
        let interior = &rows[rows.partition_point(|r| r.hit.line.0 <= open)..];
        let interior = &interior[..interior.partition_point(|r| r.hit.line.0 < close)];
        if let Some(row) = interior.first()
            && !editor.display_map.is_hidden(open)
            && !editor.display_map.is_hidden(close)
            && !endpoints[0].is_some_and(|(i, _, _)| rows[i].folded)
        {
            let endpoint = endpoints[0].or(endpoints[1]);
            let theme = current_theme();
            let color = self
                .depth
                .filter(|_| editor.rainbow_brackets)
                .map_or(theme.foreground, |depth| {
                    theme.bracket_palette[depth % theme.bracket_palette.len()]
                });
            // A single shaped space keeps the lane stable when either endpoint
            // scrolls offscreen. The source indentation already includes tab stops.
            let mut space = endpoint
                .map(|(_, _, run)| run)
                .or_else(|| row.preview_runs.first())
                .cloned()
                .unwrap_or_else(|| window.text_style().to_run(1));
            space.len = 1;
            let advance = window
                .text_system()
                .shape_line(" ".into(), row.hit.layout.font_size(), &[space], None)
                .width;
            let x = row.hit.text_origin_x + advance * (self.indent as f32 + 0.5);
            let top = endpoints[0]
                .map_or(viewport.top(), |(_, cell, _)| cell.bounds.bottom())
                .max(viewport.top());
            let bottom = endpoints[1]
                .map_or(viewport.bottom(), |(_, cell, _)| cell.bounds.top())
                .min(viewport.bottom());
            self.guide(
                x,
                top,
                bottom,
                gpui::rgb(color).into(),
                interior,
                &mut quads,
            );
        }
        for (index, endpoint) in endpoints.into_iter().enumerate() {
            if let Some((_, cell, run)) = endpoint {
                quads.extend(cell.marks(run.color, self.pulse(index)));
            }
        }
        quads
    }

    fn guide(
        self,
        x: Pixels,
        top: Pixels,
        bottom: Pixels,
        color: gpui::Hsla,
        rows: &[PaintRow],
        quads: &mut Vec<PaintQuad>,
    ) {
        if bottom <= top {
            return;
        }
        let t = (self.progress / 0.72).min(1.);
        let eased = t * t * (3. - 2. * t);
        let head = top
            + (bottom - top)
                * if self.target.from_close {
                    1. - eased
                } else {
                    eased
                };
        let length = ((bottom - top) * 0.23).min(px(32.));
        let tail = if self.target.from_close {
            head + length
        } else {
            head - length
        };
        for row in rows {
            let hit = &row.hit;
            // Restrict the lane to actual leading whitespace. Continuations and
            // irregularly indented code may contain ink in the same column.
            let content = hit.display.text.trim_start();
            if !content.is_empty()
                && hit
                    .position_for_display_index(hit.display.text.len() - content.len())
                    .is_none_or(|p| p.y == px(0.) && hit.text_origin_x + p.x <= x + px(1.))
            {
                continue;
            }
            let a = top.max(hit.visible_top).max(hit.origin_y);
            let b = bottom
                .min(hit.visible_bottom)
                .min(hit.origin_y + hit.line_height);
            if b <= a {
                continue;
            }
            quads.push(fill(
                Bounds::new(point(x - px(0.5), a), size(px(1.), b - a)),
                color.opacity(0.25),
            ));
            let lo = head.min(tail).max(a);
            let hi = head.max(tail).min(b);
            if t < 1. && hi > lo {
                let opacity =
                    |y: Pixels| (1. - f32::from((head - y).abs()) / f32::from(length)) * 0.9;
                let gradient = gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(color.opacity(opacity(lo)), 0.),
                    gpui::linear_color_stop(color.opacity(opacity(hi)), 1.),
                );
                quads.push(fill(
                    Bounds::new(point(x - px(1.25), lo), size(px(2.5), hi - lo)),
                    gradient,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracket_motion_restarts_only_when_the_match_changes_and_respects_reduced_motion() {
        let snapshot = DocumentSnapshot::from_utf8(b"\t[\n    0\n]".to_vec()).unwrap();
        let opening = ActivePair {
            pair: [ByteRange::new(1, 2), ByteRange::new(9, 10)],
            from_close: false,
        };
        let closing = ActivePair {
            from_close: true,
            ..opening
        };
        let start = Instant::now();
        let mut motion = MatchMotion::default();
        let mut sample = |ms, target, reduced| {
            motion.sample(
                target,
                &snapshot,
                &EditorFoldState::default(),
                reduced,
                start + Duration::from_millis(ms),
            )
        };
        let first = sample(0, Some(opening), false).unwrap();
        assert_eq!(first.indent, 4);
        assert_eq!([first.pulse(0), first.pulse(1)], [1., 0.]);
        let arrival = sample(360, Some(opening), false).unwrap();
        assert_eq!(arrival.pulse(0), 0.);
        assert!(arrival.pulse(1) > 0.9);
        assert_eq!(sample(700, Some(opening), false).unwrap().progress, 1.);
        let reverse = sample(710, Some(closing), false).unwrap();
        assert_eq!([reverse.pulse(0), reverse.pulse(1)], [0., 1.]);
        let still = sample(720, Some(closing), true).unwrap();
        assert_eq!([still.pulse(0), still.pulse(1)], [0., 0.]);
        assert_eq!(sample(725, Some(closing), false).unwrap().progress, 1.);
        assert!(sample(730, None, false).is_none());
        assert_eq!(sample(740, Some(closing), false).unwrap().progress, 0.);
    }
}
