//! Read-only worktree decorations. Visible directories share a tracked-status scan per repository.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use unicode_normalization::{UnicodeNormalization, is_nfc};

use git2::{Delta, DiffOptions, Repository, Status, StatusOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitChange {
    pub kind: Change,
    pub staged: bool,
    pub unstaged: bool,
    pub original: Option<Arc<Path>>,
}

impl GitChange {
    fn from_status(s: Status) -> Option<Self> {
        let kind = if s.is_conflicted() {
            Change::Conflict
        } else if s.is_index_renamed() || s.is_wt_renamed() {
            Change::Renamed
        } else if s.is_wt_deleted() || s.is_index_deleted() {
            Change::Deleted
        } else if s.is_index_new() {
            Change::Added
        } else if s.is_wt_new() {
            Change::Untracked
        } else if s.intersects(
            Status::INDEX_MODIFIED
                | Status::WT_MODIFIED
                | Status::INDEX_TYPECHANGE
                | Status::WT_TYPECHANGE,
        ) {
            Change::Modified
        } else {
            return None;
        };
        Some(Self {
            kind,
            original: None,
            staged: s.intersects(
                Status::INDEX_NEW
                    | Status::INDEX_MODIFIED
                    | Status::INDEX_TYPECHANGE
                    | Status::INDEX_DELETED
                    | Status::INDEX_RENAMED,
            ),
            unstaged: s.intersects(
                Status::WT_NEW
                    | Status::WT_MODIFIED
                    | Status::WT_TYPECHANGE
                    | Status::WT_DELETED
                    | Status::WT_RENAMED,
            ),
        })
    }
}

// libgit2 uses composed names when core.precomposeunicode is enabled on macOS.
fn composed_path(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    (!text.is_ascii() && !is_nfc(text)).then(|| PathBuf::from(text.nfc().collect::<String>()))
}

// A Git path can be visible under several directory aliases.
fn displayed_paths<'a>(
    aliases: &'a HashMap<PathBuf, Vec<&Path>>,
    path: &'a Path,
) -> impl Iterator<Item = PathBuf> + 'a {
    let directories = path.parent().and_then(|p| aliases.get(p));
    directories
        .zip(path.file_name())
        .into_iter()
        .flat_map(|(dirs, name)| dirs.iter().map(move |dir| dir.join(name)))
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct GitSnapshot {
    changes: HashMap<PathBuf, GitChange>,
    pub watched: HashSet<PathBuf>,
    precomposed_dirs: HashSet<PathBuf>,
}

impl GitSnapshot {
    pub fn change(&self, path: &Path) -> Option<&GitChange> {
        self.changes.get(path).or_else(|| {
            let parent = path.parent()?;
            if !self.precomposed_dirs.contains(parent) {
                return None;
            }
            self.changes
                .get(&parent.join(composed_path(path.file_name()?.as_ref())?))
        })
    }

    pub fn read(directories: &HashSet<PathBuf>) -> Self {
        let mut result = Self::default();
        let mut repositories = HashMap::new();
        for directory in directories {
            // Keep the missing suffix: Git can still report indexed deletions
            // below a removed directory. Watching its ancestor catches recreation.
            let Some((ancestor, canonical)) = directory.ancestors().find_map(|p| {
                let canonical = p.canonicalize().ok()?;
                canonical.is_dir().then_some((p, canonical))
            }) else {
                continue;
            };
            result.watched.insert(ancestor.to_owned());
            let Ok(repository) = Repository::discover(&canonical) else {
                continue;
            };
            let Some(root) = repository.workdir() else {
                continue;
            };
            let Ok(prefix) = canonical.strip_prefix(root) else {
                continue;
            };
            let relative = prefix.join(directory.strip_prefix(ancestor).expect("path ancestor"));
            let (_, precompose, aliases) =
                repositories.entry(root.to_owned()).or_insert_with(|| {
                    let precompose = cfg!(target_os = "macos")
                        && repository
                            .config()
                            .and_then(|c| c.get_bool("core.precomposeunicode"))
                            .unwrap_or(false);
                    (
                        repository,
                        precompose,
                        HashMap::<PathBuf, Vec<&Path>>::new(),
                    )
                });
            let relative = if *precompose {
                result.precomposed_dirs.insert(directory.clone());
                composed_path(&relative).unwrap_or(relative)
            } else {
                relative
            };
            aliases.entry(relative).or_default().push(directory);
        }
        for (repository, precompose, aliases) in repositories.into_values() {
            result.watched.insert(repository.path().to_owned());
            result.watched.insert(repository.commondir().to_owned());
            if let Ok(head) = repository.head()
                && head.is_branch()
                && let Ok(name) = head.name()
                && let Some(parent) = repository.commondir().join(name).parent()
                && parent.is_dir()
            {
                result.watched.insert(parent.to_owned());
            }
            let mut options = StatusOptions::new();
            options
                .include_untracked(false)
                .renames_head_to_index(true)
                .update_index(false);
            let Ok(statuses) = repository.statuses(Some(&mut options)) else {
                continue;
            };
            // Keep the tracked diff repository-wide so a move into a visible
            // directory retains its source even when that source is off screen.
            for entry in statuses.iter() {
                let Some(mut change) = GitChange::from_status(entry.status()) else {
                    continue;
                };
                let Some(delta) = entry.index_to_workdir().or_else(|| entry.head_to_index()) else {
                    continue;
                };
                let Some(path) = delta.new_file().path() else {
                    continue;
                };
                if change.kind == Change::Renamed {
                    change.original = entry
                        .head_to_index()
                        .filter(|d| d.status() == Delta::Renamed)
                        .or_else(|| entry.index_to_workdir())
                        .and_then(|d| d.old_file().path().map(Arc::from));
                }
                for displayed in displayed_paths(&aliases, path) {
                    result.changes.insert(displayed, change.clone());
                }
            }
            result.read_untracked(&repository, &aliases, precompose);
        }
        result
    }

    fn read_untracked(
        &mut self,
        repository: &Repository,
        aliases: &HashMap<PathBuf, Vec<&Path>>,
        precompose: bool,
    ) {
        // Literal pathspecs restrict libgit2's worktree iterator to direct
        // children. Git still handles ignore rules and index comparisons.
        let mut options = DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .disable_pathspec_match(true);
        let mut has_files = false;
        for (relative, dirs) in aliases {
            let Ok(entries) = std::fs::read_dir(dirs[0]) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_file() || kind.is_symlink())
                {
                    let name = PathBuf::from(entry.file_name());
                    let name = if precompose {
                        composed_path(&name).unwrap_or(name)
                    } else {
                        name
                    };
                    options.pathspec(relative.join(name));
                    has_files = true;
                }
            }
        }
        // An empty pathspec would select the entire worktree.
        if !has_files {
            return;
        }
        let Ok(diff) = repository.diff_index_to_workdir(None, Some(&mut options)) else {
            return;
        };
        for delta in diff
            .deltas()
            .filter(|delta| delta.status() == Delta::Untracked)
        {
            let Some(path) = delta.new_file().path() else {
                continue;
            };
            for displayed in displayed_paths(aliases, path) {
                self.changes
                    .entry(displayed)
                    .and_modify(|change| change.unstaged = true)
                    .or_insert(GitChange {
                        kind: Change::Untracked,
                        staged: false,
                        unstaged: true,
                        original: None,
                    });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn snapshot_reads_index_and_worktree_at_the_displayed_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = Repository::init(root).unwrap();
        let mut index = repo.index().unwrap();
        for (name, text) in [
            ("guide.md", "initial"),
            ("draft.md", "rename me"),
            ("old.org", "removed"),
            (".gitignore", "cache/"),
        ] {
            fs::write(root.join(name), text).unwrap();
            index.add_path(Path::new(name)).unwrap();
        }
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("Editor", "editor@example.org").unwrap();
        repo.commit(Some("HEAD"), &author, &author, "Initial files", &tree, &[])
            .unwrap();
        fs::create_dir(root.join("notes")).unwrap();
        fs::rename(root.join("draft.md"), root.join("notes/手册.md")).unwrap();
        index.remove_path(Path::new("draft.md")).unwrap();
        index.add_path(Path::new("notes/手册.md")).unwrap();
        fs::write(root.join("guide.md"), "staged").unwrap();
        index.add_path(Path::new("guide.md")).unwrap();
        fs::write(root.join("new.org"), "added").unwrap();
        index.add_path(Path::new("new.org")).unwrap();
        index.write().unwrap();
        fs::write(root.join("guide.md"), "staged plus edits").unwrap();
        fs::remove_file(root.join("old.org")).unwrap();
        fs::write(root.join("notes/local.md"), "untracked").unwrap();
        fs::create_dir(root.join("cache")).unwrap();
        fs::write(root.join("cache/temp.md"), "ignored").unwrap();

        let dirs = [root.to_owned(), root.join("notes"), root.join("cache")].into();
        let snapshot = GitSnapshot::read(&dirs);
        let change = |path: &str| snapshot.changes[&root.join(path)].clone();
        assert_eq!(
            change("guide.md"),
            GitChange {
                kind: Change::Modified,
                original: None,
                staged: true,
                unstaged: true
            }
        );
        assert_eq!(change("notes/手册.md").kind, Change::Renamed);
        assert_eq!(
            change("notes/手册.md").original.as_deref(),
            Some(Path::new("draft.md"))
        );
        assert_eq!(change("new.org").kind, Change::Added);
        assert_eq!(change("old.org").kind, Change::Deleted);
        assert_eq!(change("notes/local.md").kind, Change::Untracked);
        assert_eq!(snapshot.changes.len(), 5);
        assert_eq!(
            GitChange::from_status(Status::CONFLICTED).unwrap().kind,
            Change::Conflict
        );
        let notes_only = GitSnapshot::read(&[root.join("notes")].into());
        assert_eq!(notes_only.changes.len(), 2);
        assert_eq!(
            notes_only.changes[&root.join("notes/手册.md")],
            change("notes/手册.md")
        );
        fs::write(root.join("guide.md"), "staged").unwrap();
        assert!(!GitSnapshot::read(&dirs).changes[&root.join("guide.md")].unstaged);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn precomposed_git_paths_match_directory_entries() {
        let temp = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp.path()).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.precomposeunicode", true)
            .unwrap();
        let dir = temp.path().join("cafe\u{301}");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("re\u{301}sume\u{301}.md");
        fs::write(&path, "notes").unwrap();
        let dirs = [dir.clone()].into();
        assert_eq!(
            GitSnapshot::read(&dirs).change(&path).unwrap().kind,
            Change::Untracked
        );
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("café/résumé.md")).unwrap();
        index.write().unwrap();
        assert_eq!(
            GitSnapshot::read(&dirs).change(&path).unwrap().kind,
            Change::Added
        );
    }

    #[test]
    fn deleted_directory_keeps_indexed_files_visible_until_restored() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let repo = Repository::init(root).unwrap();
        let dir = root.join("archive").join("notes");
        let file = dir.join("outline.md");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&file, "# Notes").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(file.strip_prefix(root).unwrap()).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("Editor", "editor@example.org").unwrap();
        repo.commit(Some("HEAD"), &author, &author, "Add notes", &tree, &[])
            .unwrap();

        let dirs = [dir.clone()].into();
        fs::remove_dir_all(root.join("archive")).unwrap();
        let deleted = GitSnapshot::read(&dirs);
        assert!(deleted.watched.contains(root));
        assert_eq!(deleted.changes[&file].kind, Change::Deleted);
        index.remove_path(file.strip_prefix(root).unwrap()).unwrap();
        index.write().unwrap();
        assert!(GitSnapshot::read(&dirs).changes[&file].staged);

        fs::create_dir_all(&dir).unwrap();
        fs::write(&file, "# Restored").unwrap();
        let restored = GitSnapshot::read(&dirs);
        assert!(restored.watched.contains(&dir));
        assert!(restored.changes[&file].staged && restored.changes[&file].unstaged);
    }
}
