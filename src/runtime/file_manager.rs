use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::db::Store;
use crate::runtime::folders;
use crate::runtime::protocol::RuntimeEvent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevealError {
    NotFound,
    NoPermission,
    Outside,
    NoFileManager,
}

impl fmt::Display for RevealError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            RevealError::NotFound => "Folder not found",
            RevealError::NoPermission => "No permission",
            RevealError::Outside => "Outside this Lab's folders",
            RevealError::NoFileManager => "No file manager answered",
        };
        f.write_str(message)
    }
}

pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(*byte as char);
            }
            _ => {
                uri.push('%');
                uri.push_str(&format!("{:02X}", byte));
            }
        }
    }
    uri
}

pub fn reveal_target(path: &Path, roots: &[PathBuf]) -> Result<(PathBuf, bool), RevealError> {
    let mut candidate = path.to_path_buf();
    let is_dir = loop {
        match fs::metadata(&candidate) {
            Ok(meta) if meta.is_dir() || candidate == path => break meta.is_dir(),
            Ok(_) => {
                if !candidate.pop() {
                    return Err(RevealError::NotFound);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                return Err(RevealError::NoPermission);
            }
            Err(_) => {
                if !candidate.pop() {
                    return Err(RevealError::NotFound);
                }
            }
        }
    };
    match folders::path_inside(&candidate, roots) {
        Some(canonical) => Ok((canonical, is_dir)),
        None if candidate == path => Err(RevealError::Outside),
        None => Err(RevealError::NotFound),
    }
}

pub fn show_args(target: &Path, is_dir: bool) -> Vec<String> {
    let method = if is_dir {
        "org.freedesktop.FileManager1.ShowFolders"
    } else {
        "org.freedesktop.FileManager1.ShowItems"
    };
    vec![
        "--session".to_string(),
        "--print-reply".to_string(),
        "--reply-timeout=5000".to_string(),
        "--dest=org.freedesktop.FileManager1".to_string(),
        "--type=method_call".to_string(),
        "/org/freedesktop/FileManager1".to_string(),
        method.to_string(),
        format!("array:string:{}", file_uri(target)),
        "string:".to_string(),
    ]
}

pub async fn reveal(program: &str, path: &Path, roots: &[PathBuf]) -> Result<(), RevealError> {
    let (owned_path, owned_roots) = (path.to_path_buf(), roots.to_vec());
    let (target, is_dir) =
        tokio::task::spawn_blocking(move || reveal_target(&owned_path, &owned_roots))
            .await
            .unwrap_or_else(|err| {
                tracing::warn!("Failed to resolve reveal target: {err}");
                Err(RevealError::NotFound)
            })?;
    let args = show_args(&target, is_dir);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = crate::runtime::protocol::run_discovery_command(
        program,
        &refs,
        std::time::Duration::from_secs(6),
    )
    .await;
    match output {
        Some(out) if out.status.success() => Ok(()),
        _ => Err(RevealError::NoFileManager),
    }
}

pub fn spawn_reveal(
    store: Store,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
    lab_id: Uuid,
    path: PathBuf,
) {
    tokio::spawn(async move {
        let roots =
            match tokio::task::spawn_blocking(move || folders::lab_roots(&store, lab_id)).await {
                Ok(Ok(roots)) => roots,
                Ok(Err(err)) => {
                    tracing::warn!("Failed to read Lab folders for reveal: {err}");
                    Vec::new()
                }
                Err(err) => {
                    tracing::warn!("Failed to join Lab folder lookup: {err}");
                    Vec::new()
                }
            };
        if let Err(err) = reveal("dbus-send", &path, &roots).await {
            let _ = event_tx.send(RuntimeEvent::RevealFailed {
                path,
                message: err.to_string(),
            });
        }
        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}
