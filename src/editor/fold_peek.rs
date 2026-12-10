//! A folded marker owns a scrollable, read-only view from the current snapshot.
//! Hit regions come from the same frame that measured the marker or JSON summary.
use super::*;
use std::rc::Rc;
mod reader;
use reader::FoldReader;

const VISIBLE_LINES: usize = 14;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Content {
    Body,
    JsonBody,
    JsonValue(usize),
    JsonRemainder(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PeekHit {
    line: u64,
    content: Content,
    bounds: Bounds<Pixels>,
    anchor_x: Pixels,
}

impl PeekHit {
    pub(super) fn new(
        line: u64,
        content: Content,
        bounds: Bounds<Pixels>,
        anchor_x: Pixels,
    ) -> Self {
        Self {
            line,
            content,
            bounds,
            anchor_x,
        }
    }
}

#[derive(Default)]
pub(super) struct FoldPeek {
    hits: Vec<PeekHit>,
    hover: Option<PeekHit>,
    timer: Option<Task<()>>,
    reader: Option<Rc<FoldReader>>,
}

impl FoldPeek {
    fn hit_at(&self, position: Point<Pixels>) -> Option<PeekHit> {
        self.hits
            .iter()
            .copied()
            .find(|hit| hit.bounds.contains(&position))
    }
}

impl SemanticEditor {
    pub(super) fn publish_fold_peek_hits(&mut self, hits: Vec<PeekHit>, cx: &mut Context<Self>) {
        if self.fold_peek.hover.is_some_and(|hit| !hits.contains(&hit)) {
            self.dismiss_fold_peek(cx);
        }
        self.fold_peek.hits = hits;
    }

    pub(super) fn dismiss_fold_peek(&mut self, cx: &mut Context<Self>) -> bool {
        self.fold_peek.timer = None;
        self.fold_peek.hover = None;
        let visible = self.fold_peek.reader.take().is_some();
        if visible {
            cx.notify();
        }
        visible
    }

    pub(super) fn activate_fold_peek(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(hit) = self
            .fold_peek
            .hit_at(position)
            .filter(|hit| self.has_fold_marker(hit.line))
        else {
            return false;
        };
        if let Content::JsonValue(index) = hit.content {
            self.select_json_item(hit.line, index, window, cx);
        } else {
            self.expand_fold_at(hit.line, window, cx);
        }
        true
    }

    pub(super) fn hover_fold_peek(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let hit = self
            .fold_peek
            .hit_at(event.position)
            .filter(|_| !event.dragging() && self.fold_animation.is_none());
        if hit == self.fold_peek.hover {
            return;
        }
        // Separate hit boxes may represent one target (e.g. a wrapped ellipsis).
        if let (Some(previous), Some(next)) = (self.fold_peek.hover, hit)
            && previous.line == next.line
            && previous.content == next.content
        {
            self.fold_peek.hover = Some(next);
            if self.fold_peek.reader.is_some() {
                cx.notify();
            }
            return;
        }
        let was_open = self.dismiss_fold_peek(cx);
        let Some(hit) = hit else {
            return;
        };
        self.fold_peek.hover = Some(hit);
        if was_open {
            self.show_fold_peek(hit, cx);
        } else {
            let executor = cx.background_executor().clone();
            self.fold_peek.timer = Some(cx.spawn(async move |editor, cx| {
                executor.timer(Duration::from_millis(220)).await;
                let _ = editor.update(cx, |editor, cx| {
                    if let Some(current) = editor.fold_peek.hover {
                        editor.show_fold_peek(current, cx);
                    }
                });
            }));
        }
    }

    fn show_fold_peek(&mut self, hit: PeekHit, cx: &mut Context<Self>) {
        let snapshot = self.snapshot(cx);
        self.fold_peek.reader = self.peek_source(hit, &snapshot, cx).and_then(|range| {
            let path = self.session.read(cx).syntax_path();
            let table_settings = reader::PeekTableSettings {
                style: self.table_style,
                display: self.display_options(path, &snapshot),
                reveals: self.source_reveals().collect(),
                resized: self.table_resize.layouts.clone(),
            };
            FoldReader::new(
                snapshot,
                range,
                path.to_owned(),
                self.syntax_service.clone(),
                table_settings,
            )
            .map(Rc::new)
        });
        cx.notify();
    }

    fn peek_source(
        &self,
        hit: PeekHit,
        snapshot: &DocumentSnapshot,
        cx: &App,
    ) -> Option<ByteRange> {
        let hidden = self.display_map.folds().hidden_range_at(hit.line + 1)?;
        match hit.content {
            Content::Body => syntax::peek_body(
                snapshot,
                self.session.read(cx).syntax_path(),
                hit.line,
                hidden.clone(),
            ),
            Content::JsonValue(index) => {
                Some(self.folds.json_summary(hit.line)?.entries.get(index)?.value)
            }
            Content::JsonBody => self.folds.json_peek_range(hit.line, None),
            Content::JsonRemainder(index) => self.folds.json_peek_range(hit.line, Some(index)),
        }
    }

    pub(super) fn fold_peek_overlay(
        &self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<gpui::AnyElement> {
        let hit = self.fold_peek.hover?;
        let reader = self.fold_peek.reader.as_ref()?;
        let viewport = self.viewport?;
        let theme = current_theme();
        let font_size = px((self.font_size_px() - 1.5).clamp(12., 16.5));
        let line_height = font_size * 1.5;
        let margin = px(6.);
        let gap = px(4.);
        let inset = gpui::size(px(30.), px(22.));
        let max_width = reader.preferred_card_width(
            font_size,
            inset.width,
            viewport.size.width - margin * 2.,
            window,
        );
        let max_height =
            (viewport.size.height * 0.5).min(line_height * VISIBLE_LINES + inset.height);
        let below_space = viewport.bottom() - hit.bounds.bottom() - gap - margin;
        let above_space = hit.bounds.top() - viewport.top() - gap - margin;
        let below = below_space >= max_height || below_space >= above_space;
        let available = max_height.min(if below { below_space } else { above_space });
        if available < inset.height + line_height || max_width <= inset.width {
            return None;
        }
        let body_height = line_height * ((available - inset.height) / line_height).floor();
        let mut size = reader.size(max_width - inset.width, body_height, font_size, window, cx);
        // Cover the whole group of labels so every item has a direct path into the card.
        let labels = self
            .fold_peek
            .hits
            .iter()
            .filter(|h| h.line == hit.line && h.anchor_x == hit.anchor_x)
            .map(|h| h.bounds.right() - hit.anchor_x)
            .fold(px(0.), Pixels::max);
        size.width = size
            .width
            .max(labels - inset.width)
            .min(max_width - inset.width);
        let height = size.height + inset.height;
        let y = if below {
            hit.bounds.bottom()
        } else {
            hit.bounds.top() - height - gap
        };
        // The shared row anchor stays reachable even for a marker at the pane's right edge.
        let x = hit
            .anchor_x
            .min(viewport.right() - margin - size.width - inset.width)
            .max(viewport.left() + margin);
        let card = div()
            .id("editor-fold-peek")
            .debug_selector(|| "editor-fold-peek".into())
            .w(size.width + inset.width)
            .h(height)
            .px(px(14.))
            .py(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(theme.floating_border))
            .bg(rgb(theme.editor_background))
            .shadow_md()
            .overflow_hidden()
            .child(reader.view(size, font_size));
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(x, y))
                    .snap_to_window_with_margin(margin)
                    .child(
                        div()
                            .id("fold-peek-bridge")
                            .when(below, |s| s.pt(gap))
                            .when(!below, |s| s.pb(gap))
                            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                            .on_mouse_move(|_, _, cx| cx.stop_propagation())
                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .child(card),
                    ),
            )
            .with_priority(11)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
