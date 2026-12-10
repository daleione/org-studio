//! The list reads from the same immutable snapshot and syntax service as the editor.
//! Its scroll positions belong to this one hover target.
use super::*;
use crate::document::{DocumentFormat, TextProjection};
use crate::editor::table_layout::ReadOnlyTableShaper;
use crate::org_semantic::display::OrgDisplayOptions;
use crate::preview::{PreviewStyleId, preview_style, styled_document_inline};
use crate::settings::EditorTableStyle;
use gpui::{AnyElement, AvailableSpace, ListAlignment, ListState, ScrollHandle, Size, list, size};
use std::{cell::Cell, sync::Mutex};

#[derive(Default)]
pub(super) struct PeekTableSettings {
    pub(super) style: EditorTableStyle,
    pub(super) display: OrgDisplayOptions,
    pub(super) reveals: Vec<ByteRange>,
    pub(super) resized: table_resize::ResizedTableLayouts,
}

pub(super) struct FoldReader {
    snapshot: DocumentSnapshot,
    path: PathBuf,
    syntax: Arc<syntax::EditorSyntaxService>,
    range: ByteRange,
    first: u64,
    pub(super) count: usize,
    indent_columns: usize,
    pub(super) vertical: ListState,
    pub(super) horizontal: ScrollHandle,
    tables: Mutex<TableGeometryCache>,
    table_settings: PeekTableSettings,
    width_hint: Cell<Option<(Pixels, Pixels)>>,
    hinted_width: Cell<Pixels>,
    widest: Cell<Pixels>,
    measured: Cell<Option<(Pixels, Pixels, Size<Pixels>)>>,
}

impl FoldReader {
    pub(super) fn new(
        snapshot: DocumentSnapshot,
        range: ByteRange,
        path: PathBuf,
        syntax: Arc<syntax::EditorSyntaxService>,
        table_settings: PeekTableSettings,
    ) -> Option<Self> {
        if range.is_empty() {
            return None;
        }
        let original_first = snapshot.line_of_byte(range.start);
        let mut lines = original_first..snapshot.line_of_byte(ByteOffset(range.end.0 - 1)) + 1;
        let nonblank = |n: &u64| {
            let line = snapshot.line_content_range(LineIndex(*n)).unwrap();
            snapshot
                .bytes_in(ByteRange {
                    start: range.start.max(line.start),
                    end: range.end.min(line.end),
                })
                .any(|b| !b.is_ascii_whitespace())
        };
        let first = lines.find(nonblank)?;
        let last = lines.rfind(nonblank).unwrap_or(first);
        let count = (last - first + 1) as usize;
        // A selected JSON value can start after its key. Strip just the common
        // enclosing indentation from subsequent rows, leaving internal nesting intact.
        let indent_columns = layout_map::indentation_columns(
            snapshot.bytes_in(ByteRange {
                start: snapshot
                    .line_content_range(LineIndex(original_first))
                    .ok()?
                    .start,
                end: range.start,
            }),
        );
        Some(Self {
            snapshot,
            path,
            syntax,
            range,
            first,
            count,
            indent_columns,
            vertical: ListState::new(count, ListAlignment::Top, px(40.)),
            horizontal: ScrollHandle::new(),
            tables: Default::default(),
            table_settings,
            width_hint: Cell::default(),
            hinted_width: Cell::default(),
            widest: Cell::new(px(0.)),
            measured: Cell::default(),
        })
    }

    pub(super) fn row_projection(&self, index: usize) -> (ByteOffset, TextProjection) {
        let line = self
            .snapshot
            .line_content_range(LineIndex(self.first + index as u64))
            .unwrap();
        let range = ByteRange {
            start: line.start.max(self.range.start),
            end: line.end.min(self.range.end),
        };
        let mut display = layout_map::expand_tabs(self.snapshot.copy_range(range));
        if range.start == line.start && self.indent_columns != 0 {
            let skip = display
                .text
                .bytes()
                .take(self.indent_columns)
                .take_while(|b| *b == b' ')
                .count();
            if skip != 0 {
                display = display.replace([(0..skip, String::new())]);
            }
        }
        (range.start, display)
    }

    fn table_shaper<'a>(
        &'a self,
        font_size: Pixels,
        window: &'a Window,
    ) -> ReadOnlyTableShaper<'a> {
        ReadOnlyTableShaper {
            preferred_widths_em: None,
            path: &self.path,
            snapshot: &self.snapshot,
            text_system: window.text_system(),
            theme: current_theme(),
            style: self.table_settings.style,
            font_size: font_size.into(),
            display_options: self.table_settings.display,
            reveals: &self.table_settings.reveals,
            resized: &self.table_settings.resized,
        }
    }

    pub(super) fn preferred_card_width(
        &self,
        font_size: Pixels,
        inset: Pixels,
        available: Pixels,
        window: &Window,
    ) -> Pixels {
        if available <= px(760.) {
            return available;
        }
        if let Some((font, width)) = self.width_hint.get()
            && font == font_size
        {
            return available.min(width);
        }
        let indices =
            (self.first..self.first + self.count.min(VISIBLE_LINES) as u64).collect::<Vec<_>>();
        let styles = syntax::SparseEditorStyleSnapshot::query_lines(
            &self.path,
            &self.snapshot,
            &indices,
            &self.syntax,
        );
        let mut width = px(760.);
        let shaper = self.table_shaper(font_size, window);
        let mut covered_until = ByteOffset(0);
        for n in indices {
            if let Some(style) = styles.snapshot.line(n).filter(|s| {
                s.id == syntax::EditorStyleId::Table && s.source_range.start >= covered_until
            }) && let Some((columns, metrics)) = shaper.measure(
                &mut self.tables.lock().expect("table geometry cache poisoned"),
                LineIndex(n),
                style,
            ) {
                covered_until = columns.source_range.end;
                width = width.max(
                    metrics.natural_widths.iter().copied().sum::<Pixels>()
                        + metrics.pipe_width * (metrics.natural_widths.len() + 1)
                        + inset,
                );
                if width >= px(960.) {
                    break;
                }
            }
        }
        width = width.min(px(960.));
        self.width_hint.set(Some((font_size, width)));
        available.min(width)
    }

    fn shape_table_row(
        &self,
        index: usize,
        style: &syntax::EditorLineStyle,
        font_size: Pixels,
        available: Pixels,
        window: &Window,
    ) -> Option<(Arc<TableVisualLayout>, syntax::BlockMetrics)> {
        let line = LineIndex(self.first + index as u64);
        let range = self.snapshot.line_content_range(line).ok()?;
        let source = layout_map::VisibleSourceLine {
            source_range: range,
            visible_range: range,
            display: layout_map::expand_tabs(self.snapshot.copy_range(range)),
        };
        let mut metrics = style
            .metrics
            .scaled(f32::from(font_size) / crate::typography::ContentFontSize::DEFAULT as f32);
        let table = self.table_shaper(font_size, window).shape(
            self.tables.lock().expect("table geometry cache poisoned"),
            |measured| {
                // Keep a few glyphs readable in every column of a very wide table.
                // The reader's horizontal scroller handles the remaining width.
                let min_width = measured.pipe_width * (measured.natural_widths.len() + 1)
                    + measured
                        .natural_widths
                        .iter()
                        .map(|w| (*w).min(measured.space_width * 4.))
                        .sum::<Pixels>();
                Some(available.max(min_width))
            },
            line,
            &source,
            style,
            &mut metrics,
        )?;
        Some((table, metrics))
    }

    fn row(
        &self,
        index: usize,
        font_size: Pixels,
        available_width: Pixels,
        window: &Window,
    ) -> (gpui::Div, bool) {
        let n = self.first + index as u64;
        let styles = syntax::SparseEditorStyleSnapshot::query_lines(
            &self.path,
            &self.snapshot,
            &[n],
            &self.syntax,
        );
        let style = styles.snapshot.line(n);
        if let Some(style) = style.filter(|s| s.id == syntax::EditorStyleId::Table)
            && let Some((table, metrics)) =
                self.shape_table_row(index, style, font_size, available_width, window)
        {
            return (element::read_only_table_row(table, metrics), true);
        }
        let (start, projection) = self.row_projection(index);
        let verbatim = style.is_some_and(|s| {
            s.code_language.is_some()
                || s.id == syntax::EditorStyleId::CodeBoundary
                || s.id == syntax::EditorStyleId::Code
                    && !matches!(
                        s.block.as_ref().map(|b| &b.kind),
                        Some(
                            syntax::EditorBlockKind::Quote
                                | syntax::EditorBlockKind::Verse
                                | syntax::EditorBlockKind::Center
                                | syntax::EditorBlockKind::Special(_)
                        )
                    )
        });
        let theme = current_theme();
        let height = font_size * 1.5;
        let base = div()
            .text_size(font_size)
            .line_height(height)
            .min_h(height)
            .text_color(rgb(theme.foreground));
        if verbatim && let Some(style) = style {
            let spans = self
                .syntax
                .row_highlighter(&self.path, &self.snapshot)
                .display_spans(style, &projection, start, false);
            let mut base_run = gpui::TextStyle::default().to_run(projection.text.len());
            base_run.font = crate::typography::editor_font();
            base_run.color = rgb(theme.foreground).into();
            let runs = syntax::runs_from_spans(&spans, base_run, style, None, theme);
            let runs = crate::typography::cjk_runs(&projection.text, runs, style.id.font_role());
            let row = base
                .whitespace_nowrap()
                .child(gpui::StyledText::new(projection.text).with_runs(runs));
            return (row, true);
        }
        let typography = preview_style(PreviewStyleId::Base).typography;
        let heading = style.filter(|s| matches!(s.id, syntax::EditorStyleId::Heading(_)));
        let parsed = match DocumentFormat::from_path(&self.path) {
            DocumentFormat::Markdown => self.snapshot.markdown_index().inline_for_row(
                start,
                &projection,
                &self.table_settings.reveals,
            ),
            DocumentFormat::Org => {
                let text = &projection.text;
                let body = heading.map_or(text.as_str(), |h| {
                    text[h.inline_start(&self.path, text)..].trim_start()
                });
                crate::org_syntax::inline::parse(body)
            }
        };
        let row = base
            .font(crate::typography::font_with_fallbacks(
                typography.body_family,
                typography.body_fallbacks,
            ))
            .when_some(style.and_then(|s| s.id.base_color(theme)), |r, color| {
                r.text_color(rgb(color))
            })
            .when(heading.is_some(), |r| {
                r.font_weight(gpui::FontWeight::SEMIBOLD)
            })
            .child(styled_document_inline(parsed));
        (row, false)
    }

    pub(super) fn size(
        &self,
        max_width: Pixels,
        max_height: Pixels,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Size<Pixels> {
        if let Some((w, font, natural)) = self.measured.get()
            && w == max_width
            && font == font_size
        {
            return size(natural.width, natural.height.min(max_height));
        }
        self.widest.set(px(0.));
        if self.count > VISIBLE_LINES {
            self.measured
                .set(Some((max_width, font_size, size(max_width, px(f32::MAX)))));
            return size(max_width, max_height);
        }
        let mut width = px(1.);
        let mut height = px(0.);
        for i in 0..self.count {
            let (row, fixed_width) = self.row(i, font_size, max_width, window);
            let mut row = row.into_any_element();
            let natural = row.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            width = width.max(natural.width);
            if fixed_width {
                self.widest.set(self.widest.get().max(natural.width));
            }
            height += if !fixed_width && natural.width > max_width {
                row.layout_as_root(
                    size(
                        AvailableSpace::Definite(max_width),
                        AvailableSpace::MaxContent,
                    ),
                    window,
                    cx,
                )
                .height
            } else {
                natural.height
            };
        }
        let natural = size(width.ceil().min(max_width), height.ceil());
        self.measured.set(Some((max_width, font_size, natural)));
        size(natural.width, natural.height.min(max_height))
    }

    pub(super) fn view(self: &Rc<Self>, viewport: Size<Pixels>, font_size: Pixels) -> AnyElement {
        let reader = self.clone();
        let list_width = self.widest.get().max(viewport.width);
        let list = list(self.vertical.clone(), move |i, window, cx| {
            let (row, fixed_width) = reader.row(i, font_size, viewport.width, window);
            if !fixed_width {
                return row.w(viewport.width).into_any_element();
            }
            let mut element = row.into_any_element();
            let natural = element.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            if natural.width > reader.widest.get() {
                reader.widest.set(natural.width);
                window.refresh();
            }
            element
        })
        .w(list_width)
        .h(viewport.height);
        let reader = self.clone();
        let state = self.vertical.clone();
        let indicator = gpui::canvas(
            move |_, window, _| {
                // GPUI invalidates its size estimates on width changes. Seed off-screen
                // rows after the list's layout so a fast swipe can traverse a large fold.
                let width = reader.vertical.viewport_bounds().size.width;
                if reader.hinted_width.replace(width) != width && reader.count > VISIBLE_LINES {
                    reader
                        .vertical
                        .clone()
                        .with_uniform_item_height(font_size * 1.5);
                    window.refresh();
                }
            },
            move |track, _, window, _| {
                let travel = state.max_offset_for_scrollbar().y;
                if travel <= px(0.) {
                    return;
                }
                let ratio = (-state.scroll_px_offset_for_scrollbar().y / travel).clamp(0., 1.);
                let page = state.viewport_bounds().size.height;
                let height = (track.size.height * (page / (page + travel)))
                    .max(px(8.))
                    .min(track.size.height);
                let y = track.top() + (track.size.height - height) * ratio;
                window.paint_quad(
                    gpui::fill(
                        Bounds::new(gpui::point(track.left(), y), size(track.size.width, height)),
                        rgb(current_theme().foreground_muted).opacity(0.45),
                    )
                    .corner_radii(px(1.5)),
                );
            },
        )
        .absolute()
        .right(px(-9.))
        .top_0()
        .w(px(3.))
        .h(viewport.height);
        div()
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .child(
                div()
                    .id("fold-reader-scroll")
                    .w(viewport.width)
                    .h(viewport.height)
                    .overflow_hidden()
                    .when(list_width > viewport.width, |s| {
                        s.overflow_x_scroll().track_scroll(&self.horizontal)
                    })
                    .child(list),
            )
            .child(indicator)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
