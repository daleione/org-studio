use super::{
    Arc, BlockKind, BlockNode, CodeHighlightKind, CodeHighlightSpan, DocumentFormat, FoldDirection,
    FoldSegment, FontStyle, FontWeight, HighlightStyle, InlineKind, InlineSpan, PreviewRow,
    PreviewSnapshot, PreviewStyle, StyledText, div, img, markdown, minimap, px, render_table_row,
    resolve_image_path, rgb,
};
use std::time::Instant;

mod code_block;
mod document;
pub(in crate::preview) mod inline_text;
mod markdown_block;
mod scroll_block;
mod selectable_text;
pub(in crate::preview) mod styled_text;

#[derive(Clone, Copy)]
struct ReadingRowContext {
    available_width: f32,
    zoom: f32,
    style: PreviewStyle,
}

type LinkAvailability = std::rc::Rc<dyn Fn(&str) -> bool>;

#[derive(Clone)]
pub(crate) struct ReadingCapabilities {
    pub(crate) edit_document: bool,
    pub(crate) open_image: bool,
    pub(crate) follow_link: Option<LinkAvailability>,
}

#[derive(Clone)]
pub(in crate::preview) struct ReadingInteraction {
    capabilities: ReadingCapabilities,
    pub(in crate::preview) document: Arc<crate::preview::PreviewSnapshot>,
    pub(in crate::preview) search_ranges: Arc<[crate::document::ByteRange]>,
    pub(in crate::preview) search_current: Option<crate::document::ByteRange>,
    pub(in crate::preview) panel: gpui::Entity<super::ReadingPreviewPanel>,
    dispatch: ReadingActionDispatcher,
    action_states: Arc<
        Vec<(
            super::PreviewActionIdentity,
            super::PreviewActionVisualState,
        )>,
    >,
    copy_feedback: Option<(crate::document::ByteRange, super::CopyFeedbackState)>,
    pub(in crate::preview) text_selection: Option<(
        super::reading_panel::ReadingTextPoint,
        super::reading_panel::ReadingTextPoint,
    )>,
    pub(in crate::preview) row_bounds: Option<ReadingRowBounds>,
}

impl ReadingInteraction {
    fn scoped_to_row(&self, bounds: ReadingRowBounds) -> Self {
        let mut interaction = self.clone();
        interaction.row_bounds = Some(bounds);
        interaction
    }
}

pub(crate) type ReadingActionDispatcher = Arc<
    dyn Fn(
        super::PreviewAction,
        gpui::Entity<super::ReadingPreviewPanel>,
        &mut gpui::Window,
        &mut gpui::App,
    ),
>;

pub(crate) type ReadingMinimapWidthDispatcher =
    Arc<dyn Fn(minimap::MinimapWidthChange, &mut gpui::App)>;

struct ReadingRowHost<'a> {
    plot: Option<crate::plot::PlotPresentation>,
    available_width: f32,
    zoom: f32,
    style: PreviewStyle,
    block_scroll_handles: &'a std::collections::HashMap<super::BlockId, gpui::ScrollHandle>,
    interaction: Option<&'a ReadingInteraction>,
    extra_bottom_padding: bool,
}

use code_block::render_code_row;
pub(crate) use document::{ReadingMinimapOptions, ReadingRenderOptions, render_reading_document};
pub(in crate::preview) use document::{
    reading_row_selection, reading_search_ranges, reading_segment_selection,
};
use markdown_block::render_markdown_block;
pub(super) use scroll_block::scroll_block_row;
pub(in crate::preview) use selectable_text::{
    ReadingRowBounds, ReadingRowScope, SelectableReadingText,
};
pub(super) use styled_text::code_highlight_style;
pub(in crate::preview) use styled_text::styled_inline_runs;
