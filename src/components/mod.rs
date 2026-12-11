//! Reusable UI controls. Components emit values; hosts own persistence and placement.
#[cfg(not(target_os = "ios"))]
pub(crate) mod calendar;
pub(crate) mod gutter;
pub(crate) mod icon;
pub(crate) mod image_frame;
#[cfg(not(target_os = "ios"))]
pub(crate) mod native_input;
pub(crate) mod selection_style;
#[cfg(not(target_os = "ios"))]
pub(crate) mod sidebar_swipe;
pub(crate) mod sticky_table_header;
mod text;
#[cfg(not(target_os = "ios"))]
pub(crate) mod timestamp_picker;
#[cfg(not(target_os = "ios"))]
pub(crate) mod todo_picker;

#[cfg(not(target_os = "ios"))]
pub(crate) mod inline_picker;
#[cfg(not(target_os = "ios"))]
pub(crate) mod link_picker;

pub(crate) use text::UiTextExt;

pub(crate) mod source_block;
