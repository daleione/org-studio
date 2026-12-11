use super::{settings_path, write_settings_file};
use std::{
    fs, io,
    sync::{OnceLock, mpsc},
};

#[derive(serde::Serialize, serde::Deserialize)]
struct FileTreeUiState {
    version: u8,
    roots: Vec<crate::file_manager::TreeMemory>,
}

pub(crate) fn load_file_tree_state() -> Vec<crate::file_manager::TreeMemory> {
    settings_path()
        .and_then(|path| fs::read(path.with_file_name("workspace-state.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<FileTreeUiState>(&bytes).ok())
        .filter(|state| state.version == 1)
        .map(|state| state.roots)
        .unwrap_or_default()
}

enum FileTreeWrite {
    Save(Vec<crate::file_manager::TreeMemory>),
    Flush(async_channel::Sender<()>),
}

static FILE_TREE_WRITER: OnceLock<mpsc::Sender<FileTreeWrite>> = OnceLock::new();

pub(crate) fn save_file_tree_state(roots: Vec<crate::file_manager::TreeMemory>) {
    let sender = FILE_TREE_WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("org-studio-tree-state".into())
            .spawn(move || {
                while let Ok(first) = receiver.recv() {
                    let mut latest = None;
                    let mut barriers = Vec::new();
                    for message in std::iter::once(first)
                        .chain(std::iter::from_fn(|| receiver.try_recv().ok()))
                    {
                        match message {
                            FileTreeWrite::Save(roots) => latest = Some(roots),
                            FileTreeWrite::Flush(done) => barriers.push(done),
                        }
                    }
                    if let Some(roots) = latest
                        && let Some(path) =
                            settings_path().map(|path| path.with_file_name("workspace-state.json"))
                    {
                        let result = serde_json::to_string(&FileTreeUiState { version: 1, roots })
                            .map_err(io::Error::other)
                            .and_then(|source| write_settings_file(&path, &source));
                        if let Err(error) = result {
                            tracing::error!(%error, "could not save file tree state");
                        }
                    }
                    for done in barriers {
                        let _ = done.try_send(());
                    }
                }
            })
            .expect("file tree state writer");
        sender
    });
    let _ = sender.send(FileTreeWrite::Save(roots));
}

/// A quit barrier for the existing state writer; no filesystem IO on the UI executor.
pub async fn flush_file_tree_state() {
    if let Some(sender) = FILE_TREE_WRITER.get() {
        let (done, receiver) = async_channel::bounded(1);
        if sender.send(FileTreeWrite::Flush(done)).is_ok() {
            let _ = receiver.recv().await;
        }
    }
}
