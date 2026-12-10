use std::{
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use ropey::Rope;

mod coordinates;
mod file;
mod format;
mod headings;
pub(crate) mod markdown;
mod outline;
mod projection;
mod revision;
mod selection;
mod session;
pub(crate) mod table;
mod transaction;
mod undo;

pub use coordinates::{Bias, CoordinateError, LineIndex, Utf16Offset};
pub use file::{
    FileMetadata, FileResourceId, FileStamp, OriginalNewline, SaveError, SaveOutcome, SaveRequest,
    SaveState, SyncState, write_atomic,
};
pub(crate) use file::{TargetExpectation, resolve_symlink_target};
pub(crate) use format::{DocumentFormat, is_plain_text_path};
pub(crate) use headings::{DocumentHeading, HeadingIndex, OutlineEntry};
pub(crate) use outline::{
    GlobalVisibility, LocalVisibility, OutlineCycleProjection, OutlineHeading,
    cycle_outline_visibility, global_outline_visibility, next_local_visibility,
};
pub(crate) use projection::TextProjection;
pub use revision::{
    EditLog, EditLogError, RangeMapError, Revision, RevisionDelta, RevisionRange, TextEditSummary,
};
pub use selection::Selection;
pub(crate) use session::DocumentNameError;
pub(crate) use session::TransientEditToken;
pub use session::{
    DiskChangeAction, DocumentCommand, DocumentEvent, DocumentSession, GeneratedSource,
    PreparedReload, ReloadError, ReloadRequest, SaveAckError, SavePoint, SaveStartError,
};
pub use transaction::{DocumentBuffer, EditError, EditTransaction, TextEdit};
pub use undo::{EditOrigin, HistoryOutcome};

static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DocumentId(u64);

impl DocumentId {
    fn next() -> Self {
        let id = NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed);
        assert_ne!(id, 0, "document id space exhausted");
        Self(id)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct ByteOffset(pub u64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ByteRange {
    pub start: ByteOffset,
    pub end: ByteOffset,
}

impl ByteRange {
    pub fn new(start: u64, end: u64) -> Self {
        Self {
            start: ByteOffset(start),
            end: ByteOffset(end),
        }
    }

    pub fn as_usize(self) -> Range<usize> {
        self.start.0 as usize..self.end.0 as usize
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub fn len(self) -> u64 {
        self.end.0.saturating_sub(self.start.0)
    }
}

pub struct TextChunk<'a> {
    pub start: ByteOffset,
    pub text: &'a str,
}

pub trait TextSnapshot: Send + Sync {
    fn document_id(&self) -> DocumentId;

    fn revision(&self) -> Revision {
        Revision::INITIAL
    }

    fn revision_range(&self, range: ByteRange) -> RevisionRange {
        RevisionRange::new(self.revision(), range)
    }

    fn len_bytes(&self) -> u64;
    fn len_chars(&self) -> u64;
    fn len_lines(&self) -> u64;
    fn line_of_byte(&self, offset: ByteOffset) -> u64;
    fn chunk_at(&self, offset: ByteOffset) -> Option<TextChunk<'_>>;
    fn copy_range(&self, range: ByteRange) -> String;

    fn is_char_boundary(&self, offset: ByteOffset) -> bool {
        if offset.0 >= self.len_bytes() {
            return offset.0 == self.len_bytes();
        }
        self.chunk_at(offset).is_some_and(|chunk| {
            chunk
                .text
                .is_char_boundary((offset.0 - chunk.start.0) as usize)
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextStatistics {
    pub bytes: u64,
    pub characters: u64,
    pub lines: u64,
}

impl TextStatistics {
    pub fn from_snapshot(snapshot: &dyn TextSnapshot) -> Self {
        Self {
            bytes: snapshot.len_bytes(),
            characters: snapshot.len_chars(),
            lines: snapshot.len_lines(),
        }
    }
}

pub type SharedTextSnapshot = Arc<dyn TextSnapshot>;

#[derive(Clone)]
pub struct DocumentSnapshot {
    document_id: DocumentId,
    rope: Rope,
    revision: Revision,
    coordinate_index: Arc<OnceLock<Arc<[CoordinateCheckpoint]>>>,
    markdown_index: Arc<OnceLock<markdown::MarkdownIndex>>,
}

#[derive(Clone, Copy)]
pub(super) struct CoordinateCheckpoint {
    pub(super) byte: u64,
    pub(super) character: usize,
    pub(super) utf16: u64,
}

impl DocumentSnapshot {
    pub fn from_utf8(mut bytes: Vec<u8>) -> Result<Self, TextLoadError> {
        if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            bytes.drain(..3);
        }

        let text = String::from_utf8(bytes).map_err(|error| TextLoadError::InvalidUtf8 {
            valid_up_to: error.utf8_error().valid_up_to(),
        })?;

        Ok(Self {
            document_id: DocumentId::next(),
            rope: Rope::from_str(&text),
            revision: Revision::INITIAL,
            coordinate_index: Arc::default(),
            markdown_index: Arc::default(),
        })
    }

    pub(crate) fn markdown_index(&self) -> &markdown::MarkdownIndex {
        self.markdown_index
            .get_or_init(|| markdown::MarkdownIndex::parse(&self.rope.to_string()))
    }

    pub(crate) fn checkbox_marker(
        &self,
        format: DocumentFormat,
        line: ByteRange,
    ) -> Option<(ByteRange, crate::org_syntax::list::CheckboxState)> {
        use crate::org_syntax::list::{CheckboxState, parse_list_line};
        match format {
            DocumentFormat::Markdown => {
                self.markdown_index()
                    .task_marker(line)
                    .map(|(range, checked)| {
                        (
                            range,
                            if checked {
                                CheckboxState::Checked
                            } else {
                                CheckboxState::Empty
                            },
                        )
                    })
            }
            DocumentFormat::Org => {
                let text = self.copy_range(line);
                let marker = parse_list_line(&text)?.checkbox?;
                Some((
                    ByteRange::new(
                        line.start.0 + marker.range.start as u64,
                        line.start.0 + marker.range.end as u64,
                    ),
                    marker.state,
                ))
            }
        }
    }

    pub(crate) fn checkbox_edits(
        &self,
        format: DocumentFormat,
        target: ByteRange,
    ) -> Option<Vec<TextEdit>> {
        match format {
            DocumentFormat::Org => crate::org_syntax::command::checkbox_transaction(self, target),
            DocumentFormat::Markdown => {
                let (marker, checked) = self.markdown_index().task_marker(target)?;
                (marker == target).then(|| {
                    vec![TextEdit::new(
                        ByteRange::new(marker.start.0 + 1, marker.end.0 - 1),
                        if checked { " " } else { "x" },
                    )]
                })
            }
        }
    }

    pub(crate) fn markdown_local_edit_range(&self) -> Option<ByteRange> {
        let range = &self.markdown_index.get()?.parsed_range;
        (range.len() < self.rope.len_bytes())
            .then(|| ByteRange::new(range.start as u64, range.end as u64))
    }

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    /// Read bytes from a range with UTF-8 boundaries without copying its contents.
    pub(crate) fn bytes_in(&self, range: ByteRange) -> impl Iterator<Item = u8> + '_ {
        self.rope.byte_slice(range.as_usize()).bytes()
    }

    /// Iterate logical lines with the same boundaries as `line_range`, including their terminators.
    pub(crate) fn text_lines(&self, lines: Range<u64>) -> impl Iterator<Item = TextLine<'_>> {
        let start = lines.start.min(self.len_lines()) as usize;
        self.rope
            .lines_at(start)
            .take(lines.end.saturating_sub(lines.start) as usize)
            .scan(self.rope.line_to_byte(start) as u64, |offset, line| {
                let start = *offset;
                *offset += line.len_bytes() as u64;
                Some(TextLine {
                    range: ByteRange::new(start, *offset),
                    text: line.into(),
                })
            })
    }

    pub(super) fn from_rope(
        document_id: DocumentId,
        rope: Rope,
        revision: Revision,
        coordinate_index: Arc<OnceLock<Arc<[CoordinateCheckpoint]>>>,
        markdown_index: Arc<OnceLock<markdown::MarkdownIndex>>,
    ) -> Self {
        Self {
            document_id,
            rope,
            revision,
            coordinate_index,
            markdown_index,
        }
    }
}

impl TextSnapshot for DocumentSnapshot {
    fn document_id(&self) -> DocumentId {
        self.document_id
    }

    fn revision(&self) -> Revision {
        self.revision
    }

    fn len_bytes(&self) -> u64 {
        self.rope.len_bytes() as u64
    }

    fn len_chars(&self) -> u64 {
        self.rope.len_chars() as u64
    }

    fn len_lines(&self) -> u64 {
        self.rope.len_lines() as u64
    }

    fn line_of_byte(&self, offset: ByteOffset) -> u64 {
        self.rope.byte_to_line(offset.0 as usize) as u64
    }

    fn chunk_at(&self, offset: ByteOffset) -> Option<TextChunk<'_>> {
        let offset = usize::try_from(offset.0).ok()?;
        if offset >= self.rope.len_bytes() {
            return None;
        }

        let (text, chunk_start, _, _) = self.rope.chunk_at_byte(offset);
        Some(TextChunk {
            start: ByteOffset(chunk_start as u64),
            text,
        })
    }

    fn copy_range(&self, range: ByteRange) -> String {
        let range = range.as_usize();
        let start = self.rope.byte_to_char(range.start);
        let end = self.rope.byte_to_char(range.end);
        self.rope.slice(start..end).to_string()
    }
}

#[derive(Debug)]
pub enum TextLoadError {
    InvalidUtf8 { valid_up_to: usize },
}

impl std::fmt::Display for TextLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUtf8 { valid_up_to } => {
                write!(formatter, "file is not valid UTF-8 near byte {valid_up_to}")
            }
        }
    }
}

impl std::error::Error for TextLoadError {}

pub struct TextLine<'a> {
    pub range: ByteRange,
    pub text: std::borrow::Cow<'a, str>,
}

#[derive(Clone)]
pub struct LineCursor<'a> {
    snapshot: &'a dyn TextSnapshot,
    offset: u64,
    end: u64,
}

impl<'a> LineCursor<'a> {
    pub fn new(snapshot: &'a dyn TextSnapshot) -> Self {
        Self {
            snapshot,
            offset: 0,
            end: snapshot.len_bytes(),
        }
    }

    pub fn within(snapshot: &'a dyn TextSnapshot, range: ByteRange) -> Option<Self> {
        if range.start > range.end
            || !snapshot.is_char_boundary(range.start)
            || !snapshot.is_char_boundary(range.end)
        {
            return None;
        }
        Some(Self {
            snapshot,
            offset: range.start.0,
            end: range.end.0,
        })
    }

    pub fn next_line(&mut self) -> Option<TextLine<'a>> {
        if self.offset >= self.end {
            return None;
        }

        let line_start = self.offset;
        let mut scratch = String::new();

        loop {
            let chunk = self.snapshot.chunk_at(ByteOffset(self.offset))?;
            let local_start = (self.offset - chunk.start.0) as usize;
            let available =
                (self.end - self.offset).min((chunk.text.len() - local_start) as u64) as usize;
            let remaining = &chunk.text[local_start..local_start + available];

            if let Some(newline) = remaining.as_bytes().iter().position(|byte| *byte == b'\n') {
                let end = self.offset + newline as u64 + 1;
                let text_end = newline + 1;

                if scratch.is_empty() {
                    let text = &remaining[..text_end];
                    self.offset = end;
                    return Some(TextLine {
                        range: ByteRange::new(line_start, end),
                        text: std::borrow::Cow::Borrowed(text),
                    });
                }

                scratch.push_str(&remaining[..text_end]);
                self.offset = end;
                return Some(TextLine {
                    range: ByteRange::new(line_start, end),
                    text: std::borrow::Cow::Owned(scratch),
                });
            }

            scratch.push_str(remaining);
            self.offset += remaining.len() as u64;

            if self.offset >= self.end {
                return Some(TextLine {
                    range: ByteRange::new(line_start, self.offset),
                    text: std::borrow::Cow::Owned(scratch),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ByteRange, DocumentBuffer, DocumentSnapshot, EditTransaction, LineCursor, TextEdit,
        TextSnapshot, TextStatistics,
    };

    #[test]
    fn snapshot_reports_unicode_characters_and_physical_lines() {
        let snapshot = DocumentSnapshot::from_utf8("一a\n二🙂".as_bytes().to_vec()).unwrap();
        assert_eq!(snapshot.len_bytes(), 12);
        assert_eq!(snapshot.len_chars(), 5);
        assert_eq!(snapshot.len_lines(), 2);
        assert_eq!(
            TextStatistics::from_snapshot(&snapshot),
            TextStatistics {
                bytes: 12,
                characters: 5,
                lines: 2,
            }
        );
    }

    #[test]
    fn statistics_follow_the_latest_edit_snapshot() {
        let mut buffer = DocumentBuffer::from_utf8(b"one\ntwo".to_vec()).unwrap();
        let initial = buffer.snapshot();
        assert_eq!(TextStatistics::from_snapshot(&initial).characters, 7);

        buffer
            .commit(EditTransaction::new(
                buffer.revision(),
                vec![TextEdit::new(ByteRange::new(7, 7), "\nthree")],
            ))
            .unwrap();
        let edited = buffer.snapshot();
        assert_eq!(
            TextStatistics::from_snapshot(&edited),
            TextStatistics {
                bytes: 13,
                characters: 13,
                lines: 3,
            }
        );
    }

    #[test]
    fn line_cursor_rejects_ranges_inside_utf8_characters() {
        let source = "é示例😀\n";
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
        for offset in 0..=source.len() {
            for range in [
                ByteRange::new(0, offset as u64),
                ByteRange::new(offset as u64, source.len() as u64),
                ByteRange::new(offset as u64, offset as u64),
            ] {
                assert_eq!(
                    LineCursor::within(&snapshot, range).is_some(),
                    source.is_char_boundary(offset),
                    "{range:?}"
                );
            }
        }
    }

    #[test]
    fn line_cursor_preserves_unicode_lines_across_rope_chunks() {
        let source = format!("intro\r\n{}\r\nlast😀", "正文".repeat(2_000));
        let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
        let mut cursor = LineCursor::new(&snapshot);
        let mut offset = 0;
        for expected in source.split_inclusive('\n') {
            let line = cursor.next_line().unwrap();
            assert_eq!(line.text, expected);
            assert_eq!(
                line.range,
                ByteRange::new(offset, offset + expected.len() as u64)
            );
            offset = line.range.end.0;
        }
        assert!(cursor.next_line().is_none());
    }
}
