use eframe::egui;
use std::path::PathBuf;
use uuid::Uuid;

use super::AgentLabApp;
use crate::runtime::RuntimeCommand;
use crate::ui::folder_tree::{show_folder_panel, FolderTree, TreeAction};

impl AgentLabApp {
    pub(super) fn toggle_folder_panel(&mut self, lab_id: Uuid, path: PathBuf, at: egui::Pos2) {
        if let Some((tree, _, _)) = &self.folder_panel {
            if tree.lab_id == lab_id && tree.root == path {
                self.folder_panel = None;
                return;
            }
        }
        self.folder_panel = Some((
            FolderTree::new(lab_id, path.clone()),
            egui::Id::new(Uuid::new_v4()),
            at,
        ));
        self.runtime
            .send(RuntimeCommand::ListFolder { lab_id, path });
    }

    pub(super) fn apply_folder_action(&mut self, action: TreeAction) {
        match action {
            TreeAction::Toggle(dir) => {
                if let Some((tree, _, _)) = &mut self.folder_panel {
                    if tree.toggle(&dir).is_some() {
                        let lab_id = tree.lab_id;
                        self.runtime
                            .send(RuntimeCommand::ListFolder { lab_id, path: dir });
                    }
                }
            }
            TreeAction::Refresh => {
                if let Some((tree, _, _)) = &self.folder_panel {
                    let lab_id = tree.lab_id;
                    for path in tree.open_levels() {
                        self.runtime
                            .send(RuntimeCommand::ListFolder { lab_id, path });
                    }
                }
            }
            TreeAction::Open(path) => {
                if let Some((tree, _, _)) = &self.folder_panel {
                    self.runtime.send(RuntimeCommand::RevealPath {
                        lab_id: tree.lab_id,
                        path,
                    });
                }
            }
            TreeAction::Close => self.folder_panel = None,
        }
    }

    pub(super) fn close_folder_panel_if_lab_gone(&mut self) {
        let lab_gone = self
            .folder_panel
            .as_ref()
            .is_some_and(|(tree, _, _)| !self.labs.iter().any(|lab| lab.id == tree.lab_id));
        if lab_gone {
            self.folder_panel = None;
        }
    }

    pub(super) fn draw_folder_panel(&mut self, ctx: &egui::Context) {
        self.close_folder_panel_if_lab_gone();
        let Some((tree, id, pos)) = &self.folder_panel else {
            return;
        };
        let actions = show_folder_panel(ctx, tree, *id, *pos);
        for action in actions {
            self.apply_folder_action(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use tokio::sync::mpsc;
    use uuid::Uuid;

    use super::*;
    use crate::db::Store;
    use crate::model::Lab;
    use crate::runtime::folders::{EntryKind, FolderEntry, FolderListing};
    use crate::runtime::{RuntimeEvent, RuntimeHandle};
    use crate::ui::folder_tree::TreeRow;

    fn app_with_lab() -> (
        AgentLabApp,
        mpsc::UnboundedSender<RuntimeEvent>,
        mpsc::UnboundedReceiver<RuntimeCommand>,
    ) {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Files", PathBuf::from("/tmp/files-lab"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let (runtime, event_tx, mut cmd_rx) = RuntimeHandle::for_test_with_commands();
        let app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-fp"));
        drain_commands(&mut cmd_rx);
        (app, event_tx, cmd_rx)
    }

    fn drain_commands(cmd_rx: &mut mpsc::UnboundedReceiver<RuntimeCommand>) -> Vec<RuntimeCommand> {
        let mut cmds = Vec::new();
        while let Ok(cmd) = cmd_rx.try_recv() {
            cmds.push(cmd);
        }
        cmds
    }

    fn assert_list_folder(cmd: &RuntimeCommand, lab_id: Uuid, path: &Path) {
        match cmd {
            RuntimeCommand::ListFolder {
                lab_id: got_lab,
                path: got_path,
            } => {
                assert_eq!(*got_lab, lab_id);
                assert_eq!(got_path, path);
            }
            other => panic!("expected ListFolder, got {other:?}"),
        }
    }

    fn listing_with_dir(dir: &Path, name: &str) -> FolderListing {
        FolderListing {
            entries: vec![FolderEntry {
                name: name.to_string(),
                path: dir.join(name),
                kind: EntryKind::Dir,
            }],
            read: 1,
            more_than_read: false,
        }
    }

    #[test]
    fn toggling_the_folder_station_opens_the_panel_and_lists_the_root() {
        let (mut app, _event_tx, mut cmd_rx) = app_with_lab();
        let lab_id = app.labs[0].id;
        let root = PathBuf::from("/tmp/files-lab");

        app.toggle_folder_panel(lab_id, root.clone(), egui::pos2(12.0, 34.0));

        assert!(app.folder_panel.is_some());
        let cmds = drain_commands(&mut cmd_rx);
        assert_eq!(cmds.len(), 1);
        assert_list_folder(&cmds[0], lab_id, &root);
    }

    #[test]
    fn toggling_the_same_root_again_closes_the_panel() {
        let (mut app, _event_tx, mut cmd_rx) = app_with_lab();
        let lab_id = app.labs[0].id;
        let root = PathBuf::from("/tmp/files-lab");

        app.toggle_folder_panel(lab_id, root.clone(), egui::pos2(12.0, 34.0));
        drain_commands(&mut cmd_rx);
        app.toggle_folder_panel(lab_id, root, egui::pos2(12.0, 34.0));

        assert!(app.folder_panel.is_none());
        assert!(drain_commands(&mut cmd_rx).is_empty());
    }

    #[test]
    fn a_folder_listed_event_fills_the_open_tree() {
        let (mut app, event_tx, mut cmd_rx) = app_with_lab();
        let lab_id = app.labs[0].id;
        let root = PathBuf::from("/tmp/files-lab");
        app.toggle_folder_panel(lab_id, root.clone(), egui::pos2(12.0, 34.0));
        drain_commands(&mut cmd_rx);

        event_tx
            .send(RuntimeEvent::FolderListed {
                lab_id,
                path: root.clone(),
                result: Ok(listing_with_dir(&root, "src")),
            })
            .unwrap();
        app.drain_runtime_events();

        let tree = &app.folder_panel.as_ref().unwrap().0;
        match tree.rows().as_slice() {
            [TreeRow::Entry { entry, .. }] => assert_eq!(entry.name, "src"),
            _ => panic!("expected one entry row"),
        }
    }

    #[test]
    fn a_folder_listed_event_for_another_lab_is_ignored() {
        let (mut app, event_tx, mut cmd_rx) = app_with_lab();
        let lab_id = app.labs[0].id;
        let root = PathBuf::from("/tmp/files-lab");
        app.toggle_folder_panel(lab_id, root.clone(), egui::pos2(12.0, 34.0));
        drain_commands(&mut cmd_rx);

        event_tx
            .send(RuntimeEvent::FolderListed {
                lab_id: Uuid::new_v4(),
                path: root.clone(),
                result: Ok(listing_with_dir(&root, "src")),
            })
            .unwrap();
        app.drain_runtime_events();

        let tree = &app.folder_panel.as_ref().unwrap().0;
        assert!(matches!(tree.rows().as_slice(), [TreeRow::Loading { .. }]));
    }

    #[test]
    fn refresh_and_open_actions_send_the_right_commands() {
        let (mut app, _event_tx, mut cmd_rx) = app_with_lab();
        let lab_id = app.labs[0].id;
        let root = PathBuf::from("/tmp/files-lab");
        app.toggle_folder_panel(lab_id, root.clone(), egui::pos2(12.0, 34.0));
        drain_commands(&mut cmd_rx);
        app.folder_panel.as_mut().unwrap().0.apply_listing(
            lab_id,
            &root,
            Ok(listing_with_dir(&root, "src")),
        );

        app.apply_folder_action(TreeAction::Toggle(root.join("src")));
        let cmds = drain_commands(&mut cmd_rx);
        assert_eq!(cmds.len(), 1);
        assert_list_folder(&cmds[0], lab_id, &root.join("src"));

        app.apply_folder_action(TreeAction::Refresh);
        let cmds = drain_commands(&mut cmd_rx);
        assert_eq!(cmds.len(), 2);
        assert_list_folder(&cmds[0], lab_id, &root);
        assert_list_folder(&cmds[1], lab_id, &root.join("src"));

        app.apply_folder_action(TreeAction::Open(root.join("src").join("main.rs")));
        let cmds = drain_commands(&mut cmd_rx);
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            RuntimeCommand::RevealPath {
                lab_id: got_lab,
                path: got_path,
            } => {
                assert_eq!(*got_lab, lab_id);
                assert_eq!(got_path, &root.join("src").join("main.rs"));
            }
            other => panic!("expected RevealPath, got {other:?}"),
        }

        app.apply_folder_action(TreeAction::Close);
        assert!(app.folder_panel.is_none());
    }

    #[test]
    fn the_panel_closes_when_its_lab_is_gone() {
        let (mut app, _event_tx, mut cmd_rx) = app_with_lab();
        let lab_id = app.labs[0].id;
        let root = PathBuf::from("/tmp/files-lab");
        app.toggle_folder_panel(lab_id, root, egui::pos2(12.0, 34.0));
        drain_commands(&mut cmd_rx);
        assert!(app.folder_panel.is_some());

        app.labs.retain(|lab| lab.id != lab_id);
        app.close_folder_panel_if_lab_gone();

        assert!(app.folder_panel.is_none());
    }
}
