use agent_lab::runtime::folders::{EntryKind, FolderEntry, FolderListing, ListError};
use agent_lab::ui::folder_tree::{show_folder_panel, FolderTree, TreeAction, TreeRow};
use eframe::egui;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn entry_at(name: &str, kind: EntryKind, path: PathBuf) -> FolderEntry {
    FolderEntry {
        name: name.to_string(),
        path,
        kind,
    }
}

fn listing(entries: Vec<FolderEntry>) -> FolderListing {
    let read = entries.len();
    FolderListing {
        entries,
        read,
        more_than_read: false,
    }
}

fn root_path() -> PathBuf {
    PathBuf::from("/root")
}

fn list_root_with_dir(tree: &mut FolderTree, name: &str, dir: &Path) {
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(listing(vec![entry_at(
            name,
            EntryKind::Dir,
            dir.to_path_buf(),
        )])),
    );
}

fn panel_id() -> egui::Id {
    egui::Id::new("folder_panel")
}

fn panel_pos() -> egui::Pos2 {
    egui::pos2(100.0, 100.0)
}

fn run_panel(
    ctx: &egui::Context,
    tree: &FolderTree,
    events: Vec<egui::Event>,
    actions: &mut Vec<TreeAction>,
) -> Vec<egui::epaint::ClippedShape> {
    let raw_input = |events| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    let _ = ctx.run(raw_input(vec![]), |ctx| {
        show_folder_panel(ctx, tree, panel_id(), panel_pos());
    });
    let out = ctx.run(raw_input(events), |ctx| {
        actions.extend(show_folder_panel(ctx, tree, panel_id(), panel_pos()));
    });
    out.shapes
}

fn click_events(pos: egui::Pos2) -> Vec<Vec<egui::Event>> {
    vec![
        vec![egui::Event::PointerMoved(pos)],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ]
}

fn text_shapes(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Pos2)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(t) => {
                out.push((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0));
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    walk(s, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

#[test]
fn new_tree_shows_loading() {
    let tree = FolderTree::new(Uuid::new_v4(), root_path());
    let rows = tree.rows();
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0], TreeRow::Loading { depth: 0 }));
}

#[test]
fn toggle_returns_path_once_and_collapses_on_second_call() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/sub");
    assert_eq!(tree.toggle(&dir), Some(dir.clone()));
    assert!(tree.is_expanded(&dir));
    assert_eq!(tree.toggle(&dir), None);
    assert!(!tree.is_expanded(&dir));
}

#[test]
fn collapsing_removes_descendants() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let sub = PathBuf::from("/root/sub");
    let deep = PathBuf::from("/root/sub/deep");
    tree.toggle(&sub);
    tree.toggle(&deep);
    assert!(tree.is_expanded(&deep));
    tree.toggle(&sub);
    assert!(!tree.is_expanded(&deep));
}

#[test]
fn root_cannot_be_collapsed() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    assert_eq!(tree.toggle(&root_path()), None);
    assert!(tree.is_expanded(&root_path()));
}

#[test]
fn open_levels_returns_all_keys_sorted() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let sub = PathBuf::from("/root/sub");
    let deep = PathBuf::from("/root/deep");
    tree.toggle(&sub);
    tree.toggle(&deep);
    let mut expected = vec![root_path(), sub, deep];
    expected.sort();
    assert_eq!(tree.open_levels(), expected);
}

#[test]
fn answers_for_another_lab_return_false() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let other_lab = Uuid::new_v4();
    let result = Ok(listing(vec![entry_at(
        "file.txt",
        EntryKind::File,
        PathBuf::from("/root/file.txt"),
    )]));
    assert!(!tree.apply_listing(other_lab, &root_path(), result));
    assert!(matches!(tree.rows()[0], TreeRow::Loading { .. }));
}

#[test]
fn answers_for_collapsed_folder_return_false() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/sub");
    tree.toggle(&dir);
    tree.toggle(&dir);
    let result = Ok(listing(vec![entry_at(
        "file.txt",
        EntryKind::File,
        dir.join("file.txt"),
    )]));
    assert!(!tree.apply_listing(tree.lab_id, &dir, result));
}

#[test]
fn symlink_entry_is_never_followed_even_if_toggled() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let link = PathBuf::from("/root/link");
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(listing(vec![entry_at(
            "link",
            EntryKind::Symlink,
            link.clone(),
        )])),
    );
    tree.toggle(&link);
    tree.apply_listing(
        tree.lab_id,
        &link,
        Ok(listing(vec![entry_at(
            "secret.txt",
            EntryKind::File,
            link.join("secret.txt"),
        )])),
    );
    let rows = tree.rows();
    assert!(rows
        .iter()
        .any(|r| matches!(r, TreeRow::Entry { entry, .. } if entry.name == "link")));
    assert!(!rows
        .iter()
        .any(|r| matches!(r, TreeRow::Entry { entry, .. } if entry.name == "secret.txt")));
}

#[test]
fn error_text_not_found() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/missing");
    list_root_with_dir(&mut tree, "missing", &dir);
    tree.toggle(&dir);
    tree.apply_listing(tree.lab_id, &dir, Err(ListError::NotFound));
    let rows = tree.rows();
    assert!(rows
        .iter()
        .any(|r| matches!(r, TreeRow::Message { text, .. } if text == "Folder not found")));
}

#[test]
fn error_text_no_permission() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/locked");
    list_root_with_dir(&mut tree, "locked", &dir);
    tree.toggle(&dir);
    tree.apply_listing(tree.lab_id, &dir, Err(ListError::NoPermission));
    let rows = tree.rows();
    assert!(rows
        .iter()
        .any(|r| matches!(r, TreeRow::Message { text, .. } if text == "No permission")));
}

#[test]
fn error_text_outside() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/outside");
    list_root_with_dir(&mut tree, "outside", &dir);
    tree.toggle(&dir);
    tree.apply_listing(tree.lab_id, &dir, Err(ListError::Outside));
    let rows = tree.rows();
    assert!(rows.iter().any(
        |r| matches!(r, TreeRow::Message { text, .. } if text == "Outside this Lab's folders")
    ));
}

#[test]
fn error_text_other() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/error");
    list_root_with_dir(&mut tree, "error", &dir);
    tree.toggle(&dir);
    tree.apply_listing(
        tree.lab_id,
        &dir,
        Err(ListError::Other("custom error".to_string())),
    );
    let rows = tree.rows();
    assert!(rows
        .iter()
        .any(|r| matches!(r, TreeRow::Message { text, .. } if text == "custom error")));
}

#[test]
fn more_than_read_shows_correct_message() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/many");
    list_root_with_dir(&mut tree, "many", &dir);
    tree.toggle(&dir);
    let entries: Vec<FolderEntry> = (0..500)
        .map(|i| entry_at(&format!("f{i}"), EntryKind::File, dir.join(format!("f{i}"))))
        .collect();
    let listing = FolderListing {
        entries,
        read: 600,
        more_than_read: false,
    };
    tree.apply_listing(tree.lab_id, &dir, Ok(listing));
    let rows = tree.rows();
    assert!(rows
        .iter()
        .any(|r| matches!(r, TreeRow::Message { text, .. } if text == "100 more not shown")));
}

#[test]
fn more_than_read_with_truncation_shows_correct_message() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/truncated");
    list_root_with_dir(&mut tree, "truncated", &dir);
    tree.toggle(&dir);
    let entries: Vec<FolderEntry> = (0..500)
        .map(|i| entry_at(&format!("f{i}"), EntryKind::File, dir.join(format!("f{i}"))))
        .collect();
    let listing = FolderListing {
        entries,
        read: 5000,
        more_than_read: true,
    };
    tree.apply_listing(tree.lab_id, &dir, Ok(listing));
    let rows = tree.rows();
    assert!(rows.iter().any(|r| matches!(r, TreeRow::Message { text, .. } if text == "More than 5000 entries, 500 shown")));
}

#[test]
fn empty_folder_shows_empty_message() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/empty");
    list_root_with_dir(&mut tree, "empty", &dir);
    tree.toggle(&dir);
    tree.apply_listing(tree.lab_id, &dir, Ok(listing(vec![])));
    let rows = tree.rows();
    assert!(rows
        .iter()
        .any(|r| matches!(r, TreeRow::Message { text, .. } if text == "Empty")));
}

#[test]
fn nested_rows_have_correct_depth() {
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let sub = PathBuf::from("/root/sub");
    let deep = PathBuf::from("/root/sub/deep");
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(listing(vec![entry_at("sub", EntryKind::Dir, sub.clone())])),
    );
    tree.toggle(&sub);
    tree.toggle(&deep);
    tree.apply_listing(
        tree.lab_id,
        &sub,
        Ok(listing(vec![entry_at(
            "deep",
            EntryKind::Dir,
            deep.clone(),
        )])),
    );
    tree.apply_listing(
        tree.lab_id,
        &deep,
        Ok(listing(vec![entry_at(
            "file.txt",
            EntryKind::File,
            deep.join("file.txt"),
        )])),
    );
    let rows = tree.rows();
    let depth_of = |name: &str| {
        rows.iter().find_map(|r| match r {
            TreeRow::Entry { depth, entry, .. } if entry.name == name => Some(*depth),
            _ => None,
        })
    };
    assert_eq!(depth_of("sub"), Some(0));
    assert_eq!(depth_of("deep"), Some(1));
    assert_eq!(depth_of("file.txt"), Some(2));
}

#[test]
fn clicking_folder_chevron_yields_toggle() {
    let ctx = egui::Context::default();
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/docs");
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(listing(vec![entry_at("docs", EntryKind::Dir, dir.clone())])),
    );
    let mut actions = Vec::new();
    let shapes = run_panel(&ctx, &tree, vec![], &mut actions);
    let (_, pos) = text_shapes(&shapes)
        .into_iter()
        .find(|(text, _)| text == "▶")
        .expect("collapsed folder chevron");
    for events in click_events(pos) {
        run_panel(&ctx, &tree, events, &mut actions);
    }
    assert!(actions
        .iter()
        .any(|a| matches!(a, TreeAction::Toggle(p) if p == &dir)));
}

#[test]
fn clicking_file_name_yields_open_with_full_path() {
    let ctx = egui::Context::default();
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let file = PathBuf::from("/root/notes.txt");
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(listing(vec![entry_at(
            "notes.txt",
            EntryKind::File,
            file.clone(),
        )])),
    );
    let mut actions = Vec::new();
    let shapes = run_panel(&ctx, &tree, vec![], &mut actions);
    let (_, pos) = text_shapes(&shapes)
        .into_iter()
        .find(|(text, _)| text == "notes.txt")
        .expect("file row");
    for events in click_events(pos) {
        run_panel(&ctx, &tree, events, &mut actions);
    }
    assert!(actions
        .iter()
        .any(|a| matches!(a, TreeAction::Open(p) if p == &file)));
}

#[test]
fn symlink_row_has_no_chevron_and_opens() {
    let ctx = egui::Context::default();
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let dir = PathBuf::from("/root/docs");
    let link = PathBuf::from("/root/alias");
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(listing(vec![
            entry_at("docs", EntryKind::Dir, dir),
            entry_at("alias", EntryKind::Symlink, link.clone()),
        ])),
    );
    let mut actions = Vec::new();
    let shapes = run_panel(&ctx, &tree, vec![], &mut actions);
    let texts = text_shapes(&shapes);
    assert!(texts.iter().any(|(t, _)| t == "alias (link)"));
    let chevrons = texts.iter().filter(|(t, _)| t == "▶" || t == "▼").count();
    assert_eq!(chevrons, 1, "only the directory row gets a chevron");
    let (_, pos) = texts
        .into_iter()
        .find(|(t, _)| t == "alias (link)")
        .expect("link row");
    for events in click_events(pos) {
        run_panel(&ctx, &tree, events, &mut actions);
    }
    assert!(actions
        .iter()
        .any(|a| matches!(a, TreeAction::Open(p) if p == &link)));
}

#[test]
fn five_hundred_entries_draw_without_panicking() {
    let ctx = egui::Context::default();
    let mut tree = FolderTree::new(Uuid::new_v4(), root_path());
    let entries: Vec<FolderEntry> = (0..500)
        .map(|i| {
            entry_at(
                &format!("file_{i}.txt"),
                EntryKind::File,
                root_path().join(format!("file_{i}.txt")),
            )
        })
        .collect();
    tree.apply_listing(
        tree.lab_id,
        &root_path(),
        Ok(FolderListing {
            entries,
            read: 500,
            more_than_read: false,
        }),
    );
    let mut actions = Vec::new();
    let shapes = run_panel(&ctx, &tree, vec![], &mut actions);
    assert!(actions.is_empty());
    let drawn = text_shapes(&shapes).len();
    assert!(drawn > 0);
    assert!(drawn < 500, "only visible rows are drawn, got {drawn}");
}
