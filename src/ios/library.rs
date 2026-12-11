//! Persistent file references are distinct from the current sandbox's absolute paths.
use crate::preview::{PreviewSnapshot, load_document};
use block2::{DynBlock, StackBlock};
use objc2::{rc::Retained, runtime::Bool};
use objc2_foundation::NSString;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
};

unsafe extern "C" {
    fn OrgReadDocument(
        request: &NSString,
        consume: &DynBlock<dyn Fn(*const NSString, *const NSString) -> Bool + '_>,
    ) -> *mut NSString;
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Reference {
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative: Option<PathBuf>,
}
impl Reference {
    pub fn name(&self) -> std::borrow::Cow<'_, str> {
        self.path.file_name().unwrap_or_default().to_string_lossy()
    }
    pub fn from_path(path: PathBuf) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }
    pub fn same_file(&self, other: &Self) -> bool {
        self.path == other.path
            || self
                .relative
                .as_ref()
                .is_some_and(|p| Some(p) == other.relative.as_ref())
    }
    pub fn load(
        &self,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<(Self, PreviewSnapshot), String> {
        let result = RefCell::new(None);
        let consume = StackBlock::new(|path: *const NSString, reference: *const NSString| {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Bool::NO;
            }
            let path = PathBuf::from(unsafe { &*path }.to_string());
            let loaded = serde_json::from_str::<Self>(&unsafe { &*reference }.to_string())
                .map_err(|e| e.to_string())
                .and_then(|r| {
                    load_document(path)
                        .map(|doc| (r, doc.into_preview()))
                        .map_err(|(_, e)| e)
                });
            let ok = loaded.is_ok() && !cancelled.load(std::sync::atomic::Ordering::Acquire);
            result.replace(Some(loaded));
            Bool::new(ok)
        });
        let request = NSString::from_str(&serde_json::to_string(self).map_err(|e| e.to_string())?);
        let error = unsafe { Retained::from_raw(OrgReadDocument(&request, &consume)) };
        if let Some(error) = error {
            return Err(error.to_string());
        }
        result
            .into_inner()
            .ok_or_else(|| "File provider did not return a document".to_owned())?
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Position {
    pub offset: u64,
    pub chapter: String,
    #[serde(default)]
    pub context: String,
}
impl Position {
    pub fn excerpt(text: &dyn crate::document::TextSnapshot, offset: u64) -> String {
        use crate::document::{ByteOffset, ByteRange};
        if !text.is_char_boundary(ByteOffset(offset)) {
            return String::new();
        }
        let mut end = (offset + 256).min(text.len_bytes());
        while end > offset && !text.is_char_boundary(ByteOffset(end)) {
            end -= 1;
        }
        text.copy_range(ByteRange::new(offset, end))
    }
    pub fn resolve(&self, doc: &PreviewSnapshot, cancelled: &std::sync::atomic::AtomicBool) -> u64 {
        use crate::document::{ByteOffset, ByteRange};
        let text = doc.text.as_ref();
        if text.is_char_boundary(ByteOffset(self.offset))
            && (self.context.is_empty()
                || Self::excerpt(text, self.offset).starts_with(&self.context))
        {
            return self.offset;
        }
        if !self.context.is_empty() {
            let query = crate::search::Query {
                pattern: self.context.clone(),
                case: crate::search::CaseMode::Sensitive,
                scope: ByteRange::new(0, text.len_bytes()),
            };
            if let Some(hit) =
                crate::search::scan(text, &query, cancelled, crate::search::MATCH_LIMIT)
                    .matches
                    .into_iter()
                    .min_by_key(|r| r.start.0.abs_diff(self.offset))
            {
                return hit.start.0;
            }
        }
        doc.outline_entries()
            .iter()
            .filter(|h| h.title.as_ref() == self.chapter)
            .min_by_key(|h| h.source.range.start.0.abs_diff(self.offset))
            .map_or(0, |h| h.source.range.start.0)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Recent {
    pub file: Reference,
    pub position: Position,
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Library {
    pub recent: Vec<Recent>,
    pub size: usize,
    pub lines: bool,
    pub theme: String,
    #[serde(skip)]
    writable: bool,
}
pub(super) const SIZES: [u16; 7] = [80, 90, 100, 110, 125, 140, 160];
impl Default for Library {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            size: 2,
            lines: false,
            theme: "system".into(),
            writable: true,
        }
    }
}

impl Library {
    fn path() -> Option<PathBuf> {
        crate::settings::application_support_dir().map(|p| p.join("mobile-reader.json"))
    }
    pub fn read() -> Self {
        let mut blank = Self::default();
        let Some(path) = Self::path() else {
            return blank;
        };
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Self>(&bytes) {
                Ok(mut db) => {
                    db.size = db.size.min(SIZES.len() - 1);
                    db
                }
                Err(_) => {
                    blank.writable = false;
                    blank
                }
            },
            Err(e) => {
                blank.writable = e.kind() == std::io::ErrorKind::NotFound;
                blank
            }
        }
    }
    pub fn save(&self) {
        if !self.writable {
            return;
        }
        if let Some(path) = Self::path()
            && let Err(e) = self.write(&path)
        {
            eprintln!("reader library: {e}")
        }
    }
    fn write(&self, path: &Path) -> std::io::Result<()> {
        fs::create_dir_all(path.parent().expect("library directory"))?;
        let temp = path.with_extension("tmp");
        fs::write(&temp, serde_json::to_vec(self)?)?;
        fs::rename(temp, path)
    }
    pub fn remember(&mut self, file: Reference, position: Position) {
        self.recent.retain(|r| !r.file.same_file(&file));
        self.recent.insert(0, Recent { file, position });
        self.recent
            .truncate(crate::recent_documents::MAX_RECENT_DOCUMENTS);
        self.save()
    }
}
