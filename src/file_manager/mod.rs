mod directory;
mod entry;
pub(crate) mod git;
mod operation;
mod scan;
mod session;
mod sort;
mod tree;

pub(crate) use operation::rename_exclusive;

pub use crate::document::FileResourceId;
pub use directory::{DirectoryRequest, DirectorySnapshot, DirectoryStore};
pub use entry::{EntryId, EntryKind, EntryMetadata, FileEntry, Mark};
pub use operation::{
    ConflictPolicy, OperationFailure, OperationPlan, OperationReport, execute_operation,
};
pub use scan::{ScanError, ScanResult, scan_directory, scan_directory_cancellable};
pub use session::{
    DiredSession, FileAnchor, NavigationCommit, NavigationLoad, PresentationSignature,
};
pub(crate) use sort::compare_entries;
pub use sort::{SortDirection, SortKey, SortSpec};
pub use tree::{FileTree, TreeMemory, TreeRow, TreeRowKind, TreeSelection};
