//! Snapshot sent to UIKit when the reader's navigation or preferences change.
use super::{Position, Reader, Reference, SIZES};
use gpui::App;
use serde::Serialize;
use std::{borrow::Cow, path::Path};

#[derive(Serialize)]
pub(in crate::ios) struct ReaderPresentation<'a> {
    active: Option<String>,
    reference: Option<&'a Reference>,
    docs: Vec<DocumentCard<'a>>,
    recent: Vec<RecentRow<'a>>,
    outline: Vec<OutlineRow<'a>>,
    offset: u64,
    size: usize,
    percent: u16,
    theme: &'a str,
    lines: bool,
    find: Option<FindStatus>,
    loading: bool,
    error: Option<&'a str>,
    relink: bool,
}

#[derive(Serialize)]
struct DocumentCard<'a> {
    id: String,
    name: Cow<'a, str>,
    path: &'a Path,
    excerpt: String,
}

#[derive(Serialize)]
struct RecentRow<'a> {
    name: Cow<'a, str>,
    path: &'a Path,
    chapter: &'a str,
    copy: bool,
}

#[derive(Serialize)]
struct OutlineRow<'a> {
    title: &'a str,
    level: u16,
    offset: u64,
}

#[derive(Serialize)]
struct FindStatus {
    index: usize,
    count: usize,
}

impl Reader {
    pub(in crate::ios) fn presentation(&self, cx: &App) -> ReaderPresentation<'_> {
        let current = self.current();
        ReaderPresentation {
            active: self.active.map(|id| id.to_string()),
            reference: current.map(|doc| &doc.file),
            docs: self
                .docs
                .iter()
                .map(|doc| {
                    let panel = doc.panel.read(cx);
                    let offset = panel.top_source_anchor().map_or(0, |(offset, _)| offset.0);
                    DocumentCard {
                        id: doc.id.to_string(),
                        name: doc.file.name(),
                        path: &doc.file.path,
                        excerpt: Position::excerpt(panel.document().text.as_ref(), offset),
                    }
                })
                .collect(),
            recent: self
                .library
                .recent
                .iter()
                .map(|recent| RecentRow {
                    name: recent.file.name(),
                    path: &recent.file.path,
                    chapter: &recent.position.chapter,
                    copy: recent
                        .file
                        .relative
                        .as_ref()
                        .is_some_and(|path| path.starts_with("Imports")),
                })
                .collect(),
            outline: current
                .into_iter()
                .flat_map(|doc| &doc.outline)
                .map(|heading| OutlineRow {
                    title: &heading.title,
                    level: heading.level,
                    offset: heading.source.range.start.0,
                })
                .collect(),
            offset: self.anchor(cx).map_or(0, |anchor| anchor.offset.0),
            size: self.library.size,
            percent: SIZES[self.library.size],
            theme: &self.library.theme,
            lines: self.library.lines,
            find: self.find.as_ref().map(|find| FindStatus {
                index: if find.hits.is_empty() {
                    0
                } else {
                    find.index + 1
                },
                count: find.hits.len(),
            }),
            loading: self.load.is_some(),
            error: self.message.as_deref(),
            relink: self.failed.is_some(),
        }
    }
}
