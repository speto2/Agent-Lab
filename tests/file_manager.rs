use agent_lab::runtime::file_manager::{file_uri, reveal, reveal_target, show_args, RevealError};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-lab-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn file_uri_percent_encodes_special_characters() {
    let dir = temp_dir();
    let name = "test file,with#hash%quote'newline\né.txt";
    let path = dir.join(name);
    fs::write(&path, "").unwrap();

    let uri = file_uri(&path);
    assert!(uri.starts_with("file://"));
    assert!(uri.ends_with("/test%20file%2Cwith%23hash%25quote%27newline%0A%C3%A9.txt"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_returns_file_and_is_dir_false() {
    let dir = temp_dir();
    let file = dir.join("test.txt");
    fs::write(&file, "").unwrap();

    let (canonical, is_dir) = reveal_target(&file, std::slice::from_ref(&dir)).unwrap();
    assert_eq!(canonical, fs::canonicalize(&file).unwrap());
    assert!(!is_dir);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_returns_folder_and_is_dir_true() {
    let dir = temp_dir();
    let folder = dir.join("subfolder");
    fs::create_dir(&folder).unwrap();

    let (canonical, is_dir) = reveal_target(&folder, std::slice::from_ref(&dir)).unwrap();
    assert_eq!(canonical, fs::canonicalize(&folder).unwrap());
    assert!(is_dir);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_deleted_file_returns_parent() {
    let dir = temp_dir();
    let file = dir.join("gone.txt");
    fs::write(&file, "").unwrap();
    fs::remove_file(&file).unwrap();

    let (canonical, is_dir) = reveal_target(&file, std::slice::from_ref(&dir)).unwrap();
    assert_eq!(canonical, fs::canonicalize(&dir).unwrap());
    assert!(is_dir);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_missing_lab_root_is_not_found() {
    let dir = temp_dir();
    let root = dir.join("root");
    let file = root.join("file.txt");

    let err = reveal_target(&file, &[root]).unwrap_err();
    assert_eq!(err, RevealError::NotFound);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_missing_path_with_file_parent_returns_root() {
    let dir = temp_dir();
    let root = dir.join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "").unwrap();

    let (canonical, is_dir) = reveal_target(
        &root.join("file.txt").join("child"),
        std::slice::from_ref(&root),
    )
    .unwrap();
    assert_eq!(canonical, fs::canonicalize(&root).unwrap());
    assert!(is_dir);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_permission_denied_returns_no_permission() {
    let dir = temp_dir();
    let root = dir.join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("secret.txt"), "").unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o000)).unwrap();

    let err = reveal_target(&root.join("secret.txt"), std::slice::from_ref(&root)).unwrap_err();
    assert_eq!(err, RevealError::NoPermission);

    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reveal_target_symlink_escaping_root_is_outside() {
    let dir = temp_dir();
    let root = dir.join("root");
    let outside = dir.join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

    let through_link = root.join("link").join("secret.txt");
    assert!(through_link.exists());

    let err = reveal_target(&through_link, &[root]).unwrap_err();
    assert_eq!(err, RevealError::Outside);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn show_args_for_file_uses_show_items() {
    let path = Path::new("/tmp/agent-lab-test/file.txt");
    let args = show_args(path, false);
    assert_eq!(
        args,
        vec![
            "--session",
            "--print-reply",
            "--reply-timeout=5000",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            "array:string:file:///tmp/agent-lab-test/file.txt",
            "string:",
        ]
    );
}

#[test]
fn show_args_for_folder_uses_show_folders() {
    let path = Path::new("/tmp/agent-lab-test/sub");
    let args = show_args(path, true);
    assert_eq!(
        args,
        vec![
            "--session",
            "--print-reply",
            "--reply-timeout=5000",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowFolders",
            "array:string:file:///tmp/agent-lab-test/sub",
            "string:",
        ]
    );
}

#[tokio::test]
async fn reveal_with_true_program_is_ok() {
    let dir = temp_dir();
    let file = dir.join("test.txt");
    fs::write(&file, "").unwrap();

    reveal("true", &file, std::slice::from_ref(&dir))
        .await
        .unwrap();

    fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn reveal_with_false_program_is_no_file_manager() {
    let dir = temp_dir();
    let file = dir.join("test.txt");
    fs::write(&file, "").unwrap();

    let err = reveal("false", &file, std::slice::from_ref(&dir))
        .await
        .unwrap_err();
    assert_eq!(err, RevealError::NoFileManager);

    fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn reveal_with_missing_program_is_no_file_manager() {
    let dir = temp_dir();
    let file = dir.join("test.txt");
    fs::write(&file, "").unwrap();

    let err = reveal("/nonexistent-agent-lab", &file, std::slice::from_ref(&dir))
        .await
        .unwrap_err();
    assert_eq!(err, RevealError::NoFileManager);

    fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn reveal_outside_path_is_outside() {
    let dir = temp_dir();
    let root = dir.join("root");
    let outside = dir.join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    let file = outside.join("file.txt");
    fs::write(&file, "").unwrap();

    let err = reveal("true", &file, std::slice::from_ref(&root))
        .await
        .unwrap_err();
    assert_eq!(err, RevealError::Outside);

    fs::remove_dir_all(&dir).unwrap();
}
