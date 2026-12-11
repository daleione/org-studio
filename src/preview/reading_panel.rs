use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui::{Context, EventEmitter, ListOffset, ListState, ScrollHandle, Window, px};

use super::{
    BlockId, CopyFeedbackState, DerivedEvent, DocumentFormat, FoldMeasurement, FoldTransition,
    FoldTransitionInput, FoldTransitionPlan, GlobalVisibility, ListAlignment, LocalCycleProjection,
    LocalVisibility, PendingPreviewAction, PreviewActionVisualState, PreviewSnapshot,
    accept_generation, changed_range, cycle_markdown_subtree_visibility,
    cycle_org_subtree_visibility, global_markdown_visibility, global_org_visibility, minimap,
    should_eagerly_measure_rows, visible_markdown_row_indices, visible_row_indices,
};

pub(super) mod math;
pub(super) mod plot;

type SearchFoldOrigin = (Arc<Vec<usize>>, Arc<HashSet<BlockId>>);

/// Owns all state whose lifetime and invalidation are local to one rendered document.
///
/// The workspace routes commands and owns window-level settings; this entity owns the immutable
/// derived snapshot plus the virtual-list, fold and minimap presentation state for that snapshot.
pub(crate) struct ReadingPreviewPanel {
    math: math::MathViewport,
    plots: Option<crate::plot::PlotHost>,
    plot_source: Option<Arc<PreviewSnapshot>>,
    plot_style: super::PreviewStyleId,
    plot_signature: Option<(crate::document::Revision, bool, Vec<crate::plot::PlotId>)>,
    plot_rows: Vec<(usize, crate::plot::PlotId)>,
    plot_visible: Arc<HashSet<crate::plot::PlotId>>,
    plot_display_revision: u64,
    plot_resize: Option<super::plot::PlotResizeSession>,
    search_ranges: Arc<[crate::document::ByteRange]>,
    search_current: Option<crate::document::ByteRange>,
    search_origin: Option<SearchFoldOrigin>,
    document: Arc<PreviewSnapshot>,
    pending_viewport_deltas: Vec<crate::document::RevisionDelta>,
    list_state: ListState,
    fold_markers: Arc<HashSet<BlockId>>,
    visible_rows: Arc<Vec<usize>>,
    minimap_state: Arc<minimap::MinimapState>,
    block_scroll_handles: Arc<HashMap<BlockId, ScrollHandle>>,
    global_visibility: GlobalVisibility,
    global_cycle_contiguous: bool,
    local_cycle_continuation: Option<(BlockId, LocalVisibility)>,
    fold_animation_revision: u64,
    fold_animation: Option<FoldTransition>,
    geometry_revision: u64,
    content_font_size: crate::typography::ContentFontSize,
    viewport_revision_key: Option<(u32, u32)>,
    minimap_pending_seek: Option<(u64, ListOffset)>,
    minimap_seek_scheduled: bool,
    next_action_id: u64,
    pending_actions: Vec<PendingPreviewAction>,
    failed_action: Option<super::PreviewActionIdentity>,
    copy_feedback: Option<(crate::document::ByteRange, CopyFeedbackState)>,
    copy_feedback_request: u64,
    copy_feedback_task: Option<gpui::Task<()>>,
    text_selection: ReadingTextSelection,
    // A pointer target is valid only in the viewport where it was hit.
    hovered_link: Option<(Arc<str>, ListOffset)>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReadingTextPoint {
    pub(crate) row: usize,
    pub(crate) offset: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct ReadingTextSelection {
    anchor: ReadingTextPoint,
    head: ReadingTextPoint,
    pending: bool,
    suppress_click: bool,
}

impl ReadingTextSelection {
    fn ordered(self) -> (ReadingTextPoint, ReadingTextPoint) {
        if (self.anchor.row, self.anchor.offset) <= (self.head.row, self.head.offset) {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    fn is_empty(self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone)]
pub(crate) struct ReadingRenderState {
    pub(crate) plot_visible: Arc<HashSet<crate::plot::PlotId>>,
    pub(crate) search_ranges: Arc<[crate::document::ByteRange]>,
    pub(crate) search_current: Option<crate::document::ByteRange>,
    pub(crate) document: Arc<PreviewSnapshot>,
    pub(crate) minimap_state: Arc<minimap::MinimapState>,
    pub(crate) block_scroll_handles: Arc<HashMap<BlockId, ScrollHandle>>,
    pub(crate) list_state: ListState,
    pub(crate) visible_rows: Arc<Vec<usize>>,
    pub(crate) fold_markers: Arc<HashSet<BlockId>>,
    pub(crate) fold_animation: Option<FoldTransition>,
    pub(crate) geometry_revision: u64,
    pub(crate) zoom: f32,
    pub(crate) action_states: Arc<Vec<(super::PreviewActionIdentity, PreviewActionVisualState)>>,
    pub(crate) copy_feedback: Option<(crate::document::ByteRange, CopyFeedbackState)>,
    pub(crate) text_selection: Option<(ReadingTextPoint, ReadingTextPoint)>,
}

impl EventEmitter<DerivedEvent> for ReadingPreviewPanel {}

struct GlobalVisibilityProjection {
    visibility: GlobalVisibility,
    visible_rows: Vec<usize>,
    fold_markers: HashSet<BlockId>,
}

fn block_scroll_handles(
    document: &PreviewSnapshot,
    previous: Option<&HashMap<BlockId, ScrollHandle>>,
) -> Arc<HashMap<BlockId, ScrollHandle>> {
    let mut handles = HashMap::new();
    for row in document.projection.rows.iter() {
        let group = match &row.kind {
            super::projection::VisualRowKind::Table(table) => table.group_id(),
            _ => match &row.code_block {
                Some(block) => block.owner,
                None => continue,
            },
        };
        handles.entry(group).or_insert_with(|| {
            previous
                .and_then(|previous| previous.get(&group))
                .cloned()
                .unwrap_or_default()
        });
    }
    handles.into()
}

impl ReadingPreviewPanel {
    pub(crate) fn retain_visible_media(&mut self) {
        self.math
            .retain(&self.document, &self.list_state, &self.visible_rows);
        let visible = self
            .plot_rows
            .iter()
            .filter_map(|(row, id)| {
                let index = self.visible_rows.binary_search(row).ok()?;
                (self.list_state.item_is_above_viewport(index) != Some(true)
                    && self.list_state.item_is_below_viewport(index) != Some(true))
                .then_some(*id)
            })
            .collect();
        if let Some(host) = self.plots.as_mut() {
            host.retain(&visible);
        }
        self.plot_visible = Arc::new(visible);
    }
    pub(crate) fn new(document: Arc<PreviewSnapshot>, list_overdraw: f32) -> Self {
        let visible_rows = Arc::new((0..document.projection.rows.len()).collect::<Vec<_>>());
        let list_state = ListState::new(visible_rows.len(), ListAlignment::Top, px(list_overdraw));
        if should_eagerly_measure_rows(visible_rows.len()) {
            list_state.clone().measure_all();
        }
        let minimap_state = Arc::new(minimap::MinimapState::new());
        let block_scroll_handles = block_scroll_handles(&document, None);
        Self {
            math: super::math::MathViewport::default(),
            plots: None,
            plot_resize: None,
            plot_display_revision: 0,
            plot_source: None,
            plot_style: super::PreviewStyleId::Base,
            plot_signature: None,
            plot_rows: Vec::new(),
            plot_visible: Arc::new(HashSet::new()),
            document,
            pending_viewport_deltas: Vec::new(),
            list_state,
            fold_markers: Arc::new(HashSet::new()),
            visible_rows,
            minimap_state,
            block_scroll_handles,
            global_visibility: GlobalVisibility::All,
            global_cycle_contiguous: false,
            local_cycle_continuation: None,
            fold_animation_revision: 0,
            fold_animation: None,
            geometry_revision: 0,
            content_font_size: crate::typography::ContentFontSize::default(),
            viewport_revision_key: None,
            minimap_pending_seek: None,
            minimap_seek_scheduled: false,
            next_action_id: 1,
            pending_actions: Vec::new(),
            failed_action: None,
            copy_feedback: None,
            copy_feedback_request: 0,
            copy_feedback_task: None,
            search_ranges: Arc::from([]),
            search_current: None,
            search_origin: None,
            text_selection: ReadingTextSelection::default(),
            hovered_link: None,
        }
    }

    pub(crate) fn render_state(&self) -> ReadingRenderState {
        ReadingRenderState {
            plot_visible: self.plot_visible.clone(),
            search_ranges: self.search_ranges.clone(),
            search_current: self.search_current,
            document: self.document.clone(),
            minimap_state: self.minimap_state.clone(),
            block_scroll_handles: self.block_scroll_handles.clone(),
            list_state: self.list_state.clone(),
            visible_rows: self.visible_rows.clone(),
            fold_markers: self.fold_markers.clone(),
            fold_animation: self.fold_animation.clone(),
            geometry_revision: self.geometry_revision,
            zoom: self.zoom(),
            action_states: self
                .pending_actions
                .iter()
                .map(|action| (action.identity, PreviewActionVisualState::Pending))
                .chain(
                    self.failed_action
                        .as_ref()
                        .map(|identity| (*identity, PreviewActionVisualState::Failed)),
                )
                .collect::<Vec<_>>()
                .into(),
            copy_feedback: self.copy_feedback,
            text_selection: (!self.text_selection.is_empty())
                .then(|| self.text_selection.ordered()),
        }
    }

    pub(crate) fn begin_text_selection(&mut self, row: usize, offset: usize, extend: bool) {
        let point = ReadingTextPoint { row, offset };
        if !extend || self.text_selection.is_empty() {
            self.text_selection.anchor = point;
        }
        self.text_selection.head = point;
        self.text_selection.pending = true;
        self.text_selection.suppress_click = false;
    }

    pub(crate) fn update_text_selection(&mut self, row: usize, offset: usize) {
        if !self.text_selection.pending {
            return;
        }
        self.text_selection.head = ReadingTextPoint { row, offset };
        self.text_selection.suppress_click = !self.text_selection.is_empty();
    }

    pub(crate) fn finish_text_selection(&mut self) {
        self.text_selection.pending = false;
        self.text_selection.suppress_click = !self.text_selection.is_empty();
    }

    pub(crate) fn clear_text_selection_unless_dragging(&mut self) -> bool {
        if self.text_selection.pending || self.text_selection.is_empty() {
            return false;
        }
        self.text_selection = ReadingTextSelection::default();
        true
    }

    pub(crate) fn text_selection_pending(&self) -> bool {
        self.text_selection.pending
    }

    pub(crate) fn text_selection_suppresses_click(&self) -> bool {
        self.text_selection.suppress_click
    }

    pub(crate) fn selected_text(&self) -> Option<String> {
        selected_reading_text(&self.document, &self.visible_rows, self.text_selection)
    }

    pub(crate) fn hovered_link_target(&self) -> Option<Arc<str>> {
        let (target, hovered_scroll) = self.hovered_link.as_ref()?;
        let scroll = self.list_state.logical_scroll_top();
        (scroll.item_ix == hovered_scroll.item_ix
            && scroll.offset_in_item == hovered_scroll.offset_in_item)
            .then(|| target.clone())
    }

    pub(in crate::preview) fn hover_link(
        &mut self,
        target: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        if self.hovered_link.as_ref().map(|(target, _)| target) == target.as_ref()
            && self.hovered_link_target().as_ref() == target.as_ref()
        {
            return;
        }
        self.hovered_link = target.map(|target| (target, self.list_state.logical_scroll_top()));
        cx.notify();
    }

    pub(crate) fn change_style(
        &mut self,
        previous: super::PreviewStyle,
        next: super::PreviewStyle,
        cx: &mut Context<Self>,
    ) {
        let layout_changed = previous.layout_key() != next.layout_key();
        let paint_changed = previous.paint_key() != next.paint_key();
        if !layout_changed && !paint_changed {
            return;
        }
        self.discard_fold_animation();
        if layout_changed {
            self.remeasure_all_preserving_viewport();
        }
        self.invalidate_minimap_layout();
        cx.notify();
    }

    pub(crate) fn show_copy_feedback(
        &mut self,
        target_range: crate::document::ByteRange,
        state: CopyFeedbackState,
        cx: &mut Context<Self>,
    ) {
        const FEEDBACK_DURATION: Duration = Duration::from_millis(1_600);
        self.copy_feedback_request = self.copy_feedback_request.wrapping_add(1);
        let request = self.copy_feedback_request;
        self.copy_feedback = Some((target_range, state));
        let delay = cx.background_executor().timer(FEEDBACK_DURATION);
        self.copy_feedback_task = Some(cx.spawn(async move |this, cx| {
            delay.await;
            let _ = this.update(cx, |this, cx| {
                if this.copy_feedback_request != request {
                    return;
                }
                this.copy_feedback_task = None;
                this.copy_feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn begin_action(&mut self, identity: super::PreviewActionIdentity) -> Option<u64> {
        if self
            .pending_actions
            .iter()
            .any(|action| action.identity == identity)
        {
            return None;
        }
        let id = self.next_action_id;
        self.next_action_id = self.next_action_id.wrapping_add(1).max(1);
        self.pending_actions.push(PendingPreviewAction {
            id,
            identity,
            committed_revision: None,
        });
        self.failed_action = None;
        Some(id)
    }

    pub(crate) fn commit_action(&mut self, id: u64, revision: crate::document::Revision) {
        if let Some(action) = self
            .pending_actions
            .iter_mut()
            .find(|action| action.id == id)
        {
            action.committed_revision = Some(revision);
        }
    }

    pub(crate) fn fail_action(&mut self, id: u64) {
        let Some(index) = self
            .pending_actions
            .iter()
            .position(|action| action.id == id)
        else {
            return;
        };
        let action = self.pending_actions.remove(index);
        self.failed_action = Some(action.identity);
    }

    pub(crate) fn document(&self) -> &Arc<PreviewSnapshot> {
        &self.document
    }

    pub(crate) fn list_state(&self) -> &ListState {
        &self.list_state
    }

    pub(crate) fn benchmark_scroll_position(&self) -> (bool, usize, f32, f32) {
        (
            minimap::list_viewport_reaches_document_end(&self.list_state),
            self.list_state.logical_scroll_top().item_ix,
            -f32::from(self.list_state.scroll_px_offset_for_scrollbar().y),
            f32::from(self.list_state.max_offset_for_scrollbar().y).max(0.0),
        )
    }

    pub(crate) fn visible_rows(&self) -> &[usize] {
        &self.visible_rows
    }

    pub(crate) fn zoom(&self) -> f32 {
        self.content_font_size.scale()
    }

    pub(crate) fn set_content_font_size(
        &mut self,
        font_size: crate::typography::ContentFontSize,
    ) -> bool {
        if self.content_font_size == font_size {
            return false;
        }
        self.discard_fold_animation();
        let zoom_ratio = font_size.scale() / self.content_font_size.scale();
        self.content_font_size = font_size;
        for &(row, _) in &self.plot_rows {
            if let Some(super::projection::VisualRow {
                kind: super::projection::VisualRowKind::Plot(plot),
                ..
            }) = self.document.projection.rows.get(row)
            {
                plot.sizing.lock().unwrap().font_size *= zoom_ratio;
            }
        }
        self.remeasure_all_preserving_viewport();
        self.invalidate_minimap_layout();
        true
    }

    pub(crate) fn remeasure_all_preserving_viewport(&mut self) {
        let was_at_bottom = minimap::list_viewport_reaches_document_end(&self.list_state);
        let source_anchor = self.top_source_anchor();
        self.bump_geometry_revision();
        self.list_state
            .remeasure_items(0..self.list_state.item_count());
        if was_at_bottom && self.list_state.item_count() > 0 {
            self.list_state.scroll_to(ListOffset {
                item_ix: self.list_state.item_count() - 1,
                offset_in_item: px(0.0),
            });
        } else if let Some((offset, offset_in_item)) = source_anchor {
            self.scroll_to_source_offset_with_offset(offset, offset_in_item);
        }
    }

    pub(super) fn invalidate_minimap_layout(&mut self) {
        self.minimap_pending_seek = None;
        self.minimap_seek_scheduled = false;
        self.minimap_state.invalidate_style();
    }

    pub(super) fn remeasure_plot_rows(&mut self) {
        let anchor = self.top_source_anchor();
        if let Some(map) = &self.document.display_map {
            map.invalidate_image_geometry(self.plot_rows.iter().map(|(row, _)| *row));
        }
        for &(row, _) in &self.plot_rows {
            if let Ok(index) = self.visible_rows.binary_search(&row) {
                self.list_state.remeasure_items(index..index + 1);
            }
        }
        self.bump_geometry_revision();
        if let Some((offset, offset_in_item)) = anchor {
            self.scroll_to_source_offset_with_offset(offset, offset_in_item);
        }
    }

    pub(super) fn remeasure_math_rows(&mut self, rows: &HashSet<usize>) {
        let anchor = self.top_source_anchor();
        if let Some(map) = &self.document.display_map {
            map.invalidate_image_geometry(rows.iter().copied());
        }
        for &row in rows {
            if let Ok(index) = self.visible_rows.binary_search(&row) {
                self.list_state.remeasure_items(index..index + 1);
            }
        }
        self.bump_geometry_revision();
        if let Some((offset, offset_in_item)) = anchor {
            self.scroll_to_source_offset_with_offset(offset, offset_in_item);
        }
    }

    #[cfg(test)]
    pub(crate) fn fold_markers(&self) -> &HashSet<BlockId> {
        &self.fold_markers
    }

    #[cfg(test)]
    pub(in crate::preview) fn global_visibility(&self) -> GlobalVisibility {
        self.global_visibility
    }

    #[cfg(test)]
    pub(crate) fn fold_animation(&self) -> Option<&FoldTransition> {
        self.fold_animation.as_ref()
    }

    #[cfg(test)]
    pub(in crate::preview) fn local_cycle_continuation(
        &self,
    ) -> Option<(BlockId, LocalVisibility)> {
        self.local_cycle_continuation
    }

    pub(crate) fn bump_geometry_revision(&mut self) {
        self.hovered_link = None;
        self.geometry_revision = self.geometry_revision.wrapping_add(1);
    }

    pub(crate) fn scroll_to(&mut self, offset: ListOffset) {
        self.list_state.scroll_to(offset);
    }

    pub(crate) fn scroll_to_end(&mut self) {
        self.list_state.scroll_to(ListOffset {
            item_ix: self.list_state.item_count(),
            offset_in_item: px(0.0),
        });
    }

    pub(crate) fn scroll_by(&mut self, amount: gpui::Pixels) {
        self.list_state.scroll_by(amount);
    }

    pub(crate) fn replace_document_with_style(
        &mut self,
        document: Arc<PreviewSnapshot>,
        style: super::PreviewStyle,
        cx: &mut Context<Self>,
    ) {
        self.hover_link(None, cx);
        self.cancel_plot_resize(cx);
        self.plot_source = None;
        self.plot_signature = None;
        self.plot_rows.clear();
        self.plot_style = style.id;
        // Sample at publication time so scrolling during the background parse is respected.
        let source_anchor = self.top_source_anchor();
        let mapped = source_anchor.and_then(|(source, offset)| {
            let mut range = crate::document::RevisionRange::new(
                self.document.revision,
                crate::document::ByteRange::new(source.0, source.0),
            );
            for delta in &self.pending_viewport_deltas {
                range = delta.map_range(range).ok()?;
            }
            (range.revision == document.revision).then_some((range.range.start, offset))
        });
        if let Some(host) = self.plots.as_mut() {
            for delta in &self.pending_viewport_deltas {
                if delta.after <= document.revision {
                    host.map_source_delta(delta);
                }
            }
        }
        self.pending_viewport_deltas.clear();
        let source_anchor = mapped.or(source_anchor);
        let scroll_top = self.list_state.logical_scroll_top();
        self.search_finish(true);
        self.text_selection = ReadingTextSelection::default();
        let previous_visible_rows = self.visible_rows.clone();
        let previous_minimap = self.minimap_state.clone();
        let global_visibility = self.global_visibility;
        let global_cycle_contiguous = self.global_cycle_contiguous;
        let local_cycle = self
            .local_cycle_continuation
            .and_then(|(block_id, visibility)| {
                self.block_source_start(block_id).map(|source| {
                    let syntax_id = (self.document.format == DocumentFormat::Org)
                        .then(|| {
                            self.document
                                .blocks
                                .nodes()
                                .get(block_id as usize)
                                .map(|block| block.syntax_id)
                        })
                        .flatten();
                    (syntax_id, source, visibility)
                })
            });
        let folded_sources = self
            .fold_markers
            .iter()
            .filter_map(|block_id| {
                self.block_source_start(*block_id).map(|source| {
                    let syntax_id = match self.document.format {
                        DocumentFormat::Org => self
                            .document
                            .blocks
                            .nodes()
                            .get(*block_id as usize)
                            .map(|block| block.syntax_id),
                        DocumentFormat::Markdown => None,
                    };
                    (syntax_id, source)
                })
            })
            .collect::<Vec<_>>();
        let event = document.derived_event();
        let mut next_global_visibility = GlobalVisibility::All;
        let mut next_global_cycle_contiguous = false;
        let (next_visible_rows, next_fold_markers) = if global_visibility != GlobalVisibility::All {
            let (visible_rows, fold_markers) = match document.format {
                DocumentFormat::Org => global_org_visibility(
                    &document.projection.rows,
                    &document.blocks,
                    global_visibility,
                ),
                DocumentFormat::Markdown => global_markdown_visibility(
                    &document.projection.rows,
                    &document.markdown_blocks,
                    global_visibility,
                ),
            };
            if visible_rows.is_empty() {
                (
                    (0..document.projection.rows.len()).collect(),
                    HashSet::new(),
                )
            } else {
                next_global_visibility = global_visibility;
                next_global_cycle_contiguous = global_cycle_contiguous;
                (visible_rows, fold_markers)
            }
        } else {
            let mut markers = HashSet::with_capacity(folded_sources.len());
            for (syntax_id, source) in folded_sources {
                let Some(block_id) = syntax_id
                    .and_then(|syntax_id| document.blocks.block_for_syntax_id(syntax_id))
                    .or_else(|| Self::closest_block_in(&document, source))
                else {
                    continue;
                };
                if Self::is_heading_in(&document, block_id) {
                    markers.insert(block_id);
                }
            }
            let visible_rows = match document.format {
                DocumentFormat::Org => {
                    visible_row_indices(&document.projection.rows, &document.blocks, &markers)
                }
                DocumentFormat::Markdown => visible_markdown_row_indices(
                    &document.projection.rows,
                    &document.markdown_blocks,
                    &markers,
                ),
            };
            (visible_rows, markers)
        };
        let next_local_cycle = local_cycle.and_then(|(syntax_id, source, visibility)| {
            syntax_id
                .and_then(|syntax_id| document.blocks.block_for_syntax_id(syntax_id))
                .or_else(|| Self::closest_block_in(&document, source))
                .filter(|block_id| Self::is_heading_in(&document, *block_id))
                .map(|block_id| (block_id, visibility))
        });
        let incremental_update = match &document.update {
            super::DerivedUpdate::Incremental {
                patch,
                reused_chunks,
                total_chunks,
            } => Some((patch.clone(), *reused_chunks, *total_chunks)),
            super::DerivedUpdate::Full => None,
        };
        let invalidates_geometry = incremental_update.as_ref().is_none_or(|(patch, _, _)| {
            patch
                .invalidation
                .contains(super::projection::InvalidationFlags::GEOMETRY)
        });
        let preserves_visible_rows = incremental_update.is_some()
            && next_visible_rows.as_slice() == previous_visible_rows.as_slice();
        self.discard_fold_animation();
        self.block_scroll_handles =
            block_scroll_handles(&document, Some(&self.block_scroll_handles));
        self.document = document;
        let previous_action_count = self.pending_actions.len();
        self.pending_actions.retain(|action| {
            action
                .committed_revision
                .is_none_or(|revision| self.document.revision < revision)
        });
        if self.pending_actions.len() != previous_action_count {
            self.failed_action = None;
        }
        self.fold_markers = Arc::new(next_fold_markers);
        self.global_visibility = next_global_visibility;
        self.global_cycle_contiguous = next_global_cycle_contiguous;
        self.local_cycle_continuation = next_local_cycle;
        if invalidates_geometry {
            self.geometry_revision = self.geometry_revision.wrapping_add(1);
        }
        self.minimap_pending_seek = None;
        self.minimap_seek_scheduled = false;
        if preserves_visible_rows {
            self.visible_rows = previous_visible_rows;
            self.minimap_state = previous_minimap;
        } else {
            self.minimap_state = Arc::new(minimap::MinimapState::new());
            self.apply_visible_rows(Arc::new(next_visible_rows));
            if let Some((anchor, offset_in_item)) = source_anchor {
                self.scroll_to_source_offset_with_offset(anchor, offset_in_item);
            } else if !self.visible_rows.is_empty() {
                self.list_state.scroll_to(ListOffset {
                    item_ix: scroll_top.item_ix.min(self.visible_rows.len() - 1),
                    offset_in_item: scroll_top.offset_in_item,
                });
            }
        }
        if let Some((patch, reused_chunks, total_chunks)) = incremental_update {
            if preserves_visible_rows {
                if invalidates_geometry {
                    let start = self
                        .visible_rows
                        .partition_point(|row| *row < patch.new_visual.start);
                    let end = self
                        .visible_rows
                        .partition_point(|row| *row < patch.new_visual.end);
                    self.list_state.remeasure_items(start..end);
                }
                self.minimap_state.apply_document_patch(
                    &self.document,
                    &patch,
                    &self.visible_rows,
                    self.zoom(),
                    style,
                );
            }
            if minimap::minimap_perf_enabled() {
                eprintln!(
                    "org_preview_incremental revision={} old_rows={} new_rows={} reused_chunks={} total_chunks={} reparsed_bytes={} document_bytes={}",
                    self.document.revision.0,
                    patch.old_visual.len(),
                    patch.new_visual.len(),
                    reused_chunks,
                    total_chunks,
                    self.document.metrics.syntax_reparsed_bytes,
                    self.document.metrics.bytes,
                );
            }
        } else {
            let count = self.list_state.item_count();
            // A full projection rebuild invalidates every row's measurement, but the item set was
            // already reconciled above. Splicing the whole list a second time resets its logical
            // scroll position after the source anchor has been restored.
            self.list_state.remeasure_items(0..count);
            if minimap::minimap_perf_enabled() {
                eprintln!(
                    "org_preview_full_update revision={} fallback={} parsed_bytes={} document_bytes={}",
                    self.document.revision.0,
                    self.document.metrics.full_syntax_fallback,
                    self.document.metrics.syntax_reparsed_bytes,
                    self.document.metrics.bytes,
                );
            }
        }
        if let Some((source, offset)) = mapped {
            self.scroll_to_source_offset_with_offset(source, offset);
        }
        self.refresh_math(style, cx);
        cx.emit(event);
        cx.notify();
    }

    fn block_source_start(&self, block_id: BlockId) -> Option<crate::document::ByteOffset> {
        match self.document.format {
            DocumentFormat::Org => self
                .document
                .blocks
                .nodes()
                .get(block_id as usize)
                .map(|block| block.source.start),
            DocumentFormat::Markdown => self
                .document
                .markdown_blocks
                .get(block_id as usize)
                .map(|block| block.source.start),
        }
    }

    fn closest_block_in(
        document: &PreviewSnapshot,
        source: crate::document::ByteOffset,
    ) -> Option<BlockId> {
        match document.format {
            DocumentFormat::Org => {
                closest_block_by_source(document.blocks.nodes().len(), source, |index| {
                    document.blocks.nodes()[index].source.start
                })
            }
            DocumentFormat::Markdown => {
                closest_block_by_source(document.markdown_blocks.len(), source, |index| {
                    document.markdown_blocks[index].source.start
                })
            }
        }
    }

    fn is_heading_in(document: &PreviewSnapshot, block_id: BlockId) -> bool {
        match document.format {
            DocumentFormat::Org => {
                document
                    .blocks
                    .nodes()
                    .get(block_id as usize)
                    .is_some_and(|block| {
                        matches!(block.kind, crate::org_syntax::BlockKind::Heading { .. })
                    })
            }
            DocumentFormat::Markdown => document
                .markdown_blocks
                .get(block_id as usize)
                .is_some_and(|block| {
                    matches!(block.kind, super::markdown::MarkdownKind::Heading { .. })
                }),
        }
    }

    pub(crate) fn top_source_anchor(&self) -> Option<(crate::document::ByteOffset, gpui::Pixels)> {
        let scroll_top = self.list_state.logical_scroll_top();
        let item = self
            .list_state
            .logical_scroll_top()
            .item_ix
            .min(self.visible_rows.len().saturating_sub(1));
        let visual = *self.visible_rows.get(item)?;
        self.document
            .projection
            .source_row(visual)
            .map(|row| (row.content.range.start, scroll_top.offset_in_item))
    }

    pub(crate) fn map_viewport_through_delta(&mut self, delta: &crate::document::RevisionDelta) {
        let revision = self
            .pending_viewport_deltas
            .last()
            .map_or(self.document.revision, |delta| delta.after);
        if delta.before == revision {
            // Hidden readers can remain stale for a long time; bound retained edit summaries.
            if self.pending_viewport_deltas.len() >= 256 {
                self.pending_viewport_deltas.clear();
            } else {
                self.pending_viewport_deltas.push(delta.clone());
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn top_source_offset(&self) -> Option<crate::document::ByteOffset> {
        self.top_source_anchor().map(|(source, _)| source)
    }

    pub(crate) fn top_source_revision_range(&self) -> Option<crate::document::RevisionRange> {
        let item = self
            .list_state
            .logical_scroll_top()
            .item_ix
            .min(self.visible_rows.len().saturating_sub(1));
        let visual = *self.visible_rows.get(item)?;
        self.document
            .projection
            .source_row(visual)
            .map(|row| row.content)
    }

    pub(crate) fn scroll_to_source_offset(&mut self, offset: crate::document::ByteOffset) -> bool {
        let Some(visual) = self
            .document
            .projection
            .visual_row_for_source_offset(offset)
        else {
            return false;
        };
        let item = match self.visible_rows.binary_search(&visual) {
            Ok(item) => item,
            Err(item) => item.saturating_sub(1),
        }
        .min(self.visible_rows.len().saturating_sub(1));
        self.list_state.scroll_to(ListOffset {
            item_ix: item,
            offset_in_item: px(0.0),
        });
        true
    }

    pub(crate) fn scroll_to_source_offset_with_offset(
        &mut self,
        offset: crate::document::ByteOffset,
        offset_in_item: gpui::Pixels,
    ) {
        let Some(visual) = self
            .document
            .projection
            .visual_row_for_source_offset(offset)
        else {
            return;
        };
        let item = self
            .visible_rows
            .binary_search(&visual)
            .unwrap_or_else(|index| index)
            .min(self.visible_rows.len().saturating_sub(1));
        self.list_state.scroll_to(ListOffset {
            item_ix: item,
            offset_in_item,
        });
    }

    pub(crate) fn jump_to_destination(&mut self, destination: &str) -> bool {
        let target = destination
            .strip_prefix('#')
            .or_else(|| destination.strip_prefix('*'))
            .unwrap_or(destination)
            .trim();
        if target.is_empty() {
            return false;
        }
        let target_slug = heading_slug(target);
        let offset = self
            .document
            .projection
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.kind, super::projection::VisualRowKind::Heading(_)))
            .find_map(|(index, _)| {
                let source_row = self.document.projection.source_row(index)?;
                let source = self.document.text.copy_range(source_row.content.range);
                let source_title = match self.document.format {
                    DocumentFormat::Org => {
                        super::org_line::parse_heading_with_config(
                            source.trim_end_matches(['\r', '\n']),
                            self.document
                                .semantic
                                .as_ref()
                                .map(|semantic| semantic.config.as_ref()),
                        )
                        .title
                    }
                    DocumentFormat::Markdown => source
                        .trim_end_matches(['\r', '\n'])
                        .trim_start_matches('#')
                        .trim()
                        .trim_end_matches('#')
                        .trim()
                        .to_owned(),
                };
                let title = super::parse_document_inline(self.document.format, &source_title).text;
                (title.eq_ignore_ascii_case(target) || heading_slug(&title) == target_slug)
                    .then_some(source_row.content.range.start)
            });
        let Some(offset) = offset else {
            return false;
        };
        self.scroll_to_source_offset_with_offset(offset, px(0.0));
        true
    }

    pub(crate) fn note_viewport(&mut self, viewport: (u32, u32)) -> bool {
        if self.viewport_revision_key == Some(viewport) {
            return false;
        }
        self.viewport_revision_key = Some(viewport);
        for &(row, _) in &self.plot_rows {
            if let Some(super::projection::VisualRow {
                kind: super::projection::VisualRowKind::Plot(plot),
                ..
            }) = self.document.projection.rows.get(row)
            {
                plot.sizing.lock().unwrap().max_height = f32::from_bits(viewport.1) * 2.0;
            }
        }
        if !self.plot_rows.is_empty() {
            self.remeasure_plot_rows();
        } else {
            self.bump_geometry_revision();
        }
        self.cancel_minimap_interaction();
        true
    }

    #[cfg(any(test, target_os = "ios"))]
    pub(crate) fn toggle_fold(&mut self, block_id: BlockId) {
        self.discard_fold_animation();
        let Some(projection) = self.local_fold_projection(block_id) else {
            return;
        };
        self.remember_local_fold(block_id, projection.visibility);
        if projection.visibility != LocalVisibility::Empty {
            self.apply_fold_projection(projection.visible_rows, projection.fold_markers);
        }
    }

    pub(crate) fn toggle_fold_animated(
        &mut self,
        block_id: BlockId,
        viewport_height: f32,
        available_width: f32,
        style: super::PreviewStyle,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.discard_fold_animation();
        let Some(projection) = self.local_fold_projection(block_id) else {
            return;
        };
        self.remember_local_fold(block_id, projection.visibility);
        if projection.visibility != LocalVisibility::Empty {
            self.apply_fold_projection_animated(
                projection.visible_rows,
                projection.fold_markers,
                viewport_height,
                available_width,
                style,
                window,
                cx,
            );
        }
    }

    fn local_fold_projection(&self, block_id: BlockId) -> Option<LocalCycleProjection> {
        let continue_from_children =
            self.local_cycle_continuation == Some((block_id, LocalVisibility::Children));
        match self.document.format {
            DocumentFormat::Org => cycle_org_subtree_visibility(
                &self.document.projection.rows,
                &self.document.blocks,
                &self.visible_rows,
                &self.fold_markers,
                block_id,
                continue_from_children,
            ),
            DocumentFormat::Markdown => cycle_markdown_subtree_visibility(
                &self.document.projection.rows,
                &self.document.markdown_blocks,
                &self.visible_rows,
                &self.fold_markers,
                block_id,
                continue_from_children,
            ),
        }
    }

    fn remember_local_fold(&mut self, block_id: BlockId, visibility: LocalVisibility) {
        self.global_cycle_contiguous = false;
        self.local_cycle_continuation = match visibility {
            LocalVisibility::Empty => None,
            visibility => Some((block_id, visibility)),
        };
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_fold_projection_animated(
        &mut self,
        visible_rows: Vec<usize>,
        fold_markers: HashSet<BlockId>,
        viewport_height: f32,
        available_width: f32,
        style: super::PreviewStyle,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.text_selection = ReadingTextSelection::default();
        let measurement = window
            .as_deref()
            .map_or(FoldMeasurement::Estimated, FoldMeasurement::Rendered);
        let Some(plan) = FoldTransitionPlan::build(FoldTransitionInput {
            current_rows: &self.visible_rows,
            target_rows: &visible_rows,
            document: &self.document,
            list_state: &self.list_state,
            viewport_height,
            available_width,
            zoom: self.zoom(),
            style,
            measurement,
        }) else {
            self.apply_fold_projection(visible_rows, fold_markers);
            return;
        };

        self.fold_animation_revision = self.fold_animation_revision.wrapping_add(1);
        let revision = self.fold_animation_revision;
        let suppressed_markers = fold_markers
            .difference(&self.fold_markers)
            .copied()
            .collect();
        let transition = plan.into_transition(revision, suppressed_markers);
        self.cancel_minimap_interaction();
        self.geometry_revision = self.geometry_revision.wrapping_add(1);
        self.fold_markers = Arc::new(fold_markers);
        self.visible_rows = Arc::new(visible_rows);
        for edit in transition.initial_edits.iter() {
            self.list_state.splice(edit.range.clone(), edit.new_count);
        }
        self.fold_animation = Some(transition);
        if let Some(window) = window {
            self.schedule_fold_animation_frame(revision, window, cx);
        }
    }

    fn apply_fold_projection(&mut self, visible_rows: Vec<usize>, fold_markers: HashSet<BlockId>) {
        self.cancel_minimap_interaction();
        self.geometry_revision = self.geometry_revision.wrapping_add(1);
        self.fold_markers = Arc::new(fold_markers);
        self.apply_visible_rows(Arc::new(visible_rows));
    }

    pub(crate) fn discard_fold_animation(&mut self) {
        self.fold_animation_revision = self.fold_animation_revision.wrapping_add(1);
        self.finish_fold_transition();
    }

    fn finish_fold_transition(&mut self) {
        let Some(animation) = self.fold_animation.take() else {
            return;
        };
        let actual_count = self.list_state.item_count();
        let expected_count = animation.transition_item_count();
        debug_assert_eq!(actual_count, expected_count);
        if actual_count != expected_count {
            self.list_state
                .splice(0..actual_count, self.visible_rows.len());
            return;
        }
        for edit in animation.completion_edits() {
            self.list_state.splice(edit.range, edit.new_count);
        }
    }

    fn schedule_fold_animation_frame(
        &mut self,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.on_next_frame(window, move |this, window, cx| {
            let Some(animation) = this.fold_animation.as_mut() else {
                return;
            };
            if animation.revision != revision {
                return;
            }
            let now = cx.background_executor().now();
            let Some(started_at) = animation.started_at else {
                animation.started_at = Some(now);
                this.schedule_fold_animation_frame(revision, window, cx);
                return;
            };
            let progress = crate::motion::FOLD_MOTION.sample(started_at, now).progress;
            animation.progress = progress;
            for shell in animation.segments.iter() {
                this.list_state
                    .remeasure_items(shell.transition_index..shell.transition_index + 1);
            }
            cx.notify();
            if progress < 1.0 {
                this.schedule_fold_animation_frame(revision, window, cx);
            } else {
                cx.on_next_frame(window, move |this, _, cx| {
                    if this.fold_animation.as_ref().is_some_and(|animation| {
                        animation.revision == revision && animation.progress >= 1.0
                    }) {
                        this.finish_fold_transition();
                        cx.notify();
                    }
                });
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn cycle_global_visibility(&mut self) {
        self.discard_fold_animation();
        let Some(projection) = self.next_global_visibility_projection() else {
            return;
        };
        self.remember_global_visibility(projection.visibility);
        self.apply_fold_projection(projection.visible_rows, projection.fold_markers);
    }

    pub(crate) fn cycle_global_visibility_animated(
        &mut self,
        viewport_height: f32,
        available_width: f32,
        style: super::PreviewStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_fold_animation();
        let Some(projection) = self.next_global_visibility_projection() else {
            return;
        };
        self.remember_global_visibility(projection.visibility);
        self.apply_fold_projection_animated(
            projection.visible_rows,
            projection.fold_markers,
            viewport_height,
            available_width,
            style,
            Some(window),
            cx,
        );
    }

    fn next_global_visibility_projection(&self) -> Option<GlobalVisibilityProjection> {
        let next = if self.global_cycle_contiguous {
            self.global_visibility.next()
        } else {
            GlobalVisibility::Overview
        };
        self.global_visibility_projection(next)
    }

    fn global_visibility_projection(
        &self,
        next: GlobalVisibility,
    ) -> Option<GlobalVisibilityProjection> {
        let (visible_rows, fold_markers) = match self.document.format {
            DocumentFormat::Org => {
                global_org_visibility(&self.document.projection.rows, &self.document.blocks, next)
            }
            DocumentFormat::Markdown => global_markdown_visibility(
                &self.document.projection.rows,
                &self.document.markdown_blocks,
                next,
            ),
        };
        if visible_rows.is_empty() && next != GlobalVisibility::All {
            return None;
        }
        Some(GlobalVisibilityProjection {
            visibility: next,
            visible_rows,
            fold_markers,
        })
    }

    fn remember_global_visibility(&mut self, next: GlobalVisibility) {
        self.global_visibility = next;
        self.global_cycle_contiguous = true;
        self.local_cycle_continuation = None;
    }

    fn apply_visible_rows(&mut self, visible_rows: Arc<Vec<usize>>) {
        self.text_selection = ReadingTextSelection::default();
        let (old_range, new_count) = changed_range(&self.visible_rows, &visible_rows);
        self.list_state.splice(old_range, new_count);
        if should_eagerly_measure_rows(visible_rows.len()) {
            self.list_state.clone().measure_all();
        }
        self.visible_rows = visible_rows;
    }

    pub(crate) fn reset_cycle_continuation(&mut self) {
        self.global_cycle_contiguous = false;
        self.local_cycle_continuation = None;
    }

    pub(crate) fn seek_minimap(
        &mut self,
        geometry_revision: u64,
        offset: ListOffset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.minimap_pending_seek = Some((geometry_revision, offset));
        if self.minimap_seek_scheduled {
            return;
        }
        self.minimap_seek_scheduled = true;
        cx.on_next_frame(window, |this, _, cx| {
            this.minimap_seek_scheduled = false;
            if let Some((revision, offset)) = this.minimap_pending_seek.take()
                && accept_generation(this.geometry_revision, revision)
            {
                this.list_state.scroll_to(offset);
                cx.notify();
            }
        });
    }

    pub(crate) fn cancel_minimap_interaction(&mut self) -> bool {
        self.minimap_pending_seek = None;
        self.minimap_seek_scheduled = false;
        let was_dragging = self.minimap_state.cancel_interaction();
        self.list_state.scrollbar_drag_ended();
        was_dragging
    }

    pub(crate) fn has_active_pointer_interaction(&self) -> bool {
        self.minimap_state
            .drag
            .lock()
            .expect("minimap drag state poisoned")
            .is_some()
            || self
                .minimap_state
                .resize_drag
                .lock()
                .expect("minimap resize state poisoned")
                .is_some()
    }
}

fn selected_reading_text(
    document: &PreviewSnapshot,
    visible_rows: &[usize],
    selection: ReadingTextSelection,
) -> Option<String> {
    if selection.is_empty() {
        return None;
    }
    let display_map = document.display_map.as_ref()?;
    let (start, end) = selection.ordered();
    let start_index = visible_rows.iter().position(|row| *row == start.row)?;
    let end_index = visible_rows.iter().position(|row| *row == end.row)?;
    if start_index > end_index {
        return None;
    }

    let mut selected = String::new();
    for (position, row) in visible_rows[start_index..=end_index].iter().enumerate() {
        if display_map
            .table_projection(*row)
            .is_some_and(|projection| projection.is_separator())
        {
            continue;
        }
        let runs = display_map.runs(*row);
        let text = display_map.table_projection(*row).map_or_else(
            || {
                let body = runs.text.to_string();
                document
                    .projection
                    .rows
                    .get(*row)
                    .and_then(|visual| match &visual.kind {
                        super::projection::VisualRowKind::List(marker) => marker.selection_prefix(),
                        _ => None,
                    })
                    .map_or(body.clone(), |prefix| prefix + &body)
            },
            |projection| {
                projection
                    .columns()
                    .iter()
                    .enumerate()
                    .map(|(index, _)| {
                        projection
                            .cells()
                            .get(index)
                            .map_or_else(String::new, |cell| {
                                super::parse_document_inline(document.format, cell.text(&runs.text))
                                    .text
                            })
                    })
                    .collect::<Vec<_>>()
                    .join("\t")
            },
        );
        let from = if *row == start.row { start.offset } else { 0 };
        let to = if *row == end.row {
            end.offset
        } else {
            text.len()
        };
        if from > to
            || to > text.len()
            || !text.is_char_boundary(from)
            || !text.is_char_boundary(to)
        {
            return None;
        }
        if position > 0 {
            selected.push('\n');
        }
        selected.push_str(&text[from..to]);
    }
    (!selected.is_empty()).then_some(selected)
}

fn heading_slug(title: &str) -> String {
    let mut slug = String::with_capacity(title.len());
    let mut separator = false;
    for character in title.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() || character == '_' {
            if separator && !slug.is_empty() {
                slug.push('-');
            }
            separator = false;
            slug.push(character);
        } else {
            separator = true;
        }
    }
    slug
}

fn closest_block_by_source(
    len: usize,
    source: crate::document::ByteOffset,
    source_at: impl Fn(usize) -> crate::document::ByteOffset,
) -> Option<BlockId> {
    if len == 0 {
        return None;
    }
    let mut low = 0;
    let mut high = len;
    while low < high {
        let middle = low + (high - low) / 2;
        if source_at(middle) <= source {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    let after = low;
    let index = match (after.checked_sub(1), (after < len).then_some(after)) {
        (Some(before), Some(after)) => {
            if source_at(before).0.abs_diff(source.0) <= source_at(after).0.abs_diff(source.0) {
                before
            } else {
                after
            }
        }
        (Some(before), None) => before,
        (None, Some(after)) => after,
        (None, None) => return None,
    };
    BlockId::try_from(index).ok()
}

impl ReadingPreviewPanel {
    pub(crate) fn search_preview(
        &mut self,
        ranges: Arc<[crate::document::ByteRange]>,
        current: Option<crate::document::ByteRange>,
    ) {
        self.search_ranges = ranges;
        if self.search_current == current {
            return;
        }
        self.discard_fold_animation();
        let origin = self
            .search_origin
            .get_or_insert_with(|| (self.visible_rows.clone(), self.fold_markers.clone()))
            .clone();
        self.fold_markers = origin.1;
        self.apply_visible_rows(origin.0);
        self.search_current = current;
        if let Some(range) = current {
            self.reveal_source_offset(range.start);
        }
    }

    pub(crate) fn reveal_source_offset(&mut self, source: crate::document::ByteOffset) {
        let Some(visual) = self
            .document
            .projection
            .visual_row_for_source_offset(source)
        else {
            return;
        };
        self.discard_fold_animation();
        if let Err(index) = self.visible_rows.binary_search(&visual) {
            let mut rows = self.visible_rows.as_ref().clone();
            let headings = match self.document.format {
                DocumentFormat::Org => super::folding::org_heading_rows(
                    &self.document.projection.rows,
                    &self.document.blocks,
                ),
                DocumentFormat::Markdown => super::folding::markdown_heading_rows(
                    &self.document.projection.rows,
                    &self.document.markdown_blocks,
                ),
            };
            let mut path: Vec<&crate::document::OutlineHeading<BlockId>> = Vec::new();
            for heading in headings
                .iter()
                .take_while(|heading| heading.position <= visual)
            {
                while path
                    .last()
                    .is_some_and(|parent| parent.level >= heading.level)
                {
                    path.pop();
                }
                path.push(heading);
            }
            let mut markers = self.fold_markers.as_ref().clone();
            for heading in &path {
                markers.remove(&heading.id);
            }
            // Reveal direct text and child headings along the target's ancestor path. Keep
            // siblings' bodies folded, instead of expanding the entire merged hidden gap.
            for heading in &path {
                let next = headings
                    .iter()
                    .find(|next| next.position > heading.position)
                    .map_or(self.document.projection.rows.len(), |next| next.position);
                rows.extend(heading.position..next);
                let mut direct_child_level = None;
                for child in headings
                    .iter()
                    .skip_while(|child| child.position <= heading.position)
                    .take_while(|child| child.level > heading.level)
                {
                    if direct_child_level.is_none_or(|level| child.level <= level) {
                        rows.push(child.position);
                        direct_child_level = Some(child.level);
                    }
                }
            }
            if path.is_empty() {
                rows.insert(index, visual);
            }
            rows.sort_unstable();
            rows.dedup();
            self.fold_markers = Arc::new(markers);
            self.apply_visible_rows(Arc::new(rows));
        }
        self.scroll_to_source_offset(source);
    }
    pub(crate) fn search_finish(&mut self, cancel: bool) {
        self.search_ranges = Arc::from([]);
        self.search_current = None;
        if let Some((rows, markers)) = self.search_origin.take()
            && cancel
        {
            self.fold_markers = markers;
            self.apply_visible_rows(rows);
        }
    }
}

#[cfg(test)]
mod text_selection_tests {
    use std::path::PathBuf;

    use crate::document::DocumentSnapshot;

    use super::{ReadingTextPoint, ReadingTextSelection, selected_reading_text};

    fn markdown(source: &str) -> crate::preview::PreviewSnapshot {
        crate::preview::loading::derive_preview(
            PathBuf::from("selection.md"),
            DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap(),
        )
    }

    #[test]
    fn search_reading_reveal_keeps_sibling_bodies_folded_and_cancel_restores() {
        let source = "# Root\n## Left\nneedle\n## Right\nsibling\n# Other\nother\n";
        let mut panel = super::ReadingPreviewPanel::new(std::sync::Arc::new(markdown(source)), 80.);
        panel.apply_visible_rows(std::sync::Arc::new(vec![0, 5]));
        let start = source.find("needle").unwrap() as u64;
        let range = crate::document::ByteRange::new(start, start + 6);
        panel.search_preview(std::sync::Arc::from([range]), Some(range));
        assert!(panel.visible_rows.contains(&2));
        assert!(!panel.visible_rows.contains(&4));
        panel.search_finish(true);
        assert_eq!(&*panel.visible_rows, &[0, 5]);
    }

    #[test]
    fn copied_selection_uses_rendered_text_and_only_visible_rows() {
        let document = markdown("first **bold**\nhidden 世界\nthird\n");
        let selection = ReadingTextSelection {
            anchor: ReadingTextPoint { row: 0, offset: 6 },
            head: ReadingTextPoint { row: 2, offset: 5 },
            pending: false,
            suppress_click: true,
        };

        assert_eq!(
            selected_reading_text(&document, &[0, 2], selection).as_deref(),
            Some("bold\nthird")
        );
    }

    #[test]
    fn copied_selection_normalizes_a_reverse_drag() {
        let document = markdown("alpha\nbeta\n");
        let selection = ReadingTextSelection {
            anchor: ReadingTextPoint { row: 1, offset: 4 },
            head: ReadingTextPoint { row: 0, offset: 2 },
            pending: false,
            suppress_click: true,
        };

        assert_eq!(
            selected_reading_text(&document, &[0, 1], selection).as_deref(),
            Some("pha\nbeta")
        );
    }

    #[test]
    fn copied_list_selection_includes_the_rendered_marker() {
        let document = markdown("1. alpha\n");
        let rendered = "1. alpha";
        let selection = ReadingTextSelection {
            anchor: ReadingTextPoint { row: 0, offset: 0 },
            head: ReadingTextPoint {
                row: 0,
                offset: rendered.len(),
            },
            pending: false,
            suppress_click: true,
        };

        assert_eq!(
            selected_reading_text(&document, &[0], selection).as_deref(),
            Some(rendered)
        );
    }

    #[test]
    fn copied_table_selection_matches_the_rendered_cells() {
        let document = markdown("| **alpha** | 世界 |\n");
        let rendered = "alpha\t世界";
        let selection = ReadingTextSelection {
            anchor: ReadingTextPoint { row: 0, offset: 0 },
            head: ReadingTextPoint {
                row: 0,
                offset: rendered.len(),
            },
            pending: false,
            suppress_click: true,
        };

        assert_eq!(
            selected_reading_text(&document, &[0], selection).as_deref(),
            Some(rendered)
        );
    }

    #[test]
    fn copied_table_selection_omits_the_visual_separator_row() {
        let document = markdown("| head |\n| --- |\n| body |\n");
        let selection = ReadingTextSelection {
            anchor: ReadingTextPoint { row: 0, offset: 0 },
            head: ReadingTextPoint { row: 2, offset: 4 },
            pending: false,
            suppress_click: true,
        };

        assert_eq!(
            selected_reading_text(&document, &[0, 1, 2], selection).as_deref(),
            Some("head\nbody")
        );
    }
}
