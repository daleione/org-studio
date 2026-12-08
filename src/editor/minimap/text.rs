//! Minimap text styles, visibility and glyph rasterization.

mod table;
pub(in crate::editor) use table::RasterTable;

use gpui::{FontWeight, RenderImage};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(in crate::editor) const MAX_RICH_SPANS_PER_ROW: usize = 64;
pub(in crate::editor) const MAX_RICH_SPANS_PER_REQUEST: usize = 4_096;
static RICH_SPAN_DEGRADED_ROWS: AtomicU64 = AtomicU64::new(0);

pub(in crate::editor) struct TextRow {
    pub(in crate::editor) text: String,
    pub(in crate::editor) font_role: crate::typography::FontRole,
    pub(in crate::editor) color: u32,
    pub(in crate::editor) weight: FontWeight,
    pub(in crate::editor) italic: bool,
    pub(in crate::editor) spans: Vec<TextSpan>,
    pub(in crate::editor) indent: f32,
    pub(in crate::editor) block_background: Option<u32>,
    pub(in crate::editor) block_accent: Option<u32>,
    pub(in crate::editor) block_edge: Option<crate::editor::syntax::EditorBlockEdge>,
}

pub(in crate::editor) struct RasterizedRows {
    pub(in crate::editor) image: Arc<RenderImage>,
    pub(in crate::editor) rasterizer_lock_wait: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor) struct TextSpan {
    pub(in crate::editor) bytes: std::ops::Range<usize>,
    pub(in crate::editor) color: Option<cosmic_text::Color>,
    pub(in crate::editor) weight: Option<FontWeight>,
    pub(in crate::editor) italic: bool,
    pub(in crate::editor) underline: bool,
    pub(in crate::editor) strikethrough: bool,
}

#[derive(Debug)]
pub(in crate::editor) struct RichSpanBudget {
    remaining: usize,
    degraded_rows: u64,
}

impl Default for RichSpanBudget {
    fn default() -> Self {
        Self {
            remaining: MAX_RICH_SPANS_PER_REQUEST,
            degraded_rows: 0,
        }
    }
}

impl RichSpanBudget {
    pub(in crate::editor) fn adapt(
        &mut self,
        text: &str,
        mut spans: Vec<crate::editor::syntax::EditorSemanticSpan>,
        theme: &crate::theme::Theme,
    ) -> Vec<TextSpan> {
        // Swatches are editor-only geometry with no minimap representation, so
        // they must not consume the rich-span budget.
        spans.retain(|span| span.swatch.is_none());
        let valid_span = |span: &crate::editor::syntax::EditorSemanticSpan| {
            span.bytes.start < span.bytes.end
                && span.bytes.end <= text.len()
                && text.is_char_boundary(span.bytes.start)
                && text.is_char_boundary(span.bytes.end)
        };
        if !spans.iter().all(valid_span)
            || spans.len() > MAX_RICH_SPANS_PER_ROW
            || spans.len() > self.remaining
        {
            self.degraded_rows += 1;
            RICH_SPAN_DEGRADED_ROWS.fetch_add(1, Ordering::Relaxed);
            // Visibility is part of the content, so style degradation must retain it.
            spans.retain(|span| {
                span.color == Some(crate::editor::syntax::EditorColorToken::Hidden)
                    && valid_span(span)
            });
        }
        self.remaining = self.remaining.saturating_sub(spans.len());
        spans
            .into_iter()
            .map(|span| TextSpan {
                bytes: span.bytes,
                color: span.color.map(|token| {
                    if token == crate::editor::syntax::EditorColorToken::Hidden {
                        cosmic_text::Color::rgba(0, 0, 0, 0)
                    } else {
                        let color = token.resolve(theme);
                        cosmic_text::Color::rgb(
                            (color >> 16) as u8,
                            (color >> 8) as u8,
                            color as u8,
                        )
                    }
                }),
                weight: span.weight,
                italic: span.italic,
                underline: span.underline,
                strikethrough: span.strikethrough,
            })
            .collect()
    }

    pub(in crate::editor) fn degraded_rows(&self) -> u64 {
        self.degraded_rows
    }
}

pub(in crate::editor) fn rich_span_degraded_rows() -> u64 {
    RICH_SPAN_DEGRADED_ROWS.load(Ordering::Relaxed)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::editor) fn rasterize_text_rows(
    rows: &[TextRow],
    tables: impl IntoIterator<Item = RasterTable>,
    logical_width: usize,
    scale_factor: f32,
    density: crate::minimap::Density,
    line_height: f32,
    epoch: &AtomicU64,
    expected_epoch: u64,
) -> Option<RasterizedRows> {
    use cosmic_text::{Attrs, Buffer, Color, Metrics, Shaping, Wrap};

    let scale_factor = scale_factor.max(1.0);
    let physical_line_height = line_height * scale_factor;
    let logical_width = logical_width.max(1);
    let width = (logical_width as f32 * scale_factor).ceil().max(1.0) as u32;
    let height = (rows.len().max(1) as f32 * physical_line_height)
        .ceil()
        .max(1.0) as u32;
    let lock_started = Instant::now();
    let lock_wait_span = tracing::info_span!("minimap_rasterizer_lock_wait").entered();
    let mut rasterizer = crate::minimap::text_rasterizer()
        .lock()
        .expect("minimap rasterizer poisoned");
    let rasterizer_lock_wait = lock_started.elapsed();
    drop(lock_wait_span);
    if epoch.load(Ordering::Acquire) != expected_epoch {
        return None;
    }
    let (font_system, swash_cache) = &mut *rasterizer;
    let attrs = Attrs::new().family(crate::typography::cosmic_family(
        &crate::typography::fonts().editor_family,
    ));
    let table_attrs = Attrs::new().family(crate::typography::cosmic_family(
        &crate::typography::fonts().table_family,
    ));
    let mut buffer = Buffer::new(
        font_system,
        Metrics::new(density.font_px() * scale_factor, physical_line_height),
    );
    buffer.set_wrap(Wrap::None);
    buffer.set_size(Some(width as f32), Some(physical_line_height));
    let mut canvas = RasterCanvas {
        image: RgbaImage::new(width, height),
        buffer,
        font_system,
        swash_cache,
        line_height: physical_line_height,
        font_size: density.font_px() * scale_factor,
        scale_factor,
    };
    for (row, source) in rows.iter().enumerate() {
        if row.is_multiple_of(32) && epoch.load(Ordering::Relaxed) != expected_epoch {
            return None;
        }
        let origin_y = (row as f32 * physical_line_height).round() as i32;
        if let Some(background) = source.block_background {
            canvas.fill(
                1,
                origin_y,
                width.saturating_sub(2),
                physical_line_height.ceil() as u32,
                Color::rgba(
                    (background >> 16) as u8,
                    (background >> 8) as u8,
                    background as u8,
                    0x24,
                ),
            );
        }
        if let Some(accent) = source.block_accent {
            let accent = Color::rgba(
                (accent >> 16) as u8,
                (accent >> 8) as u8,
                accent as u8,
                0xb8,
            );
            canvas.fill(
                1,
                origin_y,
                (1.0 * scale_factor).ceil() as u32,
                physical_line_height.ceil() as u32,
                accent,
            );
            if matches!(
                source.block_edge,
                Some(
                    crate::editor::syntax::EditorBlockEdge::Open
                        | crate::editor::syntax::EditorBlockEdge::Close
                )
            ) {
                canvas.fill(
                    1,
                    if source.block_edge == Some(crate::editor::syntax::EditorBlockEdge::Close) {
                        origin_y + physical_line_height.ceil() as i32 - 1
                    } else {
                        origin_y
                    },
                    width.saturating_sub(2),
                    1,
                    accent,
                );
            }
        }
        if source.text.is_empty() {
            continue;
        }
        let attrs = if matches!(source.font_role, crate::typography::FontRole::Table) {
            &table_attrs
        } else {
            &attrs
        };
        let base_attrs =
            attrs
                .clone()
                .weight(cosmic_weight(source.weight))
                .style(if source.italic {
                    cosmic_text::Style::Italic
                } else {
                    cosmic_text::Style::Normal
                });
        let base = Color::rgb(
            (source.color >> 16) as u8,
            (source.color >> 8) as u8,
            source.color as u8,
        );
        let origin_x = (source.indent * scale_factor).round() as i32;
        if source.spans.is_empty() && source.font_role.cjk_family().is_none() {
            canvas
                .buffer
                .set_text(&source.text, &base_attrs, Shaping::Advanced, None);
        } else {
            canvas.buffer.set_rich_text(
                rich_text_segments(
                    &source.text,
                    &source.spans,
                    &base_attrs,
                    source.font_role.cjk_family(),
                ),
                &base_attrs,
                Shaping::Advanced,
                None,
            );
        }
        canvas.draw_buffer(origin_x, origin_y, base);
    }
    for table in tables {
        if epoch.load(Ordering::Relaxed) != expected_epoch {
            return None;
        }
        table.paint(&mut canvas);
    }
    Some(RasterizedRows {
        image: Arc::new(RenderImage::new(SmallVec::from_elem(
            Frame::new(canvas.image),
            1,
        ))),
        rasterizer_lock_wait,
    })
}

struct RasterCanvas<'a> {
    image: RgbaImage,
    buffer: cosmic_text::Buffer,
    font_system: &'a mut cosmic_text::FontSystem,
    swash_cache: &'a mut cosmic_text::SwashCache,
    line_height: f32,
    font_size: f32,
    scale_factor: f32,
}

impl RasterCanvas<'_> {
    fn fill(&mut self, x: i32, y: i32, width: u32, height: u32, color: cosmic_text::Color) {
        let (image_width, image_height) = self.image.dimensions();
        crate::minimap::paint_text_pixels(
            self.image.as_mut(),
            image_width as usize,
            image_height as usize,
            x,
            y,
            width,
            height,
            color,
        );
    }

    fn draw_buffer(&mut self, origin_x: i32, origin_y: i32, color: cosmic_text::Color) {
        let (width, height) = self.image.dimensions();
        self.buffer.shape_until_scroll(self.font_system, false);
        self.buffer.draw(
            self.font_system,
            self.swash_cache,
            color,
            |x, y, w, h, color| {
                crate::minimap::paint_text_pixels(
                    self.image.as_mut(),
                    width as usize,
                    height as usize,
                    x + origin_x,
                    y + origin_y,
                    w,
                    h,
                    color,
                );
            },
        );
    }
}

fn cosmic_weight(weight: FontWeight) -> cosmic_text::Weight {
    cosmic_text::Weight(weight.0 as u16)
}

fn rich_text_segments<'a>(
    text: &'a str,
    spans: &[TextSpan],
    base: &cosmic_text::Attrs<'static>,
    chinese_family: Option<&'static str>,
) -> Vec<(&'a str, cosmic_text::Attrs<'static>)> {
    use cosmic_text::{Style, UnderlineStyle};

    let chinese = if chinese_family.is_some() {
        crate::typography::cjk_ranges(text)
    } else {
        Vec::new()
    };
    let mut boundaries = vec![0, text.len()];
    for span in spans {
        boundaries.extend([span.bytes.start, span.bytes.end]);
    }
    for range in &chinese {
        boundaries.extend([range.start, range.end]);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    boundaries
        .windows(2)
        .filter_map(|boundary| {
            let range = boundary[0]..boundary[1];
            if range.is_empty() {
                return None;
            }
            let mut attrs = base.clone();
            if let Some(family) = chinese_family
                && chinese.iter().any(|r| r.contains(&range.start))
            {
                attrs = attrs.family(crate::typography::cosmic_family(family));
            }
            for span in spans
                .iter()
                .filter(|span| span.bytes.start <= range.start && range.start < span.bytes.end)
            {
                if let Some(color) = span.color {
                    attrs = attrs.color(color);
                }
                if let Some(weight) = span.weight {
                    attrs = attrs.weight(cosmic_weight(weight));
                }
                if span.italic {
                    attrs = attrs.style(Style::Italic);
                }
                if span.underline {
                    attrs = attrs.underline(UnderlineStyle::Single);
                }
                if span.strikethrough {
                    attrs = attrs.strikethrough();
                }
            }
            Some((&text[range], attrs))
        })
        .collect()
}

#[cfg(test)]
mod tests;
