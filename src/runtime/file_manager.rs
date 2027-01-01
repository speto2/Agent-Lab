use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::runtime::folders;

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
