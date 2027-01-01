use agent_lab::runtime::folders::{list_folder, EntryKind, ListError, MAX_READ, MAX_SHOWN};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-lab-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn folders_sort_before_files() {
    let dir = temp_dir();
    fs::create_dir(dir.join("zebra")).unwrap();
    fs::create_dir(dir.join("apple")).unwrap();
    fs::write(dir.join("beta.txt"), "").unwrap();
    fs::write(dir.join("alpha.txt"), "").unwrap();

    let listing = list_folder(&dir).unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["apple", "zebra", "alpha.txt", "beta.txt"]);
    assert_eq!(listing.entries[0].kind, EntryKind::Dir);
    assert_eq!(listing.entries[2].kind, EntryKind::File);
    assert_eq!(listing.entries[0].path, dir.join("apple"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn hidden_files_are_listed() {
    let dir = temp_dir();
    fs::write(dir.join(".hidden"), "").unwrap();
    fs::write(dir.join("visible"), "").unwrap();

    let listing = list_folder(&dir).unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, [".hidden", "visible"]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn control_characters_in_names_become_question_marks() {
    let dir = temp_dir();
    fs::write(dir.join("bad\nname"), "").unwrap();

    let listing = list_folder(&dir).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].name, "bad?name");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn symlink_to_current_dir_is_listed_as_symlink() {
    let dir = temp_dir();
    std::os::unix::fs::symlink(".", dir.join("loop")).unwrap();

    let listing = list_folder(&dir).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].name, "loop");
    assert_eq!(listing.entries[0].kind, EntryKind::Symlink);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn listing_keeps_first_max_shown_entries() {
    let dir = temp_dir();
    for i in 0..600 {
        fs::write(dir.join(format!("f{i:04}")), "").unwrap();
    }

    let listing = list_folder(&dir).unwrap();
    assert_eq!(listing.entries.len(), MAX_SHOWN);
    assert_eq!(listing.read, 600);
    assert!(!listing.more_than_read);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn listing_stops_at_max_read_and_flags_more() {
    let dir = temp_dir();
    for i in 0..5001 {
        fs::write(dir.join(format!("f{i:05}")), "").unwrap();
    }

    let listing = list_folder(&dir).unwrap();
    assert_eq!(listing.read, MAX_READ);
    assert!(listing.more_than_read);
    assert_eq!(listing.entries.len(), MAX_SHOWN);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn missing_folder_is_not_found() {
    let dir = std::env::temp_dir().join(format!("agent-lab-test-missing-{}", uuid::Uuid::new_v4()));
    assert_eq!(list_folder(&dir).unwrap_err(), ListError::NotFound);
}

#[test]
fn unreadable_folder_is_no_permission() {
    let dir = temp_dir();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();

    let err = list_folder(&dir).unwrap_err();

    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(err, ListError::NoPermission);
}
