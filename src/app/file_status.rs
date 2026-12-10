//! Shared file-row presentation. Keyboard selection is owned by each picker.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::WorkspaceWindow;
use crate::{
    components::UiTextExt,
    document::DocumentSession,
    file_manager::{
        FileResourceId,
        git::{Change, GitChange, GitSnapshot},
    },
    i18n::Language,
    theme::current_theme,
    typography::ui_px,
};
use gpui::{App, Context, Div, FontWeight, SharedString, Window, div, prelude::*, rgb};

#[derive(Clone, Default)]
pub(super) struct FileStatus {
    document: Option<DocumentMarks>,
    pub git: Option<GitChange>,
}

#[derive(Clone, Copy)]
struct DocumentMarks {
    current: bool,
    dirty: bool,
}

pub(super) struct FileRows {
    by_path: HashMap<PathBuf, DocumentMarks>,
    by_resource: HashMap<FileResourceId, DocumentMarks>,
    git: Arc<GitSnapshot>,
}

impl FileRows {
    pub(super) fn status(&self, path: &Path, resource: Option<FileResourceId>) -> FileStatus {
        let document = self
            .by_path
            .get(path)
            .or_else(|| self.by_resource.get(&resource?))
            .copied();
        FileStatus {
            document,
            git: self.git.change(path).cloned(),
        }
    }

    pub(super) fn entry(&self, entry: &crate::file_manager::FileEntry) -> FileStatus {
        self.status(&entry.path, entry.document_resource())
    }
}

impl WorkspaceWindow {
    fn document_marks(&self, session: &gpui::Entity<DocumentSession>, cx: &App) -> DocumentMarks {
        DocumentMarks {
            current: self.document_session() == Some(session),
            dirty: session.read(cx).is_dirty(),
        }
    }

    pub(super) fn open_document_status(
        &self,
        session: &gpui::Entity<DocumentSession>,
        cx: &App,
    ) -> FileStatus {
        FileStatus {
            document: Some(self.document_marks(session, cx)),
            git: session
                .read(cx)
                .file_path()
                .and_then(|p| self.git_change(p)),
        }
    }

    pub(super) fn file_rows(&self, cx: &App) -> FileRows {
        let mut by_path = HashMap::new();
        let mut by_resource = HashMap::new();
        for session in self.buffer_sessions() {
            let doc = session.read(cx);
            let Some(path) = doc.file_path().and_then(|p| std::path::absolute(p).ok()) else {
                continue;
            };
            let marks = self.document_marks(&session, cx);
            if let Some(id) = doc.sync_state().disk_resource() {
                by_resource.entry(id).or_insert(marks);
            }
            by_path.insert(path, marks);
        }
        FileRows {
            by_path,
            by_resource,
            git: self.file_manager.git_snapshot().clone(),
        }
    }

    pub(super) fn git_change(&self, path: &Path) -> Option<GitChange> {
        self.file_manager.git_snapshot().change(path).cloned()
    }
}

impl FileStatus {
    pub(super) fn is_open(&self) -> bool {
        self.document.is_some()
    }
    pub(super) fn is_current(&self) -> bool {
        self.document.is_some_and(|d| d.current)
    }
    pub(super) fn is_dirty(&self) -> bool {
        self.document.is_some_and(|d| d.dirty)
    }

    pub(super) fn from_git(git: Option<GitChange>) -> Self {
        Self {
            document: None,
            git,
        }
    }

    pub fn check(&self) -> Div {
        div()
            .w(ui_px(12.))
            .flex_none()
            .flex()
            .justify_center()
            .when(self.is_current(), |slot| slot.child("✓"))
    }

    pub fn filename(&self, text: impl IntoElement, emphasize_open: bool) -> Div {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(ui_px(5.))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .when(emphasize_open && self.is_open(), |v| {
                        v.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(text),
            )
            .when(self.is_dirty(), |v| {
                v.child(div().flex_none().text_size(ui_px(11.)).child("●"))
            })
    }

    pub fn badge(&self, selected_ink: Option<u32>) -> Option<Div> {
        let change = self.git.as_ref()?;
        let theme = current_theme();
        let (label, color) = match change.kind {
            Change::Modified => ("M", theme.warning),
            Change::Added => ("A", theme.success),
            Change::Renamed => ("R", theme.info),
            Change::Untracked => return None,
            Change::Deleted => ("D", theme.error),
            Change::Conflict => ("!", theme.error),
        };
        Some(
            div()
                .flex_none()
                .text_size(ui_px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(selected_ink.unwrap_or(color)))
                .child(label),
        )
    }

    pub fn label(&self, name: &str, lang: Language) -> SharedString {
        let mut parts = vec![name];
        if self.is_current() {
            parts.push(lang.text("files.state.current"))
        } else if self.is_open() {
            parts.push(lang.text("files.state.open"))
        }
        if self.is_dirty() {
            parts.push(lang.text("files.state.unsaved"))
        }
        let original;
        if let Some(g) = &self.git {
            parts.push(lang.text(match g.kind {
                Change::Added => "files.git.added",
                Change::Modified => "files.git.modified",
                Change::Deleted => "files.git.deleted",
                Change::Renamed => "files.git.renamed",
                Change::Untracked => "files.git.untracked",
                Change::Conflict => "files.git.conflict",
            }));
            if let Some(from) = &g.original {
                original = from.to_string_lossy();
                parts.push(&original)
            }
            if !matches!(g.kind, Change::Untracked | Change::Conflict) {
                if g.staged {
                    parts.push(lang.text("files.git.staged"))
                }
                if g.unstaged {
                    parts.push(lang.text("files.git.unstaged"))
                }
            }
        }
        parts.join(" · ").into()
    }
}

pub(super) struct FileHint(pub SharedString);
impl gpui::Render for FileHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = current_theme();
        div()
            .debug_selector(|| "file-tree-hint".into())
            .max_w(ui_px(440.))
            .px(ui_px(10.))
            .py(ui_px(6.))
            .rounded_md()
            .shadow_md()
            .bg(rgb(theme.elevated))
            .text_color(rgb(theme.foreground))
            .text_size(ui_px(12.))
            .child_text(self.0.clone())
    }
}
