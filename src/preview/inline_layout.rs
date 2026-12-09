use std::ops::Range;

use gpui::{TextRun, WindowTextSystem};

use super::{InlineSpan, PreviewStyle};

pub(crate) use crate::document_preview::inline::{
    InlineLayout, InlineTextMetrics, shape_inline_objects,
};
pub(crate) fn needs_sized_inline(spans: &[InlineSpan], style: PreviewStyle) -> bool {
    spans
        .iter()
        .any(|span| span.kind == super::InlineKind::Latex)
        || (style.typography.inline_code_size.is_some() && spans.iter().any(|span| span.is_code()))
}

/// Turn shaped byte boundaries into contiguous UTF-8 ranges, including an empty text row.
pub(in crate::preview) fn wrapped_ranges(text: &str, mut starts: Vec<usize>) -> Vec<Range<usize>> {
    starts.extend([0, text.len()]);
    starts.retain(|&index| text.is_char_boundary(index));
    starts.sort_unstable();
    starts.dedup();
    let mut ranges = starts
        .windows(2)
        .map(|pair| pair[0]..pair[1])
        .collect::<Vec<_>>();
    if ranges.is_empty() {
        ranges.push(0..text.len());
    }
    ranges
}

pub(crate) fn shape_inline(
    text: &str,
    runs: &[TextRun],
    spans: &[InlineSpan],
    math: &super::math::MathRow,
    metrics: InlineTextMetrics,
    text_system: &WindowTextSystem,
) -> InlineLayout {
    let _span = tracing::info_span!("reading.inline_layout").entered();
    let objects = math.objects(crate::math::MathStyle::new(
        metrics.font_size,
        metrics.foreground,
    ));
    shape_inline_objects(text, runs, spans, &objects, metrics, text_system)
}
