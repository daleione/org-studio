//! Title-bar navigation projects one shared directory snapshot into filename completions.
mod motion;
mod view;

use motion::Transition;

gpui::actions!(workspace, [ShowDocumentLocation]);

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{WorkspaceWindow, name_match::NameQuery};
use crate::{
    components::native_input::{InputConfig, InputEvent, NativeInput},
    document::DocumentSession,
    file_manager::{EntryId, FileEntry, SortSpec, compare_entries},
};
use gpui::{
    AppContext, Context, Entity, Modifiers, ScrollStrategy, Subscription, UniformListScrollHandle,
    Window,
};

pub(super) struct Location {
    transition: Option<Transition>,
    panel_height: std::rc::Rc<std::cell::Cell<gpui::Pixels>>,
    document: Entity<DocumentSession>,
    source: PathBuf,
    pub(super) directory: PathBuf,
    query: String,
    input: Entity<NativeInput>,
    sorted: Arc<[Arc<FileEntry>]>,
    candidates: Arc<[Arc<FileEntry>]>,
    selected: usize,
    explicit_selection: Option<EntryId>,
    unsupported: bool,
    scroll: UniformListScrollHandle,
    _events: Subscription,
    _activation: Subscription,
}

fn matching_entries(sorted: &Arc<[Arc<FileEntry>]>, query: &str) -> Arc<[Arc<FileEntry>]> {
    if query.is_empty() {
        return Arc::clone(sorted);
    }
    let matcher = NameQuery::new(query);
    let mut matches = sorted
        .iter()
        .filter_map(|entry| {
            let score = matcher.score(&entry.display_name, "")?;
            let exact = entry.os_name.to_str() == Some(query);
            Some(((exact, score), entry))
        })
        .collect::<Vec<_>>();
    // Stable ties retain the directory's natural, folders-first order.
    matches.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    matches
        .into_iter()
        .map(|(_, entry)| Arc::clone(entry))
        .collect()
}

impl Location {
    fn closing(&self) -> bool {
        self.transition.as_ref().is_some_and(|t| t.closing)
    }

    fn reveal(&self, now: std::time::Instant) -> (f32, f32) {
        self.transition
            .as_ref()
            .map_or((1., 1.), |t| t.sample(now).0)
    }

    fn filter(&mut self) {
        self.candidates = matching_entries(&self.sorted, &self.query);
        let explicit = self
            .explicit_selection
            .and_then(|id| self.candidates.iter().position(|entry| entry.id == id));
        if explicit.is_none() {
            self.explicit_selection = None;
            self.unsupported = false;
        }
        self.selected = explicit
            .or_else(|| {
                if self.query.is_empty() {
                    self.candidates
                        .iter()
                        .position(|entry| entry.path.as_ref() == self.source)
                } else {
                    None
                }
            })
            .unwrap_or(0);
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.explicit_selection = Some(self.candidates[index].id);
        self.unsupported = false;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }

    fn replace_input(&self, text: &str, window: &mut Window, cx: &mut Context<WorkspaceWindow>) {
        self.input.update(cx, |input, cx| {
            input.replace_bytes(0..input.text.len(), text, window, cx);
        });
    }

    fn complete_entry(
        &self,
        entry: &FileEntry,
        window: &mut Window,
        cx: &mut Context<WorkspaceWindow>,
    ) {
        let prefix = split_input(&self.input.read(cx).text).0;
        let suffix = if entry.is_directory() { "/" } else { "" };
        self.replace_input(
            &format!("{prefix}{}{suffix}", entry.display_name),
            window,
            cx,
        );
    }

    fn delete_segment(&self, window: &mut Window, cx: &mut Context<WorkspaceWindow>) {
        self.input.update(cx, |input, cx| {
            let (range, replacement) = preceding_segment(&input.text, input.selection.clone());
            if !range.is_empty() || !replacement.is_empty() {
                input.replace_bytes(range, &replacement, window, cx);
            }
        });
    }
}

fn display_path(path: &Path) -> String {
    std::env::home_dir()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.to_string_lossy().into_owned(),
            |rest| {
                Path::new("~")
                    .join(rest)
                    .to_string_lossy()
                    .trim_end_matches('/')
                    .to_owned()
            },
        )
}

fn resolve(base: &Path, value: &str) -> PathBuf {
    // Leave parent components intact for the directory scan to resolve across symlinks.
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| (value == "~").then_some(""))
        && let Some(home) = std::env::home_dir()
    {
        return home.join(rest.trim_start_matches('/'));
    }
    base.join(value)
}

fn split_input(value: &str) -> (&str, &str) {
    value.split_at(value.rfind('/').map_or(0, |i| i + 1))
}

fn preceding_segment(text: &str, selection: Range<usize>) -> (Range<usize>, String) {
    if !selection.is_empty() {
        return (selection, String::new());
    }
    let left = &text[..selection.start];
    if left == "~/"
        && let Some(home) = std::env::home_dir()
        && let Some(parent) = home.parent()
    {
        return (
            0..selection.end,
            format!("{}/", parent.display()).replace("//", "/"),
        );
    }
    if left == "/" {
        return (selection, String::new());
    }
    let (prefix, _) = split_input(left.trim_end_matches('/'));
    (prefix.len()..selection.end, String::new())
}

fn path_command(key: &str, modifiers: Modifiers, _: bool) -> bool {
    (modifiers == Modifiers::default() && matches!(key, "up" | "down" | "tab" | "enter" | "escape"))
        || modifiers == Modifiers::control() && key == "h"
}

impl WorkspaceWindow {
    pub(super) fn location_is_open(&self) -> bool {
        self.document_location
            .as_ref()
            .is_some_and(|s| !s.closing())
    }

    pub(super) fn finish_location_opening(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.document_location.as_mut().filter(|s| !s.closing())
            && s.transition.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn open_title_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .document_session()
            .is_some_and(|doc| doc.read(cx).is_draft())
        {
            self.open_document_name(window, cx);
        } else {
            self.open_document_location(window, cx);
        }
    }

    pub(super) fn open_document_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.document_name_available(cx) || self.location_is_open() {
            return;
        }
        let Some(document) = self.document_session().cloned() else {
            return;
        };
        let Some(source) = document
            .read(cx)
            .file_path()
            .and_then(|p| std::path::absolute(p).ok())
        else {
            return;
        };
        let Some(directory) = source.parent().map(Path::to_owned) else {
            return;
        };
        self.cancel_document_name(cx);
        self.prepare_title_input(cx);
        let value = display_path(&source);
        let input = cx.new(|cx| {
            let mut input = NativeInput::new(
                InputConfig {
                    id: "document-location-input",
                    font_size: 13.,
                    command: path_command,
                    ..Default::default()
                },
                cx,
            );
            input.sync(&value, cx);
            input
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Changed(value) => this.filter_location(value, cx),
            InputEvent::Command { key, .. } => this.location_command(key, window, cx),
            InputEvent::MetricsChanged => {}
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.close_document_location(true, cx);
            }
        });
        window.focus(&input.read(cx).focus.clone(), cx);
        let now = cx.background_executor().now();
        let (from, panel_height) = self.document_location.as_ref().map_or_else(
            || ((0., 0.), Default::default()),
            |s| (s.reveal(now), s.panel_height.clone()),
        );
        self.document_location = Some(Location {
            transition: Some(Transition::new(now, from, false)),
            panel_height,
            document,
            source,
            directory,
            query: String::new(),
            input,
            sorted: Arc::from([]),
            candidates: Arc::from([]),
            selected: 0,
            explicit_selection: None,
            unsupported: false,
            scroll: UniformListScrollHandle::new(),
            _events: events,
            _activation: activation,
        });
        self.load_location_directory(cx);
    }

    fn load_location_directory(&mut self, cx: &mut Context<Self>) {
        let Some(location) = &self.document_location else {
            return;
        };
        let directory = location.directory.clone();
        let retry = self.file_manager.directories().error(&directory).is_some();
        self.request_file_directory(directory.clone(), retry, cx);
        self.sync_file_directory_watches(cx);
        self.update_location_candidates(&directory);
        cx.notify();
    }

    fn filter_location(&mut self, value: &str, cx: &mut Context<Self>) {
        let Some(location) = &mut self.document_location else {
            return;
        };
        if location.closing() {
            return;
        }
        location.transition = None;
        let (directory, fragment) = split_input(value);
        let directory = resolve(location.source.parent().unwrap(), directory);
        fragment.clone_into(&mut location.query);
        location.explicit_selection = None;
        if location.directory != directory {
            location.directory = directory;
            self.load_location_directory(cx);
        } else {
            location.filter();
            cx.notify();
        }
    }

    pub(super) fn update_location_candidates(&mut self, directory: &Path) {
        let Some(s) = self
            .document_location
            .as_mut()
            .filter(|s| !s.closing() && s.directory == directory)
        else {
            return;
        };
        let store = self.file_manager.directories();
        let snapshot = store
            .snapshot(directory)
            .filter(|_| store.error(directory).is_none());
        let mut entries = snapshot
            .map(|snapshot| snapshot.entries.to_vec())
            .unwrap_or_default();
        entries.sort_unstable_by(|a, b| compare_entries(a, b, SortSpec::default()));
        s.sorted = entries.into();
        s.filter();
    }

    fn location_command(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.document_location.as_mut() else {
            return;
        };
        if s.closing() {
            return;
        }
        if key != "escape" {
            s.transition = None;
            cx.notify();
        }
        match key {
            "escape" => self.dismiss_location(true, cx),
            "h" => s.delete_segment(window, cx),
            "up" | "down" if !s.candidates.is_empty() => {
                let step = if key == "up" { -1 } else { 1 };
                s.select(
                    s.selected
                        .saturating_add_signed(step)
                        .min(s.candidates.len() - 1),
                );
                cx.notify();
            }
            "tab" => {
                if let Some(entry) = s.candidates.get(s.selected) {
                    s.complete_entry(entry, window, cx);
                }
            }
            "enter" => {
                let value = &s.input.read(cx).text;
                if s.explicit_selection.is_none()
                    && (value == "~" || matches!(split_input(value).1, "." | ".."))
                {
                    let path = resolve(s.source.parent().unwrap(), value);
                    let text = format!("{}/", display_path(&path).trim_end_matches('/'));
                    s.replace_input(&text, window, cx);
                } else if let Some(entry) = s.candidates.get(s.selected).cloned() {
                    self.activate_location_entry(&entry, window, cx);
                } else if self
                    .file_manager
                    .directories()
                    .error(&s.directory)
                    .is_some()
                {
                    self.load_location_directory(cx);
                }
            }
            _ => {}
        }
    }

    fn activate_location_entry(
        &mut self,
        entry: &FileEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = &mut self.document_location else {
            return;
        };
        if entry.is_directory() {
            s.complete_entry(entry, window, cx);
        } else if crate::preview::supports_workspace_path(&entry.path) {
            let path = entry.path.to_path_buf();
            let same = path == s.source;
            self.close_document_location(same, cx);
            if !same {
                self.open(path, cx);
            }
        } else {
            if let Some(index) = s.candidates.iter().position(|e| e.id == entry.id) {
                s.select(index);
            }
            s.unsupported = true;
            cx.notify();
        }
    }

    fn dismiss_location(&mut self, restore_focus: bool, cx: &mut Context<Self>) {
        let Some(s) = self.document_location.as_mut().filter(|s| !s.closing()) else {
            return;
        };
        let now = cx.background_executor().now();
        s.transition = Some(Transition::new(now, s.reveal(now), true));
        self.sync_file_directory_watches(cx);
        if restore_focus {
            self.request_document_focus(cx);
        }
        cx.notify();
    }

    pub(super) fn close_document_location(&mut self, restore: bool, cx: &mut Context<Self>) {
        if self.document_location.take().is_some() {
            self.sync_file_directory_watches(cx);
            if restore {
                self.request_document_focus(cx);
            }
            cx.notify();
        }
    }

    pub(super) fn document_location_tick(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(s) = &self.document_location else {
            return;
        };
        if self.document_session() != Some(&s.document)
            || !self.document_name_available(cx)
            || self.document_name.is_open()
            || (!s.closing() && !s.input.read(cx).focus.is_focused(window))
            || self.buffers.panel.is_some()
            || self.search_is_open()
            || self.command_line_is_open()
        {
            self.close_document_location(false, cx);
            return;
        }
        let Some(transition) = &s.transition else {
            return;
        };
        if !s.closing() && s.input.read(cx).is_composing() {
            self.finish_location_opening(cx);
        } else if transition.sample(cx.background_executor().now()).1 {
            window.request_animation_frame();
        } else if transition.closing {
            self.document_location = None;
        } else {
            self.document_location.as_mut().unwrap().transition = None;
        }
    }
}

#[cfg(test)]
mod tests;
