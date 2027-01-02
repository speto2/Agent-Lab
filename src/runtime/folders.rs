use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::db::{DbError, Store};
use crate::model::Lab;
use crate::runtime::protocol::RuntimeEvent;
use crate::runtime::scheduler::resolve_linked_dirs;

pub const MAX_READ: usize = 5_000;
pub const MAX_SHOWN: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderListing {
    pub entries: Vec<FolderEntry>,
    pub read: usize,
    pub more_than_read: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListError {
    NotFound,
    NoPermission,
    Outside,
    Other(String),
}

pub fn list_folder(dir: &Path) -> Result<FolderListing, ListError> {
    let read_dir = fs::read_dir(dir).map_err(map_io_error)?;
    let mut entries: Vec<FolderEntry> = Vec::new();
    let mut more_than_read = false;
    for entry in read_dir {
        if entries.len() >= MAX_READ {
            more_than_read = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let kind = if file_type.is_symlink() {
            EntryKind::Symlink
        } else if file_type.is_dir() {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        entries.push(FolderEntry {
            name: sanitize_name(&entry.file_name().to_string_lossy()),
            path: entry.path(),
            kind,
        });
    }
    let read = entries.len();
    entries.sort_by(|a, b| {
        let rank = |entry: &FolderEntry| match entry.kind {
            EntryKind::Dir => 0,
            _ => 1,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    entries.truncate(MAX_SHOWN);
    Ok(FolderListing {
        entries,
        read,
        more_than_read,
    })
}

pub fn path_inside(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    for root in roots {
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        if canonical.starts_with(canonical_root) {
            return Some(canonical);
        }
    }
    None
}

pub fn lab_roots(store: &Store, lab_id: Uuid) -> Result<Vec<PathBuf>, DbError> {
    let labs = store.load_all_labs()?;
    let labs_by_id: HashMap<Uuid, Lab> = labs.into_iter().map(|lab| (lab.id, lab)).collect();
    let Some(lab) = labs_by_id.get(&lab_id) else {
        return Ok(Vec::new());
    };
    let links = store.load_all_links()?;
    let mut roots = lab.all_folders();
    roots.extend(resolve_linked_dirs(lab_id, &labs_by_id, &links));
    Ok(roots)
}

pub fn list_in_lab(store: &Store, lab_id: Uuid, path: &Path) -> Result<FolderListing, ListError> {
    let roots = lab_roots(store, lab_id)
        .map_err(|err| ListError::Other(format!("Could not read Lab folders: {err}")))?;
    if path_inside(path, &roots).is_none() {
        return Err(match path.try_exists() {
            Ok(true) => ListError::Outside,
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => ListError::NoPermission,
            _ => ListError::NotFound,
        });
    }
    list_folder(path)
}

pub fn spawn_list_folder(
    store: Store,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
    lab_id: Uuid,
    path: PathBuf,
) {
    tokio::task::spawn_blocking(move || {
        let result = list_in_lab(&store, lab_id, &path);
        let _ = event_tx.send(RuntimeEvent::FolderListed {
            lab_id,
            path,
            result,
        });
        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}

fn sanitize_name(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn map_io_error(err: io::Error) -> ListError {
    match err.kind() {
        io::ErrorKind::NotFound => ListError::NotFound,
        io::ErrorKind::PermissionDenied => ListError::NoPermission,
        _ => ListError::Other(err.to_string()),
    }
}
