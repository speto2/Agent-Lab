use agent_lab::model::{AgentStatus, Lab, StationKind};
use agent_lab::sim::{compute_lab_stations, WorldSim};
use agent_lab::ui::canvas::{
    show_world_canvas, CanvasAction, CanvasCamera, CanvasInteraction, CanvasTelemetry,
};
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

fn click_sequence(ctx: &egui::Context, fx: &mut Fixture, screen: egui::Pos2) -> Vec<CanvasAction> {
    let mut actions = Vec::new();
    actions.extend(step_canvas(
        ctx,
        fx,
        vec![egui::Event::PointerMoved(screen)],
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

#[test]
fn clicking_folder_station_yields_reveal_folder() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/click");

    step_canvas(&ctx, &mut fx, vec![]);

    let lab = &fx.labs[0];
    let viewport = fx.interaction.last_viewport.expect("viewport");
    let stations = compute_lab_stations(lab, &[], &[], &[], &[]);
    let root = stations
        .iter()
        .find(|s| matches!(s.kind, StationKind::Folder(_)))
        .expect("root folder station");
    let center_world = egui::pos2(
        lab.canvas_pos[0] + root.local_min[0] + root.local_size[0] / 2.0,
        lab.canvas_pos[1] + root.local_min[1] + root.local_size[1] / 2.0,
    );
    let center_screen = fx.camera.world_to_screen(viewport, center_world);
    let (lab_id, root_path) = (lab.id, lab.root_path.clone());

    let actions = click_sequence(&ctx, &mut fx, center_screen);

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { lab_id, path } => Some((*lab_id, path.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(reveals.len(), 1);
    assert_eq!(reveals[0].0, lab_id);
    assert_eq!(reveals[0].1, root_path);
}

#[test]
fn clicking_empty_spot_yields_no_reveal_folder() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/empty");

    step_canvas(&ctx, &mut fx, vec![]);

    let lab = &fx.labs[0];
    let viewport = fx.interaction.last_viewport.expect("viewport");
    let stations = compute_lab_stations(lab, &[], &[], &[], &[]);
    let station_rects: Vec<egui::Rect> = stations
        .iter()
        .map(|s| {
            let min = fx.camera.world_to_screen(
                viewport,
                egui::pos2(
                    lab.canvas_pos[0] + s.local_min[0],
                    lab.canvas_pos[1] + s.local_min[1],
                ),
            );
            let max = fx.camera.world_to_screen(
                viewport,
                egui::pos2(
                    lab.canvas_pos[0] + s.local_min[0] + s.local_size[0],
                    lab.canvas_pos[1] + s.local_min[1] + s.local_size[1],
                ),
            );
            egui::Rect::from_min_max(min, max)
        })
        .collect();
    let lab_min = fx
        .camera
        .world_to_screen(viewport, egui::pos2(lab.canvas_pos[0], lab.canvas_pos[1]));
    let lab_max = fx.camera.world_to_screen(
        viewport,
        egui::pos2(
            lab.canvas_pos[0] + lab.canvas_size[0],
            lab.canvas_pos[1] + lab.canvas_size[1],
        ),
    );
    let lab_rect = egui::Rect::from_min_max(lab_min, lab_max);

    let mut best: Option<(f32, egui::Pos2)> = None;
    let mut y = lab_rect.min.y + 44.0;
    while y < lab_rect.max.y - 20.0 {
        let mut x = lab_rect.min.x + 20.0;
        while x < lab_rect.max.x - 20.0 {
            let p = egui::pos2(x, y);
            let dist = station_rects
                .iter()
                .map(|r| {
                    let clamped =
                        egui::pos2(p.x.clamp(r.min.x, r.max.x), p.y.clamp(r.min.y, r.max.y));
                    p.distance(clamped)
                })
                .fold(f32::INFINITY, f32::min);
            if best.map(|(d, _)| dist > d).unwrap_or(true) {
                best = Some((dist, p));
            }
            x += 20.0;
        }
        y += 20.0;
    }
    let (dist, empty_screen) = best.expect("empty spot");
    assert!(dist > 25.0, "no spot far from stations: {dist}");

    let actions = click_sequence(&ctx, &mut fx, empty_screen);

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { .. } => Some(()),
            _ => None,
        })
        .collect();
    assert_eq!(reveals.len(), 0);
}

#[test]
fn clicking_folder_station_on_resize_edge_at_low_zoom_yields_no_reveal_folder() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/edge");
    fx.camera.zoom = 0.5;

    step_canvas(&ctx, &mut fx, vec![]);

    let lab = &fx.labs[0];
    let viewport = fx.interaction.last_viewport.expect("viewport");
    let stations = compute_lab_stations(lab, &[], &[], &[], &[]);
    let root = stations
        .iter()
        .find(|s| matches!(s.kind, StationKind::Folder(_)))
        .expect("root folder station");
    let center_world = egui::pos2(
        lab.canvas_pos[0] + root.local_min[0] + root.local_size[0] / 2.0,
        lab.canvas_pos[1] + root.local_min[1] + root.local_size[1] / 2.0,
    );
    let center_screen = fx.camera.world_to_screen(viewport, center_world);
    let lab_min = fx
        .camera
        .world_to_screen(viewport, egui::pos2(lab.canvas_pos[0], lab.canvas_pos[1]));

    let actions = click_sequence(&ctx, &mut fx, egui::pos2(lab_min.x + 7.0, center_screen.y));

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { .. } => Some(()),
            _ => None,
        })
        .collect();
    assert_eq!(reveals.len(), 0);
}

#[test]
fn clicking_folder_station_center_at_low_zoom_yields_reveal_folder() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/center-zoom");
    fx.camera.zoom = 0.5;

    step_canvas(&ctx, &mut fx, vec![]);

    let lab = &fx.labs[0];
    let viewport = fx.interaction.last_viewport.expect("viewport");
    let stations = compute_lab_stations(lab, &[], &[], &[], &[]);
    let root = stations
        .iter()
        .find(|s| matches!(s.kind, StationKind::Folder(_)))
        .expect("root folder station");
    let center_world = egui::pos2(
        lab.canvas_pos[0] + root.local_min[0] + root.local_size[0] / 2.0,
        lab.canvas_pos[1] + root.local_min[1] + root.local_size[1] / 2.0,
    );
    let center_screen = fx.camera.world_to_screen(viewport, center_world);

    let actions = click_sequence(&ctx, &mut fx, center_screen);

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { .. } => Some(()),
            _ => None,
        })
        .collect();
    assert_eq!(reveals.len(), 1);
}

#[test]
fn clicking_folder_chevron_yields_toggle_folder_panel() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/chevron");

    step_canvas(&ctx, &mut fx, vec![]);

    let (lab_id, root_path, srect) = root_folder_screen_rect(&fx);
    let click = egui::pos2(srect.max.x - 8.0, srect.center().y);

    let actions = click_sequence(&ctx, &mut fx, click);

    let toggles: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::ToggleFolderPanel { lab_id, path, at } => {
                Some((*lab_id, path.clone(), *at))
            }
            _ => None,
        })
        .collect();
    let reveals: Vec<_> = actions
        .iter()
        .filter(|a| matches!(a, CanvasAction::RevealFolder { .. }))
        .collect();
    assert_eq!(toggles.len(), 1);
    assert_eq!(toggles[0].0, lab_id);
    assert_eq!(toggles[0].1, root_path);
    assert_eq!(toggles[0].2, egui::pos2(srect.max.x, srect.min.y));
    assert_eq!(reveals.len(), 0);
}

#[test]
fn clicking_folder_name_yields_reveal_folder_not_toggle() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/name-click");

    step_canvas(&ctx, &mut fx, vec![]);

    let (lab_id, root_path, srect) = root_folder_screen_rect(&fx);
    let click = egui::pos2(srect.min.x + 40.0, srect.center().y);

    let actions = click_sequence(&ctx, &mut fx, click);

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { lab_id, path } => Some((*lab_id, path.clone())),
            _ => None,
        })
        .collect();
    let toggles: Vec<_> = actions
        .iter()
        .filter(|a| matches!(a, CanvasAction::ToggleFolderPanel { .. }))
        .collect();
    assert_eq!(reveals.len(), 1);
    assert_eq!(reveals[0].0, lab_id);
    assert_eq!(reveals[0].1, root_path);
    assert_eq!(toggles.len(), 0);
}

#[test]
fn clicking_folder_chevron_at_low_zoom_yields_reveal_folder() {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut fx = new_fixture("/tmp/low-zoom");
    fx.camera.zoom = 0.35;

    step_canvas(&ctx, &mut fx, vec![]);

    let (_, _, srect) = root_folder_screen_rect(&fx);
    let click = egui::pos2(srect.max.x - 2.0, srect.center().y);

    let actions = click_sequence(&ctx, &mut fx, click);

    let reveals: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            CanvasAction::RevealFolder { .. } => Some(()),
            _ => None,
        })
        .collect();
    let toggles: Vec<_> = actions
        .iter()
        .filter(|a| matches!(a, CanvasAction::ToggleFolderPanel { .. }))
        .collect();
    assert_eq!(reveals.len(), 1);
    assert_eq!(toggles.len(), 0);
}
