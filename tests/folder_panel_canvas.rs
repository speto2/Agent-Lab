use agent_lab::model::{AgentStatus, Lab, StationKind};
use agent_lab::sim::{compute_lab_stations, WorldSim};
use agent_lab::ui::canvas::{
    show_world_canvas, CanvasAction, CanvasCamera, CanvasInteraction, CanvasTelemetry,
};
use agent_lab::ui::folder_tree::{show_folder_panel, FolderTree};
use agent_lab::ui::theme::{self, AppSettings, ThemeConfig};
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use uuid::Uuid;

struct Fixture {
    camera: CanvasCamera,
    interaction: CanvasInteraction,
    labs: Vec<Lab>,
    sim: WorldSim,
    statuses: HashMap<Uuid, AgentStatus>,
    time: f64,
}

fn step_canvas(
    ctx: &egui::Context,
    fx: &mut Fixture,
    events: Vec<egui::Event>,
    panel: Option<(&FolderTree, egui::Id, egui::Pos2)>,
) -> Vec<CanvasAction> {
    fx.time += 0.016;
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 1000.0),
        )),
        time: Some(fx.time),
        events,
        ..Default::default()
    };
    let mut actions = Vec::new();
    let _ = ctx.run(raw_input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            actions = show_world_canvas(
                ui,
                &mut fx.camera,
                &mut fx.interaction,
                &mut fx.labs,
                &[],
                &fx.statuses,
                &[],
                &[],
                &[],
                &fx.sim,
                &[],
                CanvasTelemetry::default(),
            );
        });
        if let Some((tree, id, pos)) = panel {
            let _ = show_folder_panel(ctx, tree, id, pos);
        }
    });
    actions
}

fn new_fixture(root: &str) -> Fixture {
    let mut fx = Fixture {
        camera: CanvasCamera {
            pan: egui::Vec2::ZERO,
            zoom: 1.0,
        },
        interaction: CanvasInteraction::default(),
        labs: vec![Lab::new("ClickLab", PathBuf::from(root), [240.0, 200.0])],
        sim: WorldSim::default(),
        statuses: HashMap::new(),
        time: 0.0,
    };
    fx.labs[0].canvas_size = [520.0, 420.0];
    fx
}

fn click_sequence(
    ctx: &egui::Context,
    fx: &mut Fixture,
    screen: egui::Pos2,
    panel: Option<(&FolderTree, egui::Id, egui::Pos2)>,
) -> Vec<CanvasAction> {
    let mut actions = Vec::new();
    actions.extend(step_canvas(
        ctx,
        fx,
        vec![egui::Event::PointerMoved(screen)],
        panel,
    ));
    actions.extend(step_canvas(
        ctx,
        fx,
        vec![egui::Event::PointerButton {
            pos: screen,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        panel,
    ));
    actions.extend(step_canvas(
        ctx,
        fx,
        vec![egui::Event::PointerButton {
            pos: screen,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        panel,
    ));
    actions
}

fn root_folder_screen_rect(fx: &Fixture) -> (Uuid, PathBuf, egui::Rect) {
    let lab = &fx.labs[0];
    let viewport = fx.interaction.last_viewport.expect("viewport");
    let stations = compute_lab_stations(lab, &[], &[], &[], &[]);
    let root = stations
        .iter()
        .find(|s| matches!(s.kind, StationKind::Folder(_)))
        .expect("root folder station");
    let min = fx.camera.world_to_screen(
        viewport,
        egui::pos2(
            lab.canvas_pos[0] + root.local_min[0],
            lab.canvas_pos[1] + root.local_min[1],
        ),
    );
    let max = fx.camera.world_to_screen(
        viewport,
        egui::pos2(
            lab.canvas_pos[0] + root.local_min[0] + root.local_size[0],
            lab.canvas_pos[1] + root.local_min[1] + root.local_size[1],
        ),
    );
    let (lab_id, path) = (lab.id, lab.root_path.clone());
    (lab_id, path, egui::Rect::from_min_max(min, max))
}

fn warm_up(ctx: &egui::Context, fx: &mut Fixture) {
    for _ in 0..3 {
        step_canvas(ctx, fx, vec![], None);
    }
}

fn warm_up_with_panel(
    ctx: &egui::Context,
    fx: &mut Fixture,
    panel: (&FolderTree, egui::Id, egui::Pos2),
) {
    for _ in 0..3 {
        step_canvas(ctx, fx, vec![], Some(panel));
    }
}

#[test]
fn click_on_panel_gives_no_canvas_action() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/panel-click");

    warm_up(&ctx, &mut fx);

    let (_, root_path, srect) = root_folder_screen_rect(&fx);
    let click = egui::pos2(srect.min.x + 40.0, srect.center().y);
    let tree = FolderTree::new(fx.labs[0].id, root_path);
    let id = egui::Id::new(Uuid::new_v4());
    let pos = egui::pos2(srect.min.x - 10.0, srect.min.y - 60.0);
    let panel = Some((&tree, id, pos));

    warm_up_with_panel(&ctx, &mut fx, (&tree, id, pos));

    let actions = click_sequence(&ctx, &mut fx, click, panel);

    let canvas_actions: Vec<_> = actions
        .iter()
        .filter(|a| !matches!(a, CanvasAction::RevealFolder { .. }))
        .collect();
    assert_eq!(
        canvas_actions.len(),
        0,
        "panel click leaked canvas actions: {actions:?}"
    );
}

#[test]
fn scroll_on_panel_leaves_camera_zoom_unchanged() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/panel-scroll");

    warm_up(&ctx, &mut fx);

    let (_, root_path, srect) = root_folder_screen_rect(&fx);
    let scroll_pos = egui::pos2(srect.center().x, srect.center().y);
    let tree = FolderTree::new(fx.labs[0].id, root_path);
    let id = egui::Id::new(Uuid::new_v4());
    let pos = egui::pos2(srect.min.x - 10.0, srect.min.y - 60.0);
    let panel = Some((&tree, id, pos));

    warm_up_with_panel(&ctx, &mut fx, (&tree, id, pos));

    let zoom_before = fx.camera.zoom;
    step_canvas(
        &ctx,
        &mut fx,
        vec![
            egui::Event::PointerMoved(scroll_pos),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 50.0),
                modifiers: egui::Modifiers::NONE,
            },
        ],
        panel,
    );

    assert_eq!(
        fx.camera.zoom, zoom_before,
        "panel scroll changed camera zoom"
    );
}

#[test]
fn drag_on_panel_does_not_move_lab_or_pan_camera() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/panel-drag");

    warm_up(&ctx, &mut fx);

    let (_, root_path, srect) = root_folder_screen_rect(&fx);
    let drag_start = egui::pos2(srect.min.x + 50.0, srect.min.y + 50.0);
    let drag_end = egui::pos2(drag_start.x + 40.0, drag_start.y + 40.0);
    let tree = FolderTree::new(fx.labs[0].id, root_path);
    let id = egui::Id::new(Uuid::new_v4());
    let pos = egui::pos2(srect.min.x - 10.0, srect.min.y - 60.0);
    let panel = Some((&tree, id, pos));

    warm_up_with_panel(&ctx, &mut fx, (&tree, id, pos));

    let lab_before = fx.labs[0].canvas_pos;
    let lab_size_before = fx.labs[0].canvas_size;
    let pan_before = fx.camera.pan;

    step_canvas(
        &ctx,
        &mut fx,
        vec![egui::Event::PointerMoved(drag_start)],
        panel,
    );
    step_canvas(
        &ctx,
        &mut fx,
        vec![egui::Event::PointerButton {
            pos: drag_start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        panel,
    );
    step_canvas(
        &ctx,
        &mut fx,
        vec![egui::Event::PointerMoved(drag_end)],
        panel,
    );
    step_canvas(
        &ctx,
        &mut fx,
        vec![egui::Event::PointerButton {
            pos: drag_end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        panel,
    );

    assert_eq!(
        fx.labs[0].canvas_pos, lab_before,
        "panel drag moved lab: {:?} -> {:?}",
        lab_before, fx.labs[0].canvas_pos
    );
    assert_eq!(
        fx.labs[0].canvas_size, lab_size_before,
        "panel drag resized lab: {:?} -> {:?}",
        lab_size_before, fx.labs[0].canvas_size
    );
    assert_eq!(
        fx.camera.pan, pan_before,
        "panel drag panned camera: {:?} -> {:?}",
        pan_before, fx.camera.pan
    );
}

#[test]
fn control_click_without_panel_reaches_canvas() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/control-click");

    warm_up(&ctx, &mut fx);

    let (_, root_path, srect) = root_folder_screen_rect(&fx);
    let click = egui::pos2(srect.min.x + 40.0, srect.center().y);

    let actions = click_sequence(&ctx, &mut fx, click, None);

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { lab_id, path } => Some((*lab_id, path.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        reveals.len(),
        1,
        "control click produced no action: {actions:?}"
    );
    assert_eq!(reveals[0].1, root_path);
}

#[test]
fn control_scroll_without_panel_changes_camera_zoom() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/control-scroll");

    warm_up(&ctx, &mut fx);

    let (_, _, srect) = root_folder_screen_rect(&fx);
    let scroll_pos = egui::pos2(srect.center().x, srect.center().y);
    let zoom_before = fx.camera.zoom;

    step_canvas(
        &ctx,
        &mut fx,
        vec![
            egui::Event::PointerMoved(scroll_pos),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 50.0),
                modifiers: egui::Modifiers::NONE,
            },
        ],
        None,
    );

    assert!(
        (fx.camera.zoom - zoom_before).abs() > 0.001,
        "control scroll did not change zoom: {:.4} -> {:.4}",
        zoom_before,
        fx.camera.zoom
    );
}
