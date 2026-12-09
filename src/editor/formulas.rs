//! Retain renderer requests only for formulas intersecting the editor viewport.
use std::collections::{HashMap, HashSet};

use super::SemanticEditor;
use crate::{
    document::{ByteRange, DocumentFormat, DocumentSnapshot, LineIndex, TextSnapshot},
    document_preview::inline::{InlineLayout, InlineTextMetrics, shape_inline_objects},
    math::{FormulaObject, MathDemand, MathKey, MathService, MathStyle},
    org_syntax::math::Formula,
};
use gpui::{App, Bounds, Entity, Pixels, TextRun, WindowTextSystem};

#[derive(Default)]
pub(super) struct VisibleFormulas {
    demands: HashMap<MathKey, MathDemand>,
    subscription: Option<gpui::Subscription>,
}

pub(super) fn key(formula: &Formula) -> MathKey {
    MathKey {
        formula: formula.clone(),
        style: MathStyle::new(
            crate::typography::fonts().settings.editor_font_size as f32,
            crate::theme::current_theme().foreground,
        ),
    }
}

pub(super) fn prepare(
    host: &Entity<SemanticEditor>,
    snapshot: &DocumentSnapshot,
    bounds: Bounds<Pixels>,
    cx: &mut App,
) {
    let editor = host.read(cx);
    if DocumentFormat::detect(editor.session.read(cx).syntax_path())
        != Some(DocumentFormat::Markdown)
    {
        return;
    }
    let visible = editor.animated_visible_line_range(
        snapshot,
        editor.scroll_y,
        f32::from(bounds.size.height),
    );
    let range = ByteRange {
        start: snapshot
            .line_content_range(LineIndex(visible.start))
            .map_or(crate::document::ByteOffset(0), |r| r.start),
        end: snapshot
            .line_content_range(LineIndex(visible.end))
            .map_or(crate::document::ByteOffset(snapshot.len_bytes()), |r| {
                r.start
            }),
    };
    let wanted = snapshot
        .markdown_index()
        .formulas(range)
        .filter(|(r, _)| {
            !editor
                .source_reveals()
                .any(|reveal| reveal.start < r.end && r.start < reveal.end)
        })
        .map(|(_, f)| key(f))
        .collect::<HashSet<_>>();
    if wanted.len() == editor.formulas.demands.len()
        && wanted
            .iter()
            .all(|k| editor.formulas.demands.contains_key(k))
    {
        return;
    }
    host.update(cx, |editor, cx| {
        if !wanted.is_empty() && editor.formulas.subscription.is_none() {
            let service = MathService::shared(cx);
            editor.formulas.subscription = Some(cx.observe(&service, |e, _, cx| {
                e.table_geometry_cache.borrow_mut().invalidate_metrics();
                e.minimap.cancel_layout_preparation();
                e.layout_reflow_pending = true;
                e.minimap.invalidate_raster();
                cx.notify();
            }));
        }
        editor.formulas.demands.retain(|k, _| wanted.contains(k));
        for key in wanted {
            editor
                .formulas
                .demands
                .entry(key.clone())
                .or_insert_with(|| {
                    let demand = MathDemand::default();
                    demand.request(key, cx);
                    demand
                });
        }
    });
}

pub(super) fn shape(
    text: &str,
    runs: &[TextRun],
    objects: &[FormulaObject],
    size: f32,
    line_height: f32,
    wrap: Option<Pixels>,
    system: &WindowTextSystem,
) -> InlineLayout {
    shape_inline_objects(
        text,
        runs,
        &[],
        objects,
        InlineTextMetrics {
            font_size: size,
            code_font_size: size,
            line_height,
            wrap_width: wrap.map_or(f32::MAX, f32::from),
            foreground: crate::theme::current_theme().foreground,
        },
        system,
    )
}

pub(super) fn in_cell(
    objects: &[FormulaObject],
    range: std::ops::Range<usize>,
) -> Vec<FormulaObject> {
    objects
        .iter()
        .filter(|o| range.start <= o.range.start && o.range.end <= range.end)
        .map(|o| FormulaObject {
            range: o.range.start - range.start..o.range.end - range.start,
            ..o.clone()
        })
        .collect()
}
