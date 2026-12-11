#[cfg(not(target_os = "ios"))]
pub(crate) mod agenda;
#[cfg(not(target_os = "ios"))]
pub mod app;
#[cfg(not(target_os = "ios"))]
mod babel;
#[cfg(not(target_os = "ios"))]
pub mod command;
pub(crate) mod components;
pub mod document;
pub(crate) mod document_preview;
#[cfg(not(target_os = "ios"))]
pub mod editor;
#[cfg(not(target_os = "ios"))]
pub mod export;
#[cfg(not(target_os = "ios"))]
pub mod file_manager;
#[cfg(not(target_os = "ios"))]
pub mod file_watcher;
pub mod i18n;
#[cfg(not(target_os = "ios"))]
pub mod input;
#[cfg(not(target_os = "ios"))]
pub mod keymap;
pub(crate) mod links;
mod math;
pub mod minimap;
mod motion;
#[cfg(not(target_os = "ios"))]
pub mod navigation;
pub(crate) mod org_semantic;
pub mod org_syntax;
pub mod perf_tracing;
pub(crate) mod plot;
pub mod preview;
pub mod recent_documents;
pub mod search;
pub mod settings;
mod syntax_highlighting;
pub mod theme;
pub mod typography;
pub mod typst_runtime;
#[cfg(not(target_os = "ios"))]
pub mod window_state;

#[cfg(target_os = "ios")]
pub mod ios;
