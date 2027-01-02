use agent_lab::db::Store;
use agent_lab::model::{Lab, LabLink, LinkKind};
use agent_lab::runtime::folders::{
    lab_roots, list_folder, list_in_lab, path_inside, EntryKind, ListError, MAX_READ, MAX_SHOWN,
};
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

#[test]
fn path_inside_accepts_file_under_root() {
    let dir = temp_dir();
    let file = dir.join("notes.txt");
    fs::write(&file, "").unwrap();

    let canonical = fs::canonicalize(&file).unwrap();
    assert_eq!(
        path_inside(&file, std::slice::from_ref(&dir)),
        Some(canonical)
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn path_inside_rejects_parent_escape() {
    let dir = temp_dir();
    let root = dir.join("root");
    let sibling = dir.join("sibling");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("secret.txt"), "").unwrap();

    let escape = root.join("..").join("sibling").join("secret.txt");
    assert!(escape.exists());
    assert_eq!(path_inside(&escape, &[root]), None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn path_inside_rejects_symlink_pointing_outside_root() {
    let dir = temp_dir();
    let root = dir.join("root");
    let outside = dir.join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

    let through_link = root.join("link").join("secret.txt");
    assert!(through_link.exists());
    assert_eq!(path_inside(&through_link, &[root]), None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn path_inside_rejects_sibling_sharing_string_prefix() {
    let dir = temp_dir();
    let b = dir.join("b");
    let bc = dir.join("bc");
    fs::create_dir(&b).unwrap();
    fs::create_dir(&bc).unwrap();
    fs::write(bc.join("file.txt"), "").unwrap();

    let target = bc.join("file.txt");
    assert!(target.exists());
    assert_eq!(path_inside(&target, &[b]), None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn path_inside_missing_path_is_none() {
    let dir = temp_dir();
    let missing = dir.join("nope");
    assert!(!missing.exists());
    assert_eq!(path_inside(&missing, std::slice::from_ref(&dir)), None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lab_roots_returns_root_extra_and_shared_linked_dirs() {
    let store = Store::open_in_memory().unwrap();
    let dir = temp_dir();
    let root = dir.join("root");
    let extra = dir.join("extra");
    let linked = dir.join("linked");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&extra).unwrap();
    fs::create_dir(&linked).unwrap();

    let mut lab = Lab::new("main", root.clone(), [0.0, 0.0]);
    lab.extra_dirs.push(extra.clone());
    store.upsert_lab(&lab).unwrap();

    let other = Lab::new("other", linked.clone(), [100.0, 0.0]);
    store.upsert_lab(&other).unwrap();

    let link = LabLink::new(lab.id, other.id, LinkKind::SharedFolder, "shared", true);
    store.upsert_link(&link).unwrap();

    let mut roots = lab_roots(&store, lab.id).unwrap();
    roots.sort();
    let mut expected = vec![root, extra, linked];
    expected.sort();
    assert_eq!(roots, expected);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn list_in_lab_lists_inside_and_rejects_outside() {
    let store = Store::open_in_memory().unwrap();
    let dir = temp_dir();
    let root = dir.join("root");
    let inside = root.join("inside");
    let outside = dir.join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&inside).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(inside.join("notes.txt"), "").unwrap();
    fs::write(outside.join("secret.txt"), "").unwrap();

    let lab = Lab::new("main", root, [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();

    let listing = list_in_lab(&store, lab.id, &inside).unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["notes.txt"]);

    assert_eq!(
        list_in_lab(&store, lab.id, &outside).unwrap_err(),
        ListError::Outside
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn list_in_lab_reports_db_failure_instead_of_outside() {
    let dir = temp_dir();
    let db_path = dir.join("store.db");
    let store = Store::open(&db_path).unwrap();
    let root = dir.join("root");
    let inside = root.join("inside");
    fs::create_dir_all(&inside).unwrap();

    let lab = Lab::new("main", root, [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();

    let breaker = rusqlite::Connection::open(&db_path).unwrap();
    breaker.execute_batch("DROP TABLE labs").unwrap();

    let err = list_in_lab(&store, lab.id, &inside).unwrap_err();
    match err {
        ListError::Other(msg) => assert!(msg.starts_with("Could not read Lab folders"), "{msg}"),
        other => panic!("expected ListError::Other, got {other:?}"),
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn list_in_lab_locked_parent_is_no_permission() {
    let store = Store::open_in_memory().unwrap();
    let dir = temp_dir();
    let root = dir.join("root");
    let locked = root.join("locked");
    let sub = locked.join("sub");
    fs::create_dir_all(&sub).unwrap();

    let lab = Lab::new("main", root, [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let err = list_in_lab(&store, lab.id, &sub).unwrap_err();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(err, ListError::NoPermission);
}
