//! Fold annotations use independently measured elements outside source text.
//! They cannot wrap the editing line or become part of a selection.
use super::*;
use crate::components::UiTextExt;
use crate::editor::fold_peek::{Content, PeekHit};
use crate::editor::folding::{FOLD_MARKER, InlineClose, SummaryKind};
use gpui::{AnyElement, AvailableSpace, SharedString, canvas, div, prelude::*, rgb};

struct Piece {
    element: AnyElement,
    width: Pixels,
    peek: Option<Content>,
}

impl Piece {
    fn measure(element: impl IntoElement, window: &mut Window, cx: &mut App) -> Self {
        let mut element = element.into_any_element();
        let width = element
            .layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            )
            .width;
        Self {
            element,
            width,
            peek: None,
        }
    }
}

pub(super) struct SummaryRow {
    clip: Bounds<Pixels>,
    elements: Vec<AnyElement>,
}

impl SummaryRow {
    pub(super) fn paint(&mut self, window: &mut Window, cx: &mut App) {
        window.with_content_mask(Some(ContentMask { bounds: self.clip }), |window| {
            for element in &mut self.elements {
                element.paint(window, cx);
            }
        });
    }
}

fn badge_digit(label: SharedString, diameter: Pixels) -> impl IntoElement {
    let font_size = diameter * 0.70;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let style = window.text_style();
            let run = style.to_run(label.len());
            let system = window.text_system();
            let line = system.shape_line(label.clone(), font_size, &[run], None);
            // A digit's visible center can differ from the center of its advance and line box.
            let ink = line.runs.first().and_then(|run| {
                system
                    .typographic_bounds(run.font_id, font_size, label.chars().next()?)
                    .ok()
            });
            let baseline = (diameter + line.ascent - line.descent) / 2.;
            let center = bounds.center();
            let origin = ink.map_or(point(center.x - line.width / 2., bounds.top()), |ink| {
                point(
                    center.x - ink.center().x,
                    center.y + ink.center().y - baseline,
                )
            });
            let _ = line.paint(origin, diameter, TextAlign::Left, None, window, cx);
        },
    )
    .size_full()
}

fn item_badge(label: SharedString, height: Pixels) -> gpui::Div {
    let fill = rgb(current_theme().fold_accent);
    let diameter = height * 0.60;
    div()
        .group("json-fold-item")
        .w(diameter + px(2.))
        .h(height)
        .flex()
        .items_center()
        .justify_center()
        .font(crate::typography::ui_font(".SystemUIFont"))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(gpui::white())
        .child(
            div()
                .size(diameter)
                .rounded_full()
                .bg(fill)
                .group_hover("json-fold-item", move |s| {
                    s.bg(fill.blend(gpui::white().opacity(0.12).into()))
                })
                .child(badge_digit(label, diameter)),
        )
}

fn closing_punctuation(
    row: &PaintRow,
    suffix: InlineClose,
    pulse: Option<f32>,
) -> Option<impl IntoElement + use<>> {
    let hit = &row.hit;
    let height = hit.line_height;
    let line = hit.line.0;
    let opener = row.run_at_byte(suffix.pair[0].start)?;
    let color = opener.color;
    let theme = current_theme();
    Some(
        div()
            .id(("json-fold-close", line as usize))
            .debug_selector(move || format!("json-fold-close-{line}"))
            .h(height)
            .flex()
            .items_center()
            .font(opener.font.clone())
            .text_size(hit.layout.font_size())
            .text_color(opener.color)
            .child(
                div()
                    .relative()
                    .h(height)
                    .flex()
                    .items_center()
                    .child(suffix.delimiter)
                    .when_some(pulse, |s, pulse| {
                        s.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, _| {
                                    for mark in
                                        super::brackets::endpoint_marks(bounds, color, pulse)
                                    {
                                        crate::document_preview::quad(window, mark);
                                    }
                                },
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                    }),
            )
            .when(suffix.trailing_comma, |s| {
                s.child(div().text_color(rgb(theme.foreground)).child(","))
            }),
    )
}

pub(super) fn prepaint(
    host: &gpui::Entity<SemanticEditor>,
    rows: &mut [PaintRow],
    mut caret: Option<&mut PaintedCaret>,
    matched: Option<super::brackets::MatchFrame>,
    viewport: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> (Vec<SummaryRow>, Vec<PeekHit>) {
    let mut hits = Vec::new();
    let mut elements = Vec::new();
    let editor = host.read(cx);
    let snapshot = editor.snapshot(cx);
    let language = editor.ui_language;
    let selection = editor.selection;
    let animating = editor.fold_animation.is_some();
    let theme = current_theme();
    let mut remaining = rows;
    while let Some((row, following)) = remaining.split_first_mut() {
        remaining = following;
        if !row.json_fold {
            continue;
        }
        let line = row.hit.line.0;
        let dots = host
            .read(cx)
            .fold_animation
            .as_ref()
            .and_then(|a| a.transitioning_marker_dots(line));
        if !row.folded && dots.is_none() {
            continue;
        }
        let gutter_hit = row
            .folded
            .then_some(row.hit.fold_disclosure)
            .flatten()
            .map(|bounds| {
                hits.push(PeekHit::new(
                    line,
                    Content::JsonBody,
                    bounds,
                    bounds.origin.x,
                ));
                hits.len() - 1
            });
        let summary = host.read(cx).folds.json_summary(line);
        if summary.is_some() && !row.folded {
            continue;
        }
        let Some(end) = row
            .hit
            .position_for_display_index(row.hit.display.text.len())
        else {
            continue;
        };
        if snapshot
            .line_content_range(row.hit.line)
            .ok()
            .is_none_or(|range| range.end != row.hit.range.end)
        {
            continue;
        }
        let height = row.hit.line_height;
        let font_size = (height * 0.59).max(px(9.));
        let gap = font_size * 0.22;
        let text_end = row.hit.text_origin_x + end.x;
        let mut x = text_end + gap;
        let y = row.hit.origin_y + end.y;
        let clip = viewport.intersect(&Bounds::from_corners(
            point(viewport.left(), row.hit.visible_top),
            point(viewport.right(), row.hit.visible_bottom),
        ));
        if y >= clip.bottom() || y + height <= clip.top() {
            continue;
        }
        let right_inset = row.block.as_ref().map_or(0., |block| {
            BLOCK_RIGHT_INSET
                + if block.is_first_source_body_line() {
                    SOURCE_COPY_BUTTON_SPACE
                } else {
                    BLOCK_TEXT_RIGHT_PADDING
                }
        });
        let line_end_caret = caret.as_deref_mut().filter(|_| {
            row.active && selection.is_empty() && selection.head() == row.hit.range.end
        });
        let caret_space = line_end_caret.as_ref().map_or(height * 0.53, |c| {
            (height * 0.53).max(c.bounds().size.width)
        });
        let available = viewport.right() - px(right_inset) - x - gap - caret_space;
        if available <= px(0.) {
            continue;
        }
        let label = |s: String| {
            div()
                .h(height)
                .flex()
                .items_center()
                .whitespace_nowrap()
                .font(crate::typography::ui_font(".SystemUIFont"))
                .text_size(font_size)
                .text_color(rgb(theme.foreground_muted))
                .child_text(s)
        };
        let mut pieces = Vec::new();
        if let Some(summary) = summary {
            let close = summary.inline_close.and_then(|suffix| {
                let token = suffix.pair[1];
                let pulse = matched.and_then(|m| m.closing_pulse(suffix.pair));
                // Overscan rows and glyphs outside the fold clip are not visible.
                let still_visible = animating
                    && remaining
                        .binary_search_by_key(&snapshot.line_of_byte(token.start), |r| r.hit.line.0)
                        .ok()
                        .and_then(|i| super::brackets::glyph_cell(&remaining[i].hit, token))
                        .is_some_and(|cell| cell.visible.intersects(&viewport));
                let glyph = closing_punctuation(row, suffix, pulse)?;
                Some(Piece::measure(
                    div().when(still_visible, |s| s.invisible()).child(glyph),
                    window,
                    cx,
                ))
            });
            if close.as_ref().is_some_and(|end| end.width > available) {
                continue;
            }
            let available = available - close.as_ref().map_or(px(0.), |end| end.width + gap);
            for (i, entry) in summary.entries.iter().enumerate() {
                let item = match summary.kind {
                    SummaryKind::Items => item_badge(entry.label.clone().into(), height),
                    SummaryKind::Keys | SummaryKind::Values => label(entry.label.clone()),
                };
                let item = if summary.kind == SummaryKind::Values {
                    item.into_any_element()
                } else {
                    item.id(("json-fold-item", entry.value.start.0 as usize))
                        .debug_selector(move || format!("json-fold-item-{line}-{i}"))
                        .cursor_pointer()
                        .into_any_element()
                };
                let mut piece = Piece::measure(
                    div()
                        .flex()
                        .items_center()
                        .child(item)
                        .when(i + 1 < summary.total, |s| s.child(label(",".into()))),
                    window,
                    cx,
                );
                if summary.kind != SummaryKind::Values {
                    piece.peek = Some(Content::JsonValue(i));
                }
                pieces.push(piece);
            }
            // Reserve the real measured width of the remainder before accepting a prefix.
            loop {
                let remaining = summary.total - pieces.len();
                let tail = (remaining > 0).then(|| {
                    Piece::measure(
                        label(format!(
                            "+{}",
                            summary.kind.count_label(language, remaining)
                        )),
                        window,
                        cx,
                    )
                });
                let width = pieces
                    .iter()
                    .chain(tail.iter())
                    .map(|p| p.width + gap)
                    .fold(px(0.), |a, b| a + b)
                    - gap;
                if width <= available {
                    if remaining == 0
                        && summary.kind == SummaryKind::Values
                        && let Some(index) = gutter_hit
                    {
                        hits.remove(index);
                    }
                    let first_omitted = pieces.len();
                    pieces.extend(tail.map(|mut piece| {
                        piece.peek = Some(Content::JsonRemainder(first_omitted));
                        piece
                    }));
                    break;
                }
                if pieces.pop().is_none() {
                    let mut compact = Piece::measure(label(format!("+{remaining}")), window, cx);
                    if compact.width <= available {
                        compact.peek = Some(Content::JsonRemainder(0));
                        pieces.push(compact);
                    }
                    break;
                }
            }
            if !pieces.is_empty() {
                pieces.extend(close);
            }
        } else {
            let dots = &FOLD_MARKER[..dots.unwrap_or(FOLD_MARKER.len())];
            if !dots.is_empty() {
                let mut piece = Piece::measure(label(dots.to_owned()), window, cx);
                if piece.width <= available {
                    piece.peek = Some(Content::JsonBody);
                    pieces.push(piece);
                }
            }
        }
        if !pieces.is_empty() {
            let anchor_x = x;
            let row_elements =
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    pieces
                        .into_iter()
                        .map(|mut piece| {
                            if let Some(content) = piece.peek
                                && row.folded
                            {
                                let bounds =
                                    Bounds::new(point(x, y), size(piece.width + gap, height))
                                        .intersect(&clip);
                                if !bounds.is_empty() {
                                    hits.push(PeekHit::new(line, content, bounds, anchor_x));
                                }
                            }
                            piece.element.prepaint_at(point(x, y), window, cx);
                            x += piece.width + gap;
                            piece.element
                        })
                        .collect()
                });
            // The virtual annotation precedes the end-of-line insertion point.
            row.hit.fold_summary_width = x - text_end;
            if let Some(caret) = line_end_caret {
                caret.quad.bounds.origin.x = x;
            }
            elements.push(SummaryRow {
                clip,
                elements: row_elements,
            });
        }
    }
    (elements, hits)
}
