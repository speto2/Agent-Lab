use crate::runtime::folders::{EntryKind, FolderEntry, FolderListing, ListError};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub enum Level {
    Loading,
    Listed(FolderListing),
    Failed(ListError),
}

pub struct FolderTree {
    pub lab_id: Uuid,
    pub root: PathBuf,
    levels: HashMap<PathBuf, Level>,
}

pub enum TreeRow<'a> {
    Entry {
        depth: usize,
        entry: &'a FolderEntry,
        expanded: bool,
    },
    Loading {
        depth: usize,
    },
    Message {
        depth: usize,
        text: String,
    },
}

impl FolderTree {
    pub fn new(lab_id: Uuid, root: PathBuf) -> Self {
        let mut levels = HashMap::new();
        levels.insert(root.clone(), Level::Loading);
        Self {
            lab_id,
            root,
            levels,
        }
    }

    pub fn is_expanded(&self, dir: &Path) -> bool {
        self.levels.contains_key(dir)
    }

    pub fn toggle(&mut self, dir: &Path) -> Option<PathBuf> {
        if dir == self.root.as_path() {
            return None;
        }
        if self.levels.contains_key(dir) {
            self.levels.retain(|key, _| !key.starts_with(dir));
            None
        } else {
            self.levels.insert(dir.to_path_buf(), Level::Loading);
            Some(dir.to_path_buf())
        }
    }

    pub fn open_levels(&self) -> Vec<PathBuf> {
        let mut keys: Vec<PathBuf> = self.levels.keys().cloned().collect();
        keys.sort();
        keys
    }

    pub fn apply_listing(
        &mut self,
        lab_id: Uuid,
        path: &Path,
        result: Result<FolderListing, ListError>,
    ) -> bool {
        if lab_id != self.lab_id {
            return false;
        }
        if !self.levels.contains_key(path) {
            return false;
        }
        let level = match result {
            Ok(listing) => Level::Listed(listing),
            Err(err) => Level::Failed(err),
        };
        self.levels.insert(path.to_path_buf(), level);
        true
    }

    pub fn rows(&self) -> Vec<TreeRow<'_>> {
        let mut rows = Vec::new();
        self.collect_rows(&self.root, 0, &mut rows);
        rows
    }

    fn collect_rows<'a>(&'a self, dir: &'a Path, depth: usize, rows: &mut Vec<TreeRow<'a>>) {
        let Some(level) = self.levels.get(dir) else {
            return;
        };
        match level {
            Level::Loading => {
                rows.push(TreeRow::Loading { depth });
            }
            Level::Failed(err) => {
                let text = match err {
                    ListError::NotFound => "Folder not found".to_string(),
                    ListError::NoPermission => "No permission".to_string(),
                    ListError::Outside => "Outside this Lab's folders".to_string(),
                    ListError::Other(text) => text.clone(),
                };
                rows.push(TreeRow::Message { depth, text });
            }
            Level::Listed(listing) => {
                if listing.entries.is_empty() {
                    rows.push(TreeRow::Message {
                        depth,
                        text: "Empty".to_string(),
                    });
                }
                for entry in &listing.entries {
                    let expanded = self.levels.contains_key(&entry.path);
                    rows.push(TreeRow::Entry {
                        depth,
                        entry,
                        expanded,
                    });
                    if entry.kind == EntryKind::Dir && expanded {
                        self.collect_rows(&entry.path, depth + 1, rows);
                    }
                }
                if listing.read > listing.entries.len() {
                    let text = if listing.more_than_read {
                        format!(
                            "More than {} entries, {} shown",
                            listing.read,
                            listing.entries.len()
                        )
                    } else {
                        format!("{} more not shown", listing.read - listing.entries.len())
                    };
                    rows.push(TreeRow::Message { depth, text });
                }
            }
        }
    }
}
