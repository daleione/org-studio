use super::*;
use crate::app::native_input::{InputConfig, InputEvent, NativeInput};
use crate::{
    app::{file_status::FileStatus, name_match::NameQuery},
    file_manager::FileEntry,
};
use gpui::{AppContext, Window};

pub(super) struct Candidate {
    pub name: String,
    pub status: FileStatus,
    pub target: PickerTarget,
}

pub(super) enum PickerTarget {
    Document {
        id: DocumentId,
        path: Option<PathBuf>,
    },
    File(PathBuf),
    Heading {
        entry: crate::document::OutlineEntry,
        breadcrumb: String,
    },
}

impl Candidate {
    pub(super) fn path(&self) -> Option<&Path> {
        match &self.target {
            PickerTarget::Document { path, .. } => path.as_deref(),
            PickerTarget::File(path) => Some(path),
            PickerTarget::Heading { .. } => None,
        }
    }

    pub(super) fn document_id(&self) -> Option<DocumentId> {
        match self.target {
            PickerTarget::Document { id, .. } => Some(id),
            _ => None,
        }
    }
}

fn shortcut_number(key: &str) -> Option<usize> {
    match key.as_bytes() {
        [digit @ b'0'..=b'9'] => Some((digit - b'0') as usize),
        _ => None,
    }
}

impl WorkspaceWindow {
    pub(in crate::app) fn extend_picker_git_directories(
        &self,
        dirs: &mut std::collections::HashSet<PathBuf>,
        cx: &App,
    ) {
        let intent = match &self.buffers.panel {
            Some(Panel::Picker(p)) => Some(p.intent),
            _ => None,
        };
        if matches!(intent, Some(PickerIntent::Close | PickerIntent::Switch))
            || self.file_overview_is_open()
        {
            dirs.extend(
                self.buffer_sessions()
                    .filter_map(|s| s.read(cx).file_path()?.parent().map(Path::to_owned)),
            );
        }
        if intent == Some(PickerIntent::Switch) {
            dirs.extend(
                self.recent_documents
                    .iter()
                    .filter_map(|r| r.path.parent().map(Path::to_owned)),
            );
        }
    }

    /// Consume picker shortcuts before global editor actions such as Cmd-1/2/3.
    pub fn intercept_quick_open_shortcuts(
        event: &gpui::KeystrokeEvent,
        window: &mut Window,
        cx: &mut App,
    ) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if !modifiers.platform || modifiers.alt || modifiers.shift {
            return;
        }
        let Some(number) = shortcut_number(key) else {
            return;
        };
        let Some(workspace) = window.root::<Self>().flatten() else {
            return;
        };
        if !matches!(&workspace.read(cx).buffers.panel, Some(Panel::Picker(p)) if p.intent == PickerIntent::Switch)
        {
            return;
        }
        workspace.update(cx, |this, cx| {
            if this.buffers.input_composing(cx) {
                return;
            }
            this.pick_buffer_number(number, cx);
        });
        // Even a missing candidate must not fall through to a display-mode shortcut.
        cx.stop_propagation();
    }

    fn pick_buffer_number(&mut self, number: usize, cx: &mut Context<Self>) {
        let index = if number == 0 { 9 } else { number - 1 };
        if index < self.buffer_candidates(cx).len() {
            if let Some(Panel::Picker(p)) = &mut self.buffers.panel {
                p.selected = index;
            }
            self.accept_buffer_picker(cx);
        }
    }

    pub(crate) fn open_buffer_picker(&mut self, intent: PickerIntent, cx: &mut Context<Self>) {
        self.close_command_line(cx);
        if self.buffer_busy() {
            return;
        }
        self.end_prefix(cx);
        self.dismiss_buffer_panel(cx);
        let return_search = self.search_is_open();
        self.status.dismiss_popover();
        self.buffers.cycle.clear();
        self.buffers.pane = self.document_workspace.active_pane;
        self.buffers.outgoing = None;
        let placeholder = self.buffer_text("筛选文件名…", "Filter documents…");
        let input = cx.new(|cx| {
            NativeInput::new(
                InputConfig {
                    id: "buffer-query",
                    placeholder: placeholder.into(),
                    outlined: intent != PickerIntent::Switch,
                    font_size: 13.,
                    command: |key, m, _| {
                        matches!(key, "escape" | "enter" | "up" | "down")
                            || m.control
                                && (matches!(key, "g" | "n" | "p")
                                    || shortcut_number(key).is_some())
                    },
                    ..InputConfig::default()
                },
                cx,
            )
        });
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            match event {
                InputEvent::Changed(_) => {
                    if let Some(Panel::Picker(p)) = &mut this.buffers.panel {
                        p.selected = 0;
                        p.pending_confirm = false;
                        p.message = None;
                    }
                    this.refresh_file_candidates(cx);
                    this.buffers.scroll.scroll_to_item(0);
                }
                InputEvent::Command { key, modifiers } => match key.as_str() {
                    "escape" | "g" if key == "escape" || modifiers.control => {
                        this.cancel_buffer_panel(cx)
                    }
                    "enter" => this.accept_buffer_picker(cx),
                    "up" | "p" => this.step_buffer_picker(-1, cx),
                    "down" | "n" => this.step_buffer_picker(1, cx),
                    digit if modifiers.control && matches!(&this.buffers.panel, Some(Panel::Picker(p)) if p.intent == PickerIntent::Switch) => {
                        if let Some(number) = shortcut_number(digit) {
                            this.pick_buffer_number(number, cx);
                        }
                    }
                    _ => {}
                },
                InputEvent::MetricsChanged => {}
            }
            cx.notify();
        });
        self.buffers.panel = Some(Panel::Picker(Picker {
            intent,
            input,
            _subscription: subscription,
            directory: None,
            file_candidates: Vec::new(),
            filter_task: None,
            selected: 0,
            pending_confirm: false,
            message: None,
            return_search,
            markdown: false,
        }));
        self.buffers.focus_pending = true;
        self.cancel_pending_document_focus(cx);
        self.buffers.scroll = gpui::ScrollHandle::default();
        self.buffers.scroll.scroll_to_item(0);
        if intent == PickerIntent::File {
            let directory = self
                .document_session()
                .and_then(|s| s.read(cx).file_path().and_then(|p| p.parent()))
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
                .unwrap_or_default();
            self.enter_picker_directory(directory, cx);
        } else {
            self.sync_file_directory_watches(cx);
        }
        cx.notify();
    }

    pub(super) fn buffer_candidates(&self, cx: &App) -> Vec<Candidate> {
        let Some(Panel::Picker(p)) = &self.buffers.panel else {
            return Vec::new();
        };
        let query = &p.input.read(cx).text;
        if p.intent == PickerIntent::File {
            let files = self.file_rows(cx);
            return p
                .file_candidates
                .iter()
                .map(|entry| Candidate {
                    name: if entry.metadata.target_type.is_some_and(|t| t.is_dir()) {
                        format!("{}/", entry.display_name)
                    } else {
                        entry.display_name.to_string()
                    },
                    status: files.entry(entry),
                    target: PickerTarget::File(entry.path.to_path_buf()),
                })
                .collect();
        }
        if p.intent == PickerIntent::Switch
            && let Some(query) = query.trim_start().strip_prefix('@')
        {
            return self.heading_candidates(query, cx);
        }
        let mut items = self
            .buffer_sessions()
            .map(|session| {
                let s = session.read(cx);
                Candidate {
                    name: s.display_name(),
                    status: self.open_document_status(&session, cx),
                    target: PickerTarget::Document {
                        id: s.id(),
                        path: s.file_path().map(Path::to_owned),
                    },
                }
            })
            .collect::<Vec<_>>();
        if p.intent == PickerIntent::Switch {
            items.extend(
                self.recent_documents
                    .iter()
                    .filter(|r| self.buffer_for_path(&r.path, cx).is_none())
                    .map(|r| Candidate {
                        name: r
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        status: FileStatus::from_git(self.git_change(&r.path)),
                        target: PickerTarget::File(r.path.clone()),
                    }),
            );
        }
        let query = NameQuery::new(query.trim());
        let mut scored = items
            .into_iter()
            .filter_map(|c| {
                query
                    .score(
                        &c.name,
                        &c.path().map(Path::to_string_lossy).unwrap_or_default(),
                    )
                    .map(|score| (score, c))
            })
            .collect::<Vec<_>>();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored.into_iter().map(|(_, c)| c).collect()
    }

    fn heading_candidates(&self, query: &str, cx: &App) -> Vec<Candidate> {
        if self.document_session().is_none() {
            return Vec::new();
        }
        let pane = self.document_workspace.active_pane;
        let entries = match self.document_workspace.active_surface() {
            crate::app::PaneSurface::Editor => self
                .editor(pane)
                .map(|editor| editor.read(cx).outline_entries(cx))
                .unwrap_or_default(),
            // Source offsets require the preview of the same revision.
            crate::app::PaneSurface::Reading if self.latest_preview_is_current(cx) => self
                .reading_panel_for(pane)
                .map(|panel| panel.read(cx).document().outline_entries())
                .unwrap_or_default(),
            crate::app::PaneSurface::Reading => Vec::new(),
        };
        let query = NameQuery::new(query.trim());
        let mut parents: Vec<(u16, String)> = Vec::new();
        let mut matches = Vec::new();
        for heading in entries {
            while parents
                .last()
                .is_some_and(|(level, _)| *level >= heading.level)
            {
                parents.pop();
            }
            let path = parents
                .iter()
                .map(|(_, title)| title.as_str())
                .collect::<Vec<_>>()
                .join(" › ");
            let name = heading.title.to_string();
            parents.push((heading.level, name.clone()));
            if let Some(score) = query.score(&name, &path) {
                matches.push((
                    score,
                    Candidate {
                        name,
                        status: FileStatus::default(),
                        target: PickerTarget::Heading {
                            entry: heading,
                            breadcrumb: path,
                        },
                    },
                ));
            }
        }
        matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        matches.into_iter().map(|(_, item)| item).collect()
    }

    pub(crate) fn step_buffer_picker(&mut self, step: i32, cx: &mut Context<Self>) {
        let len = self.buffer_candidates(cx).len();
        if len == 0 {
            return;
        }
        if let Some(Panel::Picker(p)) = &mut self.buffers.panel {
            p.selected = (p.selected as i32 + step).rem_euclid(len as i32) as usize;
            self.buffers.scroll.scroll_to_item(p.selected);
        }
        cx.notify();
    }

    pub(crate) fn accept_buffer_picker(&mut self, cx: &mut Context<Self>) {
        let candidates = self.buffer_candidates(cx);
        let Some(Panel::Picker(p)) = &self.buffers.panel else {
            return;
        };
        let intent = p.intent;
        if p.filter_task.is_some()
            || p.directory
                .as_ref()
                .is_some_and(|dir| self.file_manager.directories().is_loading(dir))
        {
            return;
        }
        let mut value = p.input.read(cx).text.trim().to_owned();
        if intent != PickerIntent::New
            && let Some(c) = candidates.get(p.selected)
        {
            match &c.target {
                PickerTarget::Heading { entry, .. } => {
                    let target = self
                        .document_session()
                        .and_then(|s| s.read(cx).map_range_to_current(entry.source).ok());
                    if let Some(target) = target {
                        self.dismiss_buffer_panel(cx);
                        self.navigate_to_source(target.range.start, cx);
                    }
                }
                PickerTarget::Document { id, .. } => {
                    if intent == PickerIntent::Close {
                        self.request_close_buffer(*id, cx);
                    } else {
                        self.activate_buffer(*id, cx);
                    }
                }
                PickerTarget::File(path) if path.is_dir() => {
                    self.enter_picker_directory(path.clone(), cx)
                }
                PickerTarget::File(path) => {
                    self.dismiss_buffer_panel(cx);
                    self.open(path.clone(), cx);
                }
            }
            return;
        }
        if (value.is_empty() && intent != PickerIntent::New)
            || matches!(intent, PickerIntent::Close | PickerIntent::Switch)
        {
            return;
        }
        if intent == PickerIntent::File {
            let path = p.resolve_file_input(&value);
            if path.is_file() {
                self.dismiss_buffer_panel(cx);
                self.open(path, cx);
                return;
            }
            if path.exists() {
                let message = self
                    .buffer_text("请输入文件路径", "Enter a file path")
                    .to_owned();
                if let Some(Panel::Picker(p)) = &mut self.buffers.panel {
                    p.message = Some(message);
                }
                return;
            }
        }
        if !p.pending_confirm && intent != PickerIntent::New {
            if let Some(Panel::Picker(p)) = &mut self.buffers.panel {
                p.pending_confirm = true;
            }
            cx.notify();
            return;
        }
        let markdown = p.markdown;
        if value.is_empty() && intent == PickerIntent::New {
            let document = self.prepare_draft(markdown, cx);
            self.activate_prepared_draft(document, cx);
            return;
        }
        if intent == PickerIntent::New && markdown && Path::new(&value).extension().is_none() {
            value.push_str(".md");
        }
        self.create_buffer(
            value.clone(),
            (intent == PickerIntent::File).then(|| p.resolve_file_input(&value)),
            cx,
        );
    }

    pub(crate) fn dismiss_buffer_panel(&mut self, cx: &mut Context<Self>) {
        // A committed card save keeps its owner until completion, including
        // when navigation parks the document or leaves the overview.
        if self.buffers.review().is_some_and(|r| r.inline && r.running) {
            return;
        }
        if let Some(panel) = self.buffers.panel.take() {
            self.buffers.outgoing = match panel {
                Panel::Review(review) if !review.inline => {
                    Some(OutgoingPanel::Review(Box::new(review)))
                }
                // Drop the input subscription immediately; only review content is retained.
                Panel::Picker(_) => Some(OutgoingPanel::Picker),
                Panel::Review(_) => None,
            };
            self.buffers.focus_pending = false;
            self.sync_file_directory_watches(cx);
            cx.notify();
        }
    }

    pub(crate) fn cancel_buffer_panel(&mut self, cx: &mut Context<Self>) {
        let search = matches!(&self.buffers.panel, Some(Panel::Picker(p)) if p.return_search);
        self.dismiss_buffer_panel(cx);
        if search {
            self.focus_search_input(cx);
        } else if self.file_overview_is_open() {
            self.focus_file_overview(cx);
        } else {
            self.request_document_focus(cx);
        }
    }

    pub(crate) fn buffer_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_navigation_location(cx);
        self.ensure_buffer_watch(cx);
        if self.buffers.review().is_some_and(|review| !review.inline)
            && self.file_overview_is_open()
        {
            self.close_file_overview_now(window, cx);
        }
        let placeholder = match &self.buffers.panel {
            Some(Panel::Picker(p)) if p.intent == PickerIntent::File => {
                self.buffer_text("文件路径…", "File path…")
            }
            Some(Panel::Picker(p)) if p.intent == PickerIntent::New => {
                self.buffer_text("文档名称…", "Document name…")
            }
            Some(Panel::Picker(p)) if p.intent == PickerIntent::Switch => self.buffer_text(
                "搜索文件名或路径 · @ 搜索标题…",
                "Find file or path · @ headings…",
            ),
            _ => self.buffer_text("筛选文件名…", "Filter documents…"),
        };
        if let Some(Panel::Picker(p)) = &self.buffers.panel {
            p.input.update(cx, |i, cx| {
                if i.config.placeholder.as_ref() != placeholder {
                    i.config.placeholder = placeholder.into();
                    cx.notify();
                }
            });
        }
        if self.buffers.focus_pending {
            self.buffers.focus_pending = false;
            if let Some(Panel::Picker(p)) = &self.buffers.panel {
                p.input.read(cx).focus.clone().focus(window, cx);
            } else if let Some(review) = self.buffers.review() {
                if !review.inline || self.file_overview_is_open() {
                    review.focus(review.default_control()).focus(window, cx);
                }
            } else if let Some(focus) = &self.focus_handle {
                focus.focus(window, cx);
            }
        }
    }

    pub(crate) fn buffer_shell_request(
        &mut self,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<crate::app::status_line::shell::ShellRequest> {
        if self.buffers.review().is_some_and(|review| review.inline) {
            return None;
        }
        if self.buffers.panel.is_none() && !self.buffers.returning() {
            return None;
        }
        let viewport = f32::from(window.viewport_size().width);
        let has_document = self.content_route == crate::app::ContentRoute::Document
            && self.state.ready().is_some();
        let pane_width = if !has_document {
            viewport
        } else {
            self.status_pane_width(viewport, self.buffers.pane, cx)
        };
        let available = (pane_width - 2. * crate::app::status_line::FLOATING_STATUS_INSET).max(1.);
        self.buffers.available = available;
        self.buffers.height = (f32::from(window.viewport_size().height) - 100.).clamp(150., 410.);
        let target = if self.buffers.panel.is_some() {
            let (width, height) = match &self.buffers.panel {
                Some(Panel::Picker(p)) if p.intent == PickerIntent::New => {
                    (560., if available < 420. { 92. } else { 60. })
                }
                Some(Panel::Picker(p)) if p.intent == PickerIntent::Switch => {
                    (760., self.buffers.height.min(310.))
                }
                Some(Panel::Review(review)) => review.panel_size(
                    available,
                    (f32::from(window.viewport_size().height)
                        - crate::app::TITLEBAR_HEIGHT
                        - 2. * crate::app::status_line::FLOATING_STATUS_BOTTOM)
                        .max(1.),
                ),
                _ => (650., self.buffers.height),
            };
            crate::app::status_line::shell::ShellShape {
                width: available.min(width),
                height,
                expansion_height: 0.,
                content_opacity: 1.,
            }
        } else {
            crate::app::status_line::shell::ShellShape::status(available)
        };
        Some(crate::app::status_line::shell::ShellRequest {
            kind: crate::app::status_line::shell::ShellKind::Buffers,
            pane: self.buffers.pane,
            target,
            available,
            returning: self.buffers.returning(),
            resize: crate::app::status_line::shell::ResizePolicy::Animated,
        })
    }

    pub(in crate::app) fn file_picker_directory(&self) -> Option<&Path> {
        let Panel::Picker(p) = self.buffers.panel.as_ref()? else {
            return None;
        };
        p.directory.as_deref()
    }

    fn enter_picker_directory(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        let Some(Panel::Picker(p)) = &self.buffers.panel else {
            return;
        };
        p.input.update(cx, |input, cx| {
            input.sync(&format!("{}/", directory.display()), cx)
        });
        self.load_picker_directory(directory, cx);
    }

    fn refresh_file_candidates(&mut self, cx: &mut Context<Self>) {
        let Some(Panel::Picker(p)) = &self.buffers.panel else {
            return;
        };
        if p.intent != PickerIntent::File {
            return;
        }
        let value = &p.input.read(cx).text;
        let mut directory = p.resolve_file_input(value);
        if !value.ends_with('/') {
            directory.pop();
        }
        self.load_picker_directory(directory, cx);
    }

    fn load_picker_directory(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        let Some(Panel::Picker(p)) = &mut self.buffers.panel else {
            return;
        };
        if p.directory.as_ref() != Some(&directory) {
            p.selected = 0;
            p.directory = Some(directory.clone());
            self.sync_file_directory_watches(cx);
        }
        let retry = self.file_manager.directories().error(&directory).is_some();
        self.request_file_directory(directory.clone(), retry, cx);
        self.update_file_picker_candidates(&directory, cx);
    }

    pub(in crate::app) fn update_file_picker_candidates(
        &mut self,
        directory: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(Panel::Picker(p)) = &mut self.buffers.panel else {
            return;
        };
        if p.directory.as_deref() != Some(directory) {
            return;
        }
        // Replacing or closing the picker drops its previous filtering task.
        p.filter_task = None;
        p.file_candidates.clear();
        let store = self.file_manager.directories();
        let Some(snapshot) = store
            .snapshot(directory)
            .filter(|_| store.is_current(directory))
        else {
            return;
        };
        let entries = Arc::clone(&snapshot.entries);
        let text = &p.input.read(cx).text;
        let query = text.rsplit('/').next().unwrap_or("").to_owned();
        let matches = cx.background_spawn(async move { matching_files(&entries, &query) });
        p.filter_task = Some(cx.spawn(async move |this, cx| {
            let candidates = matches.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Panel::Picker(p)) = &mut this.buffers.panel {
                    p.selected = p.selected.min(candidates.len().saturating_sub(1));
                    p.file_candidates = candidates;
                    p.filter_task = None;
                    cx.notify();
                }
            });
        }));
    }
}

fn matching_files(entries: &[Arc<FileEntry>], query: &str) -> Vec<Arc<FileEntry>> {
    let show_hidden = !query.is_empty();
    let query = NameQuery::new(query.trim());
    let mut matches = entries
        .iter()
        .filter_map(|entry| {
            let target = entry.metadata.target_type?;
            if entry.metadata.hidden && !show_hidden {
                return None;
            }
            if !target.is_dir()
                && !(target.is_file() && crate::preview::supports_document_path(&entry.path))
            {
                return None;
            }
            let name = &entry.display_name;
            let score = query.score(name, "")?;
            Some((
                (
                    !target.is_dir(),
                    std::cmp::Reverse(score),
                    name.to_lowercase(),
                ),
                entry,
            ))
        })
        .collect::<Vec<_>>();
    matches.sort_by(|(a, _), (b, _)| a.cmp(b));
    matches
        .into_iter()
        .map(|(_, entry)| Arc::clone(entry))
        .collect()
}

impl Picker {
    // Keep the native directory when the editable text contains a lossy display name.
    fn resolve_file_input(&self, value: &str) -> PathBuf {
        if let Some(directory) = &self.directory
            && directory.to_str().is_none()
            && let Ok(tail) = Path::new(value).strip_prefix(directory.to_string_lossy().as_ref())
        {
            return directory.join(tail);
        }
        if let Some(tail) = value.strip_prefix("~/") {
            return std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(tail);
        }
        std::env::current_dir().unwrap_or_default().join(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn empty_search_keeps_the_browsed_directory_subscribed(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        git2::Repository::init(temp.path()).unwrap();
        let file = temp.path().join("guide.md");
        std::fs::write(&file, "# Guide").unwrap();
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        workspace.update(cx, |w, cx| {
            w.open_buffer_picker(PickerIntent::File, cx);
            let Some(Panel::Picker(p)) = &w.buffers.panel else {
                unreachable!()
            };
            let query = temp.path().join("absent");
            p.input.update(cx, |input, cx| {
                input.sync(query.to_str().unwrap(), cx);
                cx.emit(InputEvent::Changed(input.text.clone()));
            });
        });
        cx.run_until_parked();
        workspace.update(cx, |w, cx| {
            assert!(w.buffer_candidates(cx).is_empty());
            assert_eq!(
                w.git_change(&file).unwrap().kind,
                crate::file_manager::git::Change::Untracked
            );
            w.dismiss_buffer_panel(cx);
            assert!(w.git_change(&file).is_none());
        });
    }

    #[gpui::test]
    fn filtering_reuses_the_directory_snapshot_and_follows_links(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("pages")).unwrap();
        for name in ["guide.md", ".private.org", "image.png"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        symlink("pages", root.join("shortcut")).unwrap();
        symlink("guide.md", root.join("link.md")).unwrap();
        symlink("missing", root.join("broken.md")).unwrap();
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        workspace.update(cx, |w, cx| {
            w.open_buffer_picker(PickerIntent::File, cx);
            w.enter_picker_directory(root.to_owned(), cx);
        });
        cx.run_until_parked();
        let names = |w: &WorkspaceWindow, cx: &App| {
            w.buffer_candidates(cx)
                .into_iter()
                .map(|c| c.name)
                .collect::<Vec<_>>()
        };
        let snapshot = workspace.update(cx, |w, cx| {
            assert_eq!(names(w, cx), ["pages/", "shortcut/", "guide.md", "link.md"]);
            let store = w.file_manager.directories();
            let snapshot = store.snapshot(root).unwrap().clone();
            let Some(Panel::Picker(p)) = &w.buffers.panel else {
                unreachable!()
            };
            p.input
                .update(cx, |i, cx| i.sync(&format!("{}/.pri", root.display()), cx));
            w.refresh_file_candidates(cx);
            snapshot
        });
        cx.run_until_parked();
        workspace.update(cx, |w, cx| {
            assert_eq!(names(w, cx), [".private.org"]);
            let store = w.file_manager.directories();
            assert!(!store.is_loading(root));
            assert!(Arc::ptr_eq(&snapshot, store.snapshot(root).unwrap()));
        });
    }

    #[gpui::test]
    fn recent_file_and_directory_completion_preserve_native_paths(cx: &mut gpui::TestAppContext) {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let directory = PathBuf::from("/tmp").join(OsString::from_vec(b"notes-\xff".to_vec()));
        let path = directory.join("guide.md");
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        workspace.update(cx, |w, cx| {
            w.recent_documents = vec![crate::recent_documents::RecentDocument {
                path: path.clone(),
                opened_at: 1,
            }];
            w.open_buffer_picker(PickerIntent::Switch, cx);
            let candidates = w.buffer_candidates(cx);
            assert_eq!(candidates[0].path(), Some(path.as_path()));
            w.open_buffer_picker(PickerIntent::File, cx);
            w.enter_picker_directory(directory, cx);
            let Some(Panel::Picker(p)) = &w.buffers.panel else {
                unreachable!()
            };
            assert_eq!(p.resolve_file_input(&path.to_string_lossy()), path);
        });
    }
}
