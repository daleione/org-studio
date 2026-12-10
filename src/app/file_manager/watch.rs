use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};

use gpui::{Context, Task};

use super::{ContentRoute, WorkspaceWindow};
use crate::{
    file_manager::git::GitSnapshot, file_watcher::DirectorySubscriptions,
    navigation::NavigationCause,
};

pub(super) struct DirectoryWatch {
    subscriptions: DirectorySubscriptions,
    _task: Task<()>,
    content: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
}

#[derive(Default)]
pub(super) struct GitHost {
    directories: HashSet<PathBuf>,
    snapshot: Arc<GitSnapshot>,
    task: Option<Task<()>>,
    pending: bool,
}

impl super::FileManagerHost {
    pub(in crate::app) fn git_snapshot(&self) -> &Arc<GitSnapshot> {
        &self.git.snapshot
    }
}

impl WorkspaceWindow {
    fn refresh_git_decorations(&mut self, cx: &mut Context<Self>) {
        let git = &mut self.file_manager.git;
        if git.directories.is_empty() {
            return;
        }
        if git.task.is_some() {
            git.pending = true;
            return;
        }
        let directories = git.directories.clone();
        let read = cx.background_executor().spawn(async move {
            let snapshot = GitSnapshot::read(&directories);
            (directories, snapshot)
        });
        git.task = Some(cx.spawn(async move |this, cx| {
            let (directories, snapshot) = read.await;
            let _ = this.update(cx, |this, cx| {
                let git = &mut this.file_manager.git;
                git.task = None;
                if git.directories != directories {
                    git.pending = false;
                    this.refresh_git_decorations(cx);
                    return;
                }
                let watch_changed = git.snapshot.watched != snapshot.watched;
                let changed = *git.snapshot != snapshot;
                git.snapshot = Arc::new(snapshot);
                if std::mem::take(&mut git.pending) {
                    this.refresh_git_decorations(cx)
                }
                if watch_changed {
                    this.sync_file_directory_watches(cx)
                }
                if changed {
                    cx.notify()
                }
            });
        }));
    }

    pub(crate) fn sync_file_directory_watches(&mut self, cx: &mut Context<Self>) {
        let mut active = HashSet::new();
        if self.content_route == ContentRoute::Document && self.file_manager.sidebar_visible {
            active.extend(self.file_manager.tree.model.active_directories());
        }
        if self.location_is_open()
            && let Some(location) = &self.document_location
        {
            active.insert(location.directory.clone());
        }
        active.extend(self.file_picker_directory().map(PathBuf::from));
        let mut git_dirs = active.clone();
        self.extend_picker_git_directories(&mut git_dirs, cx);
        if self.file_manager.git.directories != git_dirs {
            let git = &mut self.file_manager.git;
            git.directories = git_dirs;
            if git.directories.is_empty() {
                git.snapshot = Arc::default()
            }
            self.refresh_git_decorations(cx);
        }
        if self.content_route == ContentRoute::FileManager {
            if let Some(session) = &self.file_manager.session {
                active.insert(session.directory().to_path_buf());
            }
            if let Some(load) = &self.file_manager.dired_load {
                active.insert(load.intent.target.clone());
            }
        }
        self.file_manager.directories.retain_active(&active);
        self.file_manager
            .directory_tasks
            .retain(|directory, _| active.contains(directory));
        let content = active.clone();
        if !self.file_manager.git.directories.is_empty() {
            active.extend(self.file_manager.git.snapshot.watched.iter().cloned());
        }
        if active.is_empty() {
            self.file_manager.directory_watch = None;
            return;
        }
        if self.file_manager.directory_watch.is_none() {
            let (subscriptions, events) = match DirectorySubscriptions::new() {
                Ok(pair) => pair,
                Err(error) => {
                    self.file_manager.watch_error = Some(error.to_string().into());
                    return;
                }
            };
            let task = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let Some(mut changes) = events.take_changed() else {
                        continue;
                    };
                    if this
                        .update(cx, |this, cx| {
                            if let Some(error) = changes.error.take() {
                                this.file_manager.watch_error = Some(
                                    format!(
                                        "{}: {error}",
                                        this.language.text("files.watch_failed")
                                    )
                                    .into(),
                                );
                            }
                            if !changes
                                .directories
                                .is_disjoint(&this.file_manager.git.snapshot.watched)
                            {
                                this.refresh_git_decorations(cx);
                            }
                            for directory in changes.directories {
                                if !this
                                    .file_manager
                                    .directory_watch
                                    .as_ref()
                                    .is_some_and(|watch| watch.content.contains(&directory))
                                {
                                    continue;
                                }
                                this.file_manager.directories.invalidate(&directory);
                                if this.content_route == ContentRoute::FileManager
                                    && this
                                        .file_manager
                                        .session
                                        .as_ref()
                                        .is_some_and(|session| session.directory() == directory)
                                {
                                    this.refresh_file_manager(NavigationCause::FileSystemDelta, cx);
                                } else {
                                    this.request_file_directory(directory, true, cx);
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            self.file_manager.directory_watch = Some(DirectoryWatch {
                subscriptions,
                _task: task,
                content: HashSet::new(),
                directories: HashSet::new(),
            });
            self.file_manager.watch_error = None;
        }
        if let Some(watch) = &mut self.file_manager.directory_watch {
            watch.content = content;
            if watch.directories == active {
                return;
            }
            watch.subscriptions.set_directories(active.clone());
            watch.directories = active;
        }
    }
}
