use crate::runtime::folders::{EntryKind, FolderEntry, FolderListing, ListError};
use eframe::egui;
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
                    let expanded = entry.kind == EntryKind::Dir
                        && self.levels.len() > 1
                        && self.levels.contains_key(&entry.path);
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

pub enum TreeAction {
    Toggle(PathBuf),
    Open(PathBuf),
    Refresh,
    Close,
}

const PANEL_SIZE: egui::Vec2 = egui::vec2(320.0, 420.0);
const INDENT: f32 = 16.0;

pub fn show_folder_panel(
    ctx: &egui::Context,
    tree: &FolderTree,
    id: egui::Id,
    default_pos: egui::Pos2,
) -> Vec<TreeAction> {
    let mut actions = Vec::new();
    let mut open = true;
    let rows = tree.rows();
    egui::Window::new(panel_title(&tree.root))
        .id(id)
        .default_pos(default_pos)
        .open(&mut open)
        .resizable(true)
        .default_size(PANEL_SIZE)
        .show(ctx, |ui| {
            if ui.button("Refresh").clicked() {
                actions.push(TreeAction::Refresh);
            }
            let row_height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().show_rows(ui, row_height, rows.len(), |ui, row_range| {
                for index in row_range {
                    show_row(ui, &rows[index], &mut actions);
                }
            });
        });
    if !open {
        actions.push(TreeAction::Close);
    }
    actions
}

fn panel_title(root: &Path) -> String {
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());
    name.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn show_row(ui: &mut egui::Ui, row: &TreeRow<'_>, actions: &mut Vec<TreeAction>) {
    match row {
        TreeRow::Entry {
            depth,
            entry,
            expanded,
        } => {
            ui.horizontal(|ui| {
                ui.add_space(*depth as f32 * INDENT);
                if entry.kind == EntryKind::Dir {
                    let chevron = if *expanded { "▼" } else { "▶" };
                    if ui.button(chevron).clicked() {
                        actions.push(TreeAction::Toggle(entry.path.clone()));
                    }
                }
                let label = match entry.kind {
                    EntryKind::Symlink => format!("{} (link)", entry.name),
                    _ => entry.name.clone(),
                };
                if ui
                    .add(
                        egui::Label::new(label)
                            .sense(egui::Sense::click())
                            .truncate(),
                    )
                    .clicked()
                {
                    actions.push(TreeAction::Open(entry.path.clone()));
                }
            });
        }
        TreeRow::Loading { depth } => {
            ui.horizontal(|ui| {
                ui.add_space(*depth as f32 * INDENT);
                ui.label("Loading…");
            });
        }
        TreeRow::Message { depth, text } => {
            ui.horizontal(|ui| {
                ui.add_space(*depth as f32 * INDENT);
                ui.label(text);
            });
        }
    }
}
