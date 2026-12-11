mod presentation;

use super::command::ReaderCommand;
use super::library::{Library, Position, Reference, SIZES};
use crate::document::{ByteOffset, ByteRange, OutlineEntry};
use crate::i18n::Language;
use crate::preview::ReadingPreviewPanel;
use crate::typography::ContentFontSize;
use gpui::{App, AppContext, Context, Entity, Subscription, Task};
use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

struct Document {
    id: u64,
    file: Reference,
    panel: Entity<ReadingPreviewPanel>,
    outline: Vec<OutlineEntry>,
    _observation: Subscription,
}
struct Anchor {
    offset: ByteOffset,
    inset: gpui::Pixels,
}
struct Loading {
    _task: Task<()>,
    cancelled: Arc<AtomicBool>,
}
impl Drop for Loading {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}
struct Find {
    origin: Anchor,
    hits: Arc<[ByteRange]>,
    index: usize,
    cancel: Arc<AtomicBool>,
    job: Option<Task<()>>,
}
impl Drop for Find {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed)
    }
}
pub(super) struct Reader {
    pub(super) library: Library,
    docs: Vec<Document>,
    active: Option<u64>,
    serial: u64,
    pub(super) host: Option<*mut c_void>,
    pub(super) dirty: bool,
    pub(super) reading_links: Option<std::rc::Rc<super::links::ReaderLinks>>,
    pub(super) status_bar: Option<gpui_platform_ios::StatusBarContentStyle>,
    pub(super) sidebar: f32,
    pub(super) top: f32,
    pub(super) message: Option<String>,
    load: Option<Loading>,
    find: Option<Find>,
    checkpoint_deadline: Option<Instant>,
    scale: f32,
    failed: Option<Reference>,
}
impl Default for Reader {
    fn default() -> Self {
        Self {
            library: Library::read(),
            docs: Vec::new(),
            active: None,
            serial: 0,
            host: None,
            dirty: true,
            reading_links: None,
            status_bar: None,
            sidebar: 0.,
            top: 48.,
            message: None,
            load: None,
            find: None,
            checkpoint_deadline: None,
            scale: 1.,
            failed: None,
        }
    }
}
impl Reader {
    fn current(&self) -> Option<&Document> {
        let id = self.active?;
        self.docs.iter().find(|d| d.id == id)
    }
    pub(super) fn active_panel(&self) -> Option<Entity<ReadingPreviewPanel>> {
        Some(self.current()?.panel.clone())
    }
    fn anchor(&self, cx: &App) -> Option<Anchor> {
        let d = self.current()?;
        let (offset, inset) = d.panel.read(cx).top_source_anchor()?;
        Some(Anchor { offset, inset })
    }
    fn position(&self, cx: &App) -> Position {
        let offset = self.anchor(cx).map_or(0, |p| p.offset.0);
        let chapter = self
            .current()
            .and_then(|d| {
                d.outline
                    .iter()
                    .rev()
                    .find(|h| h.source.range.start.0 <= offset)
            })
            .map(|h| h.title.to_string())
            .unwrap_or_default();
        let context = self
            .current()
            .map(|d| Position::excerpt(d.panel.read(cx).document().text.as_ref(), offset))
            .unwrap_or_default();
        Position {
            offset,
            chapter,
            context,
        }
    }
    fn checkpoint(&mut self, cx: &App) {
        let position = self.position(cx);
        if let Some(d) = self.current() {
            let file = d.file.clone();
            if let Some(r) = self
                .library
                .recent
                .iter_mut()
                .find(|r| r.file.same_file(&file))
                && r.position.offset != position.offset
            {
                r.position = position;
                self.library.save()
            }
        }
    }
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.notify()
    }
    fn activate(&mut self, id: u64, cx: &mut Context<Self>) {
        self.end_find(true, cx);
        self.checkpoint(cx);
        self.active = Some(id);
        self.message = None;
        self.failed = None;
        if let Some(d) = self.current() {
            self.library.remember(d.file.clone(), self.position(cx));
        }
        self.changed(cx)
    }
    pub(super) fn open_url(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let file = self
            .library
            .recent
            .iter()
            .find(|r| r.file.path == path)
            .map(|r| r.file.clone())
            .unwrap_or_else(|| Reference::from_path(path));
        self.open(file, None, None, cx)
    }
    fn open(
        &mut self,
        file: Reference,
        anchor: Option<String>,
        replacing: Option<Reference>,
        cx: &mut Context<Self>,
    ) {
        self.load = None;
        let previous = replacing.as_ref().unwrap_or(&file);
        let position = self
            .library
            .recent
            .iter()
            .find(|e| e.file.same_file(previous))
            .map(|e| e.position.clone())
            .unwrap_or_default();
        if let Some(id) = self
            .docs
            .iter()
            .find(|d| d.file.same_file(&file))
            .map(|d| d.id)
        {
            if let Some(old) = replacing {
                self.library.recent.retain(|r| !r.file.same_file(&old));
            }
            self.activate(id, cx);
            self.goto_link_anchor(anchor, cx);
            return;
        }
        self.failed = None;
        self.message = None;
        self.changed(cx);
        let request = file.clone();
        let cancelled = Arc::<AtomicBool>::default();
        let flag = cancelled.clone();
        let job = cx.background_executor().spawn(async move {
            request.load(&flag).map(|(reference, doc)| {
                let offset = position.resolve(&doc, &flag);
                (reference, doc, offset)
            })
        });
        let task = cx.spawn(async move |reader, cx| {
            let loaded = job.await;
            let _ = reader.update(cx, |r, cx| {
                r.load = None;
                match loaded {
                    Ok((resolved, doc, offset)) => {
                        let outline = doc.outline_entries();
                        let panel = cx.new(|_| ReadingPreviewPanel::new(Arc::new(doc), 200.));
                        let weak = cx.weak_entity();
                        panel
                            .read(cx)
                            .list_state()
                            .set_scroll_handler(move |_, _, cx| {
                                let _ = weak.update(cx, |r, cx| r.scrolled(cx));
                            });
                        let observe = cx.observe(&panel, |_, _, cx| cx.notify());
                        r.serial += 1;
                        let id = r.serial;
                        panel.update(cx, |p, _| {
                            p.set_content_font_size(r.font_size());
                            p.reveal_source_offset(ByteOffset(offset));
                        });
                        r.docs.push(Document {
                            id,
                            file: resolved,
                            panel,
                            outline,
                            _observation: observe,
                        });
                        if let Some(index) = r
                            .library
                            .recent
                            .iter()
                            .position(|e| e.file.same_file(replacing.as_ref().unwrap_or(&file)))
                        {
                            r.library.recent.remove(index);
                        }
                        r.activate(id, cx);
                        r.goto_link_anchor(anchor, cx)
                    }
                    Err(e) => {
                        r.failed = Some(replacing.unwrap_or(file));
                        r.message = Some(e);
                        r.changed(cx)
                    }
                }
            });
        });
        self.load = Some(Loading {
            _task: task,
            cancelled,
        });
    }
    fn scrolled(&mut self, cx: &mut Context<Self>) {
        let mut deadline = Instant::now() + Duration::from_millis(350);
        if self.checkpoint_deadline.replace(deadline).is_some() {
            return;
        }
        if let Some(host) = self.host {
            super::host::scroll_began(host);
        }
        cx.spawn(async move |reader, cx| {
            loop {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let Ok(Some(next)) = reader.update(cx, |r, cx| {
                    if let Some(next) = r.checkpoint_deadline
                        && next > Instant::now()
                    {
                        return Some(next);
                    }
                    r.checkpoint_deadline = None;
                    if r.find.is_none() {
                        r.checkpoint(cx)
                    }
                    if let Some(host) = r.host {
                        super::host::scroll_ended(host, r.anchor(cx).map_or(0, |a| a.offset.0));
                    }
                    None
                }) else {
                    break;
                };
                deadline = next;
            }
        })
        .detach();
    }
    fn goto_link_anchor(&mut self, anchor: Option<String>, cx: &mut Context<Self>) {
        if let (Some(p), Some(anchor)) = (self.active_panel(), anchor) {
            p.update(cx, |p, cx| {
                p.jump_to_destination(&anchor);
                cx.notify()
            });
        }
    }
    fn font_size(&self) -> ContentFontSize {
        ContentFontSize::new(
            (ContentFontSize::DEFAULT as f32 * self.scale * (SIZES[self.library.size] as f32)
                / 100.)
                .round() as u16,
        )
    }
    pub(super) fn apply_preferences(&self, cx: &mut Context<Self>) {
        let theme = match self.library.theme.as_str() {
            "dark" => crate::theme::ThemeMode::Dark,
            "light" => crate::theme::ThemeMode::Light,
            _ => crate::theme::ThemeMode::Auto,
        };
        crate::theme::set_theme_mode(theme);
        let size = self.font_size();
        for d in &self.docs {
            d.panel.update(cx, |p, cx| {
                p.set_content_font_size(size);
                cx.notify()
            });
        }
    }
    pub(super) fn build_link_access(&self, cx: &App) -> Option<super::links::ReaderLinks> {
        let current = self.current()?;
        Some(super::links::ReaderLinks::new(
            current.file.clone(),
            current.panel.read(cx).document().format,
            self.docs
                .iter()
                .map(|doc| &doc.file)
                .chain(self.library.recent.iter().map(|recent| &recent.file))
                .cloned()
                .collect(),
        ))
    }

    pub(super) fn open_link(
        &mut self,
        document: crate::document::DocumentId,
        destination: &str,
        cx: &mut Context<Self>,
    ) {
        use super::links::ReaderLink;
        let Some(panel) = self.active_panel() else {
            return;
        };
        if panel.read(cx).document().document_id != document {
            return;
        }
        let Some(link) = self
            .build_link_access(cx)
            .and_then(|links| links.resolve(destination))
        else {
            return;
        };
        match link {
            ReaderLink::External(url) => cx.open_url(&url),
            ReaderLink::Heading(destination) => {
                if !panel.update(cx, |panel, cx| {
                    let jumped = panel.jump_to_destination(&destination);
                    if jumped {
                        cx.notify();
                    }
                    jumped
                }) {
                    self.message =
                        Some(Language::system().text("reader.action_unavailable").into());
                }
                self.changed(cx);
            }
            ReaderLink::Document { file, anchor } => {
                self.open(file, anchor, None, cx);
            }
        }
    }
    fn search(&mut self, pattern: String, cx: &mut Context<Self>) {
        let Some(panel) = self.active_panel() else {
            return;
        };
        let Some(f) = self.find.as_mut() else { return };
        f.cancel.store(true, Ordering::Relaxed);
        f.cancel = Arc::default();
        let cancel = f.cancel.clone();
        let text = panel.read(cx).document().text.clone();
        f.hits = Arc::from([]);
        f.index = 0;
        panel.update(cx, |p, cx| {
            p.search_preview(Arc::from([]), None);
            cx.notify()
        });
        let job = cx.background_executor().spawn(async move {
            let query = crate::search::Query {
                pattern,
                case: Default::default(),
                scope: ByteRange::new(0, text.len_bytes()),
            };
            crate::search::scan(text.as_ref(), &query, &cancel, crate::search::MATCH_LIMIT)
        });
        f.job = Some(cx.spawn(async move |reader, cx| {
            let results = job.await;
            let _ = reader.update(cx, |r, cx| {
                if let Some(f) = r.find.as_mut() {
                    f.hits = results.matches.into();
                    f.index = f.hits.partition_point(|v| v.start < f.origin.offset);
                    if f.index == f.hits.len() {
                        f.index = 0
                    }
                    r.highlight(cx)
                }
            });
        }));
        self.changed(cx)
    }
    fn highlight(&mut self, cx: &mut Context<Self>) {
        if let (Some(f), Some(p)) = (&self.find, self.active_panel()) {
            p.update(cx, |p, cx| {
                p.search_preview(f.hits.clone(), f.hits.get(f.index).copied());
                cx.notify()
            });
        }
        self.changed(cx)
    }
    fn end_find(&mut self, cancel: bool, cx: &mut Context<Self>) {
        if let Some(f) = self.find.take() {
            if let Some(p) = self.active_panel() {
                p.update(cx, |p, cx| {
                    p.search_finish(cancel);
                    if cancel {
                        p.scroll_to_source_offset_with_offset(f.origin.offset, f.origin.inset)
                    }
                    cx.notify()
                })
            }
        }
    }
    pub(super) fn command(&mut self, command: ReaderCommand, cx: &mut Context<Self>) {
        use ReaderCommand::*;
        match command {
            Open { file, relink } => {
                let replaced = if relink { self.failed.clone() } else { None };
                self.open(file, None, replaced, cx);
            }
            OpenRecent(index) => {
                if let Some(recent) = self.library.recent.get(index) {
                    self.open(recent.file.clone(), None, None, cx);
                }
            }
            RemoveRecent(index) => {
                if index < self.library.recent.len() {
                    self.library.recent.remove(index);
                    self.library.save();
                }
            }
            Home => {
                self.load = None;
                self.end_find(true, cx);
                self.checkpoint(cx);
                self.active = None;
                self.message = None;
                self.failed = None;
            }
            Retry => {
                if let Some(file) = self.failed.clone() {
                    self.open(file, None, None, cx);
                }
            }
            CancelLoad => {
                self.load = None;
                self.message = None;
                self.failed = None;
            }
            SelectDocument(id) => {
                if self.active != Some(id) && self.docs.iter().any(|doc| doc.id == id) {
                    self.activate(id, cx);
                }
            }
            CloseDocument(id) => {
                if let Some(index) = self.docs.iter().position(|doc| doc.id == id) {
                    if self.active == Some(id) {
                        self.end_find(true, cx);
                        self.checkpoint(cx);
                    }
                    self.docs.remove(index);
                    if self.active == Some(id) {
                        self.active = None;
                        if let Some(next) = self.docs.get(index).or(self.docs.last()) {
                            self.activate(next.id, cx);
                        }
                    }
                }
            }
            ToggleHeading(block) => {
                if let Some(panel) = self.active_panel() {
                    panel.update(cx, |panel, cx| {
                        panel.toggle_fold(block);
                        cx.notify();
                    });
                }
            }
            AccessibilityChanged => {
                cx.notify();
                return;
            }
            Jump(offset) => {
                if let Some(panel) = self.active_panel() {
                    panel.update(cx, |panel, cx| {
                        panel.reveal_source_offset(offset);
                        cx.notify();
                    });
                }
            }
            BeginFind => {
                if let Some(origin) = self.anchor(cx) {
                    self.find = Some(Find {
                        origin,
                        hits: Arc::from([]),
                        index: 0,
                        cancel: Arc::default(),
                        job: None,
                    });
                }
            }
            Search(pattern) => self.search(pattern, cx),
            NextMatch | PreviousMatch => {
                if let Some(find) = self.find.as_mut()
                    && !find.hits.is_empty()
                {
                    let count = find.hits.len();
                    let step = if matches!(command, NextMatch) {
                        1
                    } else {
                        count - 1
                    };
                    find.index = (find.index + step) % count;
                    self.highlight(cx);
                }
            }
            EndFind { cancel } => self.end_find(cancel, cx),
            SetSize(size) => {
                self.library.size = size.min(SIZES.len() - 1);
                self.save_preferences(cx);
            }
            SetLineNumbers(show) => {
                if self.library.lines != show {
                    for doc in &self.docs {
                        doc.panel
                            .update(cx, |panel, _| panel.remeasure_all_preserving_viewport());
                    }
                    self.library.lines = show;
                }
                self.save_preferences(cx);
            }
            SetTheme(theme) => {
                self.library.theme = match theme {
                    crate::theme::ThemeMode::Auto => "system",
                    theme => theme.as_str(),
                }
                .into();
                self.save_preferences(cx);
            }
            Resize {
                top,
                sidebar,
                scale,
            } => {
                self.top = top;
                self.sidebar = sidebar;
                if self.scale != scale {
                    self.scale = scale;
                    self.apply_preferences(cx);
                }
            }
            Checkpoint => {
                if self.find.is_none() {
                    self.checkpoint(cx);
                }
                return;
            }
        }
        self.changed(cx);
    }

    fn save_preferences(&self, cx: &mut Context<Self>) {
        self.apply_preferences(cx);
        self.library.save();
    }
}
