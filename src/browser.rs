//! Filesystem-only folder browser used by the in-window **O** overlay.
//!
//! The browser deliberately has no Slint dependency. It keeps its marks while
//! the user moves between folders, so several folders can be collected before
//! they are added to the slideshow.

use crate::library;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_parent: bool,
}

#[derive(Clone, Debug)]
pub struct FolderBrowser {
    pub visible: bool,
    pub dir: PathBuf,
    pub entries: Vec<BrowserEntry>,
    pub cursor: usize,
    pub marked: BTreeSet<PathBuf>,
    pub status: String,
}

impl Default for FolderBrowser {
    fn default() -> Self {
        Self {
            visible: false,
            dir: PathBuf::new(),
            entries: Vec::new(),
            cursor: 0,
            marked: BTreeSet::new(),
            status: String::new(),
        }
    }
}

impl FolderBrowser {
    /// Open at `start`, falling back to the home folder if it is not usable.
    pub fn new(start: PathBuf) -> Self {
        let start = if start.is_dir() { start } else { home_dir() };
        let mut browser = Self {
            visible: true,
            dir: start.clone(),
            ..Self::default()
        };
        browser.load(start, None);
        browser
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.status.clear();
    }

    /// Read a folder, optionally revealing a child after going back up.
    pub fn load(&mut self, dir: PathBuf, reveal: Option<PathBuf>) {
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        self.dir = dir.clone();
        self.status.clear();
        if !dir.is_dir() {
            self.entries.clear();
            self.cursor = 0;
            self.status = format!("Not a folder: {}", dir.display());
            return;
        }

        let (entries, error) = read_entries(&dir);
        self.entries = entries;
        self.cursor = reveal
            .as_ref()
            .and_then(|path| self.entries.iter().position(|entry| &entry.path == path))
            .unwrap_or(0)
            .min(self.entries.len().saturating_sub(1));
        if let Some(error) = error {
            self.status = error;
        }
    }

    /// Move the list cursor without wrapping, like Cliamp's file browser.
    pub fn move_cursor(&mut self, delta: i32) {
        if self.entries.is_empty() {
            self.cursor = 0;
            return;
        }
        let next = self.cursor as i64 + i64::from(delta);
        self.cursor = next.clamp(0, self.entries.len() as i64 - 1) as usize;
    }

    pub fn select(&mut self, index: usize) {
        if self.entries.is_empty() {
            self.cursor = 0;
        } else {
            self.cursor = index.min(self.entries.len() - 1);
        }
    }

    /// Enter the highlighted folder. The parent row goes to the parent folder.
    pub fn descend(&mut self) -> bool {
        let Some(entry) = self.entries.get(self.cursor).cloned() else {
            return false;
        };
        if !entry.is_dir {
            return false;
        }
        let reveal = entry.is_parent.then(|| self.dir.clone());
        self.load(entry.path, reveal);
        true
    }

    pub fn go_parent(&mut self) -> bool {
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else {
            return false;
        };
        if parent == self.dir {
            return false;
        }
        let reveal = self.dir.clone();
        self.load(parent, Some(reveal));
        true
    }

    /// Toggle the highlighted folder and advance, matching Cliamp's Space key.
    /// The parent row and files cannot be marked.
    pub fn toggle_mark(&mut self) {
        let Some(entry) = self.entries.get(self.cursor).cloned() else {
            return;
        };
        if !entry.is_dir || entry.is_parent {
            return;
        }
        if !self.marked.remove(&entry.path) {
            self.marked.insert(entry.path);
        }
        if self.cursor + 1 < self.entries.len() {
            self.cursor += 1;
        }
    }

    /// Marked folders, with children omitted when an ancestor is also marked.
    /// This avoids counting the same media twice for overlapping selections.
    pub fn marked_folders(&self) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = self.marked.iter().cloned().collect();
        folders.sort_by(|a, b| library::compare_names(&a.to_string_lossy(), &b.to_string_lossy()));
        let all = folders.clone();
        folders.retain(|folder| {
            !all.iter()
                .any(|other| other != folder && folder.starts_with(other))
        });
        folders
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Parent row first, then visible directories in natural order. Files are not
/// useful in a folder-selection browser and are intentionally omitted.
fn read_entries(dir: &Path) -> (Vec<BrowserEntry>, Option<String>) {
    let mut entries = Vec::new();
    if let Some(parent) = dir.parent().filter(|parent| *parent != dir) {
        entries.push(BrowserEntry {
            name: "..".into(),
            path: parent.to_path_buf(),
            is_dir: true,
            is_parent: true,
        });
    }

    match std::fs::read_dir(dir) {
        Ok(read_dir) => {
            let mut folders = Vec::new();
            for entry in read_dir.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let is_dir = entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && path.is_dir()));
                if is_dir {
                    folders.push(BrowserEntry {
                        name: name.to_string_lossy().into_owned(),
                        path,
                        is_dir: true,
                        is_parent: false,
                    });
                }
            }
            folders.sort_by(|a, b| library::compare_names(&a.name, &b.name));
            entries.extend(folders);
            (entries, None)
        }
        Err(error) => (
            entries,
            Some(format!("Could not read {}: {error}", dir.display())),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_parent_and_directories_in_natural_order() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["cd 10", "CD 2", "alpha"] {
            fs::create_dir(directory.path().join(name)).unwrap();
        }
        fs::write(directory.path().join("notes.txt"), b"").unwrap();
        fs::create_dir(directory.path().join(".hidden")).unwrap();

        let browser = FolderBrowser::new(directory.path().to_path_buf());
        assert_eq!(browser.entries[0].name, "..");
        assert_eq!(
            browser
                .entries
                .iter()
                .skip(1)
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "CD 2", "cd 10"]
        );
        assert!(browser.entries.iter().all(|entry| entry.is_dir));
    }

    #[test]
    fn navigation_and_marks_survive_folder_changes() {
        let directory = tempfile::tempdir().unwrap();
        let album = directory.path().join("album");
        let other = directory.path().join("other");
        fs::create_dir(&album).unwrap();
        fs::create_dir(&other).unwrap();
        fs::create_dir(album.join("nested")).unwrap();
        let mut browser = FolderBrowser::new(directory.path().to_path_buf());

        browser.select(1);
        browser.toggle_mark();
        assert!(browser.marked.contains(&album));
        browser.select(1);
        assert!(browser.descend());
        assert_eq!(browser.dir, album);
        assert!(browser.go_parent());
        assert_eq!(browser.dir, directory.path());
        assert!(browser.marked.contains(&album));

        browser.select(2);
        browser.toggle_mark();
        assert_eq!(browser.marked_folders().len(), 2);
        browser.close();
        assert!(!browser.visible);
    }

    #[test]
    fn nested_marks_are_counted_once() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join("parent");
        let child = parent.join("child");
        fs::create_dir_all(&child).unwrap();
        let mut browser = FolderBrowser::new(directory.path().to_path_buf());
        browser.marked.insert(parent.clone());
        browser.marked.insert(child);
        assert_eq!(browser.marked_folders(), vec![parent]);
    }
}
