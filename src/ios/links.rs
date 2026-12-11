//! Resolve destinations using the reader's existing file grants and app Documents folder.
use std::path::{Component, PathBuf};

use super::library::Reference;
use crate::{
    document::DocumentFormat,
    links::{LinkFormat, LinkKind, classify, resolve_file_link},
};

pub(super) struct ReaderLinks {
    source: Reference,
    format: LinkFormat,
    known_files: Vec<Reference>,
}

pub(super) enum ReaderLink {
    External(String),
    Heading(String),
    Document {
        file: Reference,
        anchor: Option<String>,
    },
}

impl ReaderLinks {
    pub(super) fn new(
        source: Reference,
        format: DocumentFormat,
        known_files: Vec<Reference>,
    ) -> Self {
        Self {
            source,
            format: match format {
                DocumentFormat::Org => LinkFormat::Org,
                DocumentFormat::Markdown => LinkFormat::Markdown,
            },
            known_files,
        }
    }

    pub(super) fn resolve(&self, destination: &str) -> Option<ReaderLink> {
        let destination = destination.trim();
        let kind = classify(destination, self.format).kind;
        match kind {
            LinkKind::External | LinkKind::Mail => {
                let url = if destination.starts_with("www.") {
                    format!("https://{destination}")
                } else {
                    destination.to_owned()
                };
                url::Url::parse(&url)
                    .ok()
                    .filter(|url| matches!(url.scheme(), "http" | "https" | "mailto"))?;
                Some(ReaderLink::External(url))
            }
            LinkKind::Internal => Some(ReaderLink::Heading(destination.to_owned())),
            LinkKind::File => {
                let (path, anchor) = resolve_file_link(&self.source.path, destination)?;
                DocumentFormat::detect(&path)?;
                let file = self
                    .known_files
                    .iter()
                    .find(|file| file.path == path)
                    .cloned()
                    .or_else(|| self.local_document(path))?;
                Some(ReaderLink::Document { file, anchor })
            }
            LinkKind::Dangerous | LinkKind::Other => None,
        }
    }

    fn local_document(&self, path: PathBuf) -> Option<Reference> {
        // A stored relative reference was issued by the native file loader for
        // an item inside Documents. Preserve that authority for local links.
        let source_relative = self.source.relative.as_ref()?;
        if !self.source.path.ends_with(source_relative) {
            return None;
        }
        let documents = self
            .source
            .path
            .ancestors()
            .nth(source_relative.components().count())?;
        let relative = path.strip_prefix(documents).ok()?;
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return None;
        }
        let relative = relative.to_owned();
        Some(Reference {
            path,
            relative: Some(relative),
            bookmark: None,
        })
    }
}
