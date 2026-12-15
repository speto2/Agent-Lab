use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::HashMap;
use uuid::Uuid;

use crate::model::{
    AgentConfig, AgentStatus, AvatarShape, DiscoveredMcp, Lab, LabLink, LinkKind, StationKind,
    Workflow,
};
use crate::sim::world::collect_linked_dirs_for_lab;
use crate::sim::{compute_lab_stations, derive_effective_conduits, StationLayout, WorldSim};
use crate::ui::theme;

#[derive(Debug, Clone)]
pub struct CanvasCamera {
    pub pan: Vec2,
    pub zoom: f32,
}

impl Default for CanvasCamera {
    fn default() -> Self {
        Self {
            pan: Vec2::new(40.0, 30.0),
            zoom: 1.0,
        }
    }
}

impl CanvasCamera {
    pub fn world_to_screen(&self, rect: Rect, world: Pos2) -> Pos2 {
        Pos2::new(
            rect.min.x + self.pan.x + world.x * self.zoom,
            rect.min.y + self.pan.y + world.y * self.zoom,
        )
    }

    pub fn screen_to_world(&self, rect: Rect, screen: Pos2) -> Pos2 {
        Pos2::new(
            (screen.x - rect.min.x - self.pan.x) / self.zoom,
            (screen.y - rect.min.y - self.pan.y) / self.zoom,
        )
    }

    pub fn fit_labs(&mut self, viewport: Rect, labs: &[Lab]) {
        if labs.is_empty() {
            *self = Self::default();
            return;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for lab in labs {
            min_x = min_x.min(lab.canvas_pos[0]);
            min_y = min_y.min(lab.canvas_pos[1]);
            max_x = max_x.max(lab.canvas_pos[0] + lab.canvas_size[0]);
            max_y = max_y.max(lab.canvas_pos[1] + lab.canvas_size[1]);
        }
        let world_w = (max_x - min_x).max(200.0);
        let world_h = (max_y - min_y).max(200.0);
        let pad = 70.0;
        let zx = (viewport.width() - pad * 2.0) / world_w;
        let zy = (viewport.height() - pad * 2.0) / world_h;
        self.zoom = zx.min(zy).clamp(0.45, 1.35);

        let cx = (min_x + max_x) * 0.5;
        let cy = (min_y + max_y) * 0.5;
        self.pan = Vec2::new(
            viewport.width() * 0.5 - cx * self.zoom,
            viewport.height() * 0.5 - cy * self.zoom,
        );
    }

    pub fn focus_lab(&mut self, viewport: Rect, lab: &Lab) {
        self.zoom = 1.05;
        let cx = lab.canvas_pos[0] + lab.canvas_size[0] * 0.5;
        let cy = lab.canvas_pos[1] + lab.canvas_size[1] * 0.5;
        self.pan = Vec2::new(
            viewport.width() * 0.5 - cx * self.zoom,
            viewport.height() * 0.5 - cy * self.zoom,
        );
    }
}

#[derive(Debug, Clone)]
pub enum CanvasAction {
    OpenAgent(Uuid),
    OpenAddAgent(Uuid),
    OpenEditLab(Uuid),
    LabMovedOrResized(Uuid),
    OpenConnectLabs,
}

#[derive(Default)]
pub struct CanvasInteraction {
    dragging_lab: Option<Uuid>,
    resizing_lab: Option<Uuid>,
    pub last_viewport: Option<Rect>,
}

#[allow(clippy::too_many_arguments)]
pub fn show_world_canvas(
    ui: &mut egui::Ui,
    camera: &mut CanvasCamera,
    interaction: &mut CanvasInteraction,
    labs: &mut [Lab],
    agents: &[AgentConfig],
    statuses: &HashMap<Uuid, AgentStatus>,
    links: &[LabLink],
    workflows: &[Workflow],
    mcps: &[DiscoveredMcp],
    sim: &WorldSim,
    open_agent_windows: &[Uuid],
) -> Vec<CanvasAction> {
    let mut actions = Vec::new();
    let pal = theme::palette();
    let available = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(available, Sense::click_and_drag());
    interaction.last_viewport = Some(rect);

    let painter = ui.painter_at(rect);

    // 1. Observatory void background & calibrated coordinate grid
    painter.rect_filled(rect, 0.0, pal.bg_canvas);
    draw_blueprint_grid(&painter, rect, camera, &pal);

    // Handle scroll-wheel zoom centered on pointer
    if response.hovered() {
        let scroll_delta = ui.input(|i| i.raw_scroll_delta.y);
        if scroll_delta.abs() > 0.1 {
            if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
                let before = camera.screen_to_world(rect, pointer);
                let factor = (1.0 + scroll_delta * 0.0014).clamp(0.82, 1.22);
                camera.zoom = (camera.zoom * factor).clamp(0.35, 2.0);
                let after = camera.screen_to_world(rect, pointer);
                camera.pan += (after - before) * camera.zoom;
            }
        }
    }

    // Build lookup maps & precomputed station layouts
    let labs_snapshot: HashMap<Uuid, Lab> = labs.iter().map(|l| (l.id, l.clone())).collect();
    let labs_ref_map: HashMap<Uuid, &Lab> = labs_snapshot.iter().map(|(k, v)| (*k, v)).collect();
    let mut stations_by_lab: HashMap<Uuid, Vec<StationLayout>> = HashMap::new();
    for lab in labs.iter() {
        let lab_agents: Vec<&AgentConfig> = agents.iter().filter(|a| a.lab_id == lab.id).collect();
        let linked_dirs = collect_linked_dirs_for_lab(lab.id, &labs_ref_map, links);
        stations_by_lab.insert(
            lab.id,
            compute_lab_stations(lab, &lab_agents, &linked_dirs, mcps),
        );
    }

    // 2. Draw Cross-Lab Conduits (under labs' headers, clearly visible between rooms)
    let conduits = derive_effective_conduits(labs, agents, links, workflows);
    for conduit in &conduits {
        if let (Some(from_lab), Some(to_lab)) = (
            labs_snapshot.get(&conduit.from_lab_id),
            labs_snapshot.get(&conduit.to_lab_id),
        ) {
            draw_conduit(
                &painter,
                rect,
                camera,
                from_lab,
                to_lab,
                conduit,
                sim.elapsed,
            );
        }
    }

    // 3. Draw Labs, Stations, and Avatars
    // Only treat the pointer as over the canvas when the canvas widget itself is
    // hovered: a floating window, dialog or the minimap on top must not start lab
    // drags, trigger header buttons or raise canvas tooltips through itself.
    let pointer_pos = if response.hovered() {
        ui.input(|i| i.pointer.hover_pos())
    } else {
        None
    };
    let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_released = ui.input(|i| i.pointer.primary_released());
    let drag_delta = ui.input(|i| i.pointer.delta());

    // A fresh press always starts a new gesture. A release that never reached us
    // (focus lost mid-drag) must not leave a stale lab drag armed.
    if primary_pressed {
        interaction.dragging_lab = None;
        interaction.resizing_lab = None;
    }

    let mut consumed_click = false;
    let mut hover_tooltip: Option<String> = None;

    for lab in labs.iter_mut() {
        let lab_min = camera.world_to_screen(rect, Pos2::new(lab.canvas_pos[0], lab.canvas_pos[1]));
        let lab_max = camera.world_to_screen(
            rect,
            Pos2::new(
                lab.canvas_pos[0] + lab.canvas_size[0],
                lab.canvas_pos[1] + lab.canvas_size[1],
            ),
        );
        let lab_rect = Rect::from_min_max(lab_min, lab_max);
        let header_h = 34.0 * camera.zoom;
        let header_rect = Rect::from_min_max(lab_min, Pos2::new(lab_max.x, lab_min.y + header_h));
        let accent = theme::rgb(lab.accent_color);

        // Lab outer drop shadow & room body
        let shadow_rect = lab_rect.translate(Vec2::new(0.0, 3.0 * camera.zoom));
        let radius = (5.0 * camera.zoom).clamp(2.0, 8.0) as u8;
        painter.rect_filled(
            shadow_rect,
            CornerRadius::same(radius),
            Color32::from_rgba_unmultiplied(0, 0, 0, 140),
        );
        painter.rect_filled(lab_rect, CornerRadius::same(radius), pal.bg_lab);
        painter.rect_stroke(
            lab_rect,
            CornerRadius::same(radius),
            Stroke::new(1.0_f32, pal.border_subtle),
            egui::StrokeKind::Inside,
        );

        // Header fill + hairline bottom rule + subtle top accent edge
        painter.rect_filled(
            header_rect,
            CornerRadius {
                nw: radius,
                ne: radius,
                sw: 0,
                se: 0,
            },
            pal.bg_lab_header,
        );
        painter.line_segment(
            [
                Pos2::new(header_rect.min.x, header_rect.max.y),
                Pos2::new(header_rect.max.x, header_rect.max.y),
            ],
            Stroke::new(1.0_f32, pal.border_subtle),
        );
        painter.line_segment(
            [
                Pos2::new(lab_rect.min.x + 4.0, lab_rect.min.y + 1.0),
                Pos2::new(lab_rect.max.x - 4.0, lab_rect.min.y + 1.0),
            ],
            Stroke::new(
                (2.2 * camera.zoom).clamp(1.2, 3.0),
                accent.linear_multiply(0.85),
            ),
        );
        draw_corner_brackets(
            &painter,
            lab_rect,
            (7.0 * camera.zoom).clamp(4.0, 10.0),
            pal.border_strong,
        );

        // Lab title & root folder path
        if camera.zoom >= 0.45 {
            painter.text(
                Pos2::new(
                    header_rect.min.x + 12.0 * camera.zoom,
                    header_rect.center().y - 5.0 * camera.zoom,
                ),
                Align2::LEFT_CENTER,
                &lab.name,
                FontId::proportional((13.0 * camera.zoom).clamp(8.0, 17.0)),
                pal.text_primary,
            );
            let path_display = lab
                .root_path
                .file_name()
                .map(|n| format!("~/{}", n.to_string_lossy()))
                .unwrap_or_else(|| lab.root_path.display().to_string());
            painter.text(
                Pos2::new(
                    header_rect.min.x + 12.0 * camera.zoom,
                    header_rect.center().y + 7.5 * camera.zoom,
                ),
                Align2::LEFT_CENTER,
                path_display,
                FontId::monospace((9.5 * camera.zoom).clamp(7.0, 13.0)),
                pal.text_muted,
            );
        }

        // Header mini buttons: [+ Agent] and [Edit]
        let btn_h = 20.0 * camera.zoom;
        let btn_y = header_rect.center().y - btn_h * 0.5;
        let edit_btn = Rect::from_min_size(
            Pos2::new(header_rect.max.x - 46.0 * camera.zoom, btn_y),
            Vec2::new(38.0 * camera.zoom, btn_h),
        );
        let add_btn = Rect::from_min_size(
            Pos2::new(edit_btn.min.x - 62.0 * camera.zoom, btn_y),
            Vec2::new(56.0 * camera.zoom, btn_h),
        );

        if camera.zoom >= 0.55 {
            draw_canvas_button(
                &painter,
                add_btn,
                "+ Agent",
                accent,
                pointer_pos,
                camera.zoom,
                &pal,
            );
            draw_canvas_button(
                &painter,
                edit_btn,
                "Edit",
                pal.text_muted,
                pointer_pos,
                camera.zoom,
                &pal,
            );

            if response.clicked() {
                if let Some(p) = pointer_pos {
                    if add_btn.contains(p) {
                        actions.push(CanvasAction::OpenAddAgent(lab.id));
                        consumed_click = true;
                    } else if edit_btn.contains(p) {
                        actions.push(CanvasAction::OpenEditLab(lab.id));
                        consumed_click = true;
                    }
                }
            }
        }

        // Zone section labels
        if camera.zoom >= 0.55 {
            let z_font = FontId::monospace((8.5 * camera.zoom).clamp(6.5, 11.0));
            painter.text(
                camera.world_to_screen(
                    rect,
                    Pos2::new(lab.canvas_pos[0] + 14.0, lab.canvas_pos[1] + 50.0),
                ),
                Align2::LEFT_CENTER,
                "FOLDERS",
                z_font.clone(),
                pal.text_muted.linear_multiply(0.85),
            );
            painter.text(
                camera.world_to_screen(
                    rect,
                    Pos2::new(
                        lab.canvas_pos[0] + lab.canvas_size[0] - 14.0,
                        lab.canvas_pos[1] + 50.0,
                    ),
                ),
                Align2::RIGHT_CENTER,
                "MCPS & SERVICES",
                z_font,
                pal.text_muted.linear_multiply(0.85),
            );
        }

        // Determine which stations are actively occupied by agents in this lab
        let lab_agents: Vec<&AgentConfig> = agents.iter().filter(|a| a.lab_id == lab.id).collect();
        let active_stations: Vec<StationKind> = lab_agents
            .iter()
            .filter_map(|a| {
                let st = statuses.get(&a.id)?;
                if st.is_busy() {
                    Some(st.target_station())
                } else {
                    None
                }
            })
            .collect();

        // Draw interior stations
        let stations = stations_by_lab
            .get(&lab.id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);

        for station in stations {
            let smin = camera.world_to_screen(
                rect,
                Pos2::new(
                    lab.canvas_pos[0] + station.local_min[0],
                    lab.canvas_pos[1] + station.local_min[1],
                ),
            );
            let smax = camera.world_to_screen(
                rect,
                Pos2::new(
                    lab.canvas_pos[0] + station.local_min[0] + station.local_size[0],
                    lab.canvas_pos[1] + station.local_min[1] + station.local_size[1],
                ),
            );
            let srect = Rect::from_min_max(smin, smax);
            let is_active = active_stations
                .iter()
                .any(|k| station_matches(k, &station.kind));

            draw_station(
                &painter,
                srect,
                station,
                is_active,
                accent,
                camera.zoom,
                &pal,
            );

            if let Some(p) = pointer_pos {
                if srect.contains(p) {
                    hover_tooltip = Some(station_tooltip(station));
                }
            }
        }

        // Draw Agent Avatars inside this Lab
        for agent in &lab_agents {
            let sim_state = sim.agents.get(&agent.id);
            let local_pos = sim_state
                .map(|s| s.local_pos)
                .unwrap_or([lab.canvas_size[0] * 0.5, lab.canvas_size[1] * 0.5]);
            let bob = sim_state
                .map(|s| s.bob_phase.sin() * 2.4 * camera.zoom)
                .unwrap_or(0.0);
            let pulse = sim_state.map(|s| s.pulse_phase).unwrap_or(0.0);
            let status = statuses
                .get(&agent.id)
                .cloned()
                .unwrap_or(AgentStatus::Idle);

            let center = camera.world_to_screen(
                rect,
                Pos2::new(
                    lab.canvas_pos[0] + local_pos[0],
                    lab.canvas_pos[1] + local_pos[1],
                ),
            ) + Vec2::new(0.0, bob);

            // Draw tether beam to active station when running a tool
            if matches!(status, AgentStatus::RunningTool { .. }) {
                let target_kind = status.target_station();
                let anchor_local =
                    crate::sim::world::find_station_anchor(stations, &target_kind, lab.canvas_size);
                let anchor_screen = camera.world_to_screen(
                    rect,
                    Pos2::new(
                        lab.canvas_pos[0] + anchor_local[0],
                        lab.canvas_pos[1] + anchor_local[1],
                    ),
                );
                draw_dashed_line(
                    &painter,
                    center,
                    anchor_screen,
                    Stroke::new(1.6 * camera.zoom, pal.color_running),
                    6.0 * camera.zoom,
                    4.0 * camera.zoom,
                    sim.elapsed * 26.0,
                );
            }

            let radius_px = 16.0 * camera.zoom;
            let is_open = open_agent_windows.contains(&agent.id);
            let is_hovered = pointer_pos
                .map(|p| p.distance(center) <= radius_px + 6.0)
                .unwrap_or(false);

            draw_agent_avatar(
                &painter,
                center,
                radius_px,
                agent,
                &status,
                pulse,
                is_open,
                is_hovered,
                camera.zoom,
                &pal,
            );

            if is_hovered {
                hover_tooltip = Some(format!(
                    "{} ({}) — {}\nStatus: {}\nClick to open Inspector & Chat",
                    agent.name,
                    agent.provider.short_badge(),
                    agent.role,
                    status.short_text()
                ));
                if response.clicked() && !consumed_click {
                    actions.push(CanvasAction::OpenAgent(agent.id));
                    consumed_click = true;
                }
            }
        }

        // Resize handle at bottom-right corner
        let resize_handle = Rect::from_min_max(
            Pos2::new(lab_rect.max.x - 14.0, lab_rect.max.y - 14.0),
            lab_rect.max,
        );
        painter.line_segment(
            [
                Pos2::new(lab_rect.max.x - 10.0, lab_rect.max.y - 3.0),
                Pos2::new(lab_rect.max.x - 3.0, lab_rect.max.y - 10.0),
            ],
            Stroke::new(1.2_f32, pal.border_strong),
        );

        // Start dragging or resizing Lab
        if primary_pressed && !consumed_click {
            if let Some(p) = pointer_pos {
                if resize_handle.contains(p) {
                    interaction.resizing_lab = Some(lab.id);
                    consumed_click = true;
                } else if header_rect.contains(p) && !add_btn.contains(p) && !edit_btn.contains(p) {
                    interaction.dragging_lab = Some(lab.id);
                    consumed_click = true;
                }
            }
        }
    }

    // Apply Lab drag / resize or Canvas pan
    if primary_down {
        if let Some(drag_id) = interaction.dragging_lab {
            if let Some(lab) = labs.iter_mut().find(|l| l.id == drag_id) {
                lab.canvas_pos[0] += drag_delta.x / camera.zoom;
                lab.canvas_pos[1] += drag_delta.y / camera.zoom;
            }
        } else if let Some(res_id) = interaction.resizing_lab {
            if let Some(lab) = labs.iter_mut().find(|l| l.id == res_id) {
                lab.canvas_size[0] = (lab.canvas_size[0] + drag_delta.x / camera.zoom).max(380.0);
                lab.canvas_size[1] = (lab.canvas_size[1] + drag_delta.y / camera.zoom).max(270.0);
            }
        } else if response.dragged_by(egui::PointerButton::Primary)
            || response.dragged_by(egui::PointerButton::Middle)
            || response.dragged_by(egui::PointerButton::Secondary)
        {
            camera.pan += drag_delta;
        }
    } else if response.dragged_by(egui::PointerButton::Middle)
        || response.dragged_by(egui::PointerButton::Secondary)
    {
        camera.pan += drag_delta;
    }

    if primary_released {
        if let Some(id) = interaction.dragging_lab.take() {
            actions.push(CanvasAction::LabMovedOrResized(id));
        }
        if let Some(id) = interaction.resizing_lab.take() {
            actions.push(CanvasAction::LabMovedOrResized(id));
        }
    }

    // 4. Draw animated handoff packets traveling across labs/conduits
    for pkt in &sim.packets {
        if let (Some(from_lab), Some(to_lab)) = (
            labs_snapshot.get(&pkt.from_lab),
            labs_snapshot.get(&pkt.to_lab),
        ) {
            let (p0, p1, p2, p3) = if pkt.from_lab == pkt.to_lab {
                let a_pos = sim
                    .agents
                    .get(&pkt.from_agent)
                    .map(|s| s.local_pos)
                    .unwrap_or([120.0, 120.0]);
                let b_pos = sim
                    .agents
                    .get(&pkt.to_agent)
                    .map(|s| s.local_pos)
                    .unwrap_or([260.0, 180.0]);
                let s0 = camera.world_to_screen(
                    rect,
                    Pos2::new(
                        from_lab.canvas_pos[0] + a_pos[0],
                        from_lab.canvas_pos[1] + a_pos[1],
                    ),
                );
                let s3 = camera.world_to_screen(
                    rect,
                    Pos2::new(
                        to_lab.canvas_pos[0] + b_pos[0],
                        to_lab.canvas_pos[1] + b_pos[1],
                    ),
                );
                let mid = Pos2::new(
                    (s0.x + s3.x) * 0.5,
                    (s0.y + s3.y) * 0.5 - 35.0 * camera.zoom,
                );
                (s0, mid, mid, s3)
            } else {
                conduit_bezier_points(rect, camera, from_lab, to_lab)
            };

            let pos = eval_cubic(p0, p1, p2, p3, pkt.progress);
            painter.circle_filled(
                pos,
                9.5 * camera.zoom,
                Color32::from_rgba_unmultiplied(
                    pal.color_handoff.r(),
                    pal.color_handoff.g(),
                    pal.color_handoff.b(),
                    65,
                ),
            );
            painter.circle_filled(pos, 4.8 * camera.zoom, pal.color_handoff);
            painter.circle_filled(pos, 2.2 * camera.zoom, pal.text_primary);
            painter.text(
                Pos2::new(pos.x, pos.y - 14.0 * camera.zoom),
                Align2::CENTER_BOTTOM,
                &pkt.label,
                FontId::proportional((10.0 * camera.zoom).clamp(8.0, 13.0)),
                pal.color_handoff,
            );
        }
    }

    // 5. Minimap overlay in bottom-right corner
    draw_minimap(
        ui, &painter, rect, camera, labs, agents, statuses, &conduits, &pal,
    );

    // 6. Floating canvas legend & zoom badge in bottom-left
    draw_canvas_hud(&painter, rect, camera, labs.len(), conduits.len(), &pal);

    // Hover tooltip
    if let Some(tip) = hover_tooltip {
        egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), egui::Id::new("canvas_tip"), |ui| {
            ui.label(tip);
        });
    }

    actions
}

fn station_matches(a: &StationKind, b: &StationKind) -> bool {
    if a == b {
        return true;
    }
    if let (StationKind::Mcp(x), StationKind::Mcp(y)) = (a, b) {
        let xl = x.to_lowercase();
        let yl = y.to_lowercase();
        return xl == yl || xl.contains(&yl) || yl.contains(&xl);
    }
    false
}

fn station_tooltip(st: &StationLayout) -> String {
    match &st.kind {
        StationKind::Folder(p) => format!("Connected Folder ({})\n{}", st.sublabel, p.display()),
        StationKind::Mcp(name) => {
            let status_s = st.status_dot.map(|s| s.label()).unwrap_or("Configured");
            format!(
                "MCP / Service: {}\nProvider: {} · {}",
                name, st.sublabel, status_s
            )
        }
        StationKind::ToolCode => "Code & File Editing Workbench".to_string(),
        StationKind::ToolTerminal => "Terminal / Shell Command Workbench".to_string(),
        StationKind::ToolWeb => "Web Search & Network Workbench".to_string(),
        StationKind::ToolGit => "Git / Version Control Bay".to_string(),
        StationKind::ThinkingDesk => "Thinking & Planning Desk".to_string(),
        StationKind::IdleLounge => "Idle Lounge Pad".to_string(),
    }
}

fn draw_corner_brackets(painter: &egui::Painter, rect: Rect, len: f32, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    // Top-left
    painter.line_segment([rect.min, Pos2::new(rect.min.x + len, rect.min.y)], stroke);
    painter.line_segment([rect.min, Pos2::new(rect.min.x, rect.min.y + len)], stroke);
    // Top-right
    let tr = Pos2::new(rect.max.x, rect.min.y);
    painter.line_segment([tr, Pos2::new(tr.x - len, tr.y)], stroke);
    painter.line_segment([tr, Pos2::new(tr.x, tr.y + len)], stroke);
    // Bottom-left
    let bl = Pos2::new(rect.min.x, rect.max.y);
    painter.line_segment([bl, Pos2::new(bl.x + len, bl.y)], stroke);
    painter.line_segment([bl, Pos2::new(bl.x, bl.y - len)], stroke);
    // Bottom-right
    painter.line_segment([rect.max, Pos2::new(rect.max.x - len, rect.max.y)], stroke);
    painter.line_segment([rect.max, Pos2::new(rect.max.x, rect.max.y - len)], stroke);
}

fn draw_blueprint_grid(
    painter: &egui::Painter,
    rect: Rect,
    camera: &CanvasCamera,
    pal: &theme::ThemePalette,
) {
    let minor_step = 32.0 * camera.zoom;
    if minor_step < 8.0 {
        return;
    }
    let major_every = 4;

    let start_x = ((camera.pan.x % minor_step) + minor_step) % minor_step;
    let start_y = ((camera.pan.y % minor_step) + minor_step) % minor_step;

    let base_col = (-(camera.pan.x / minor_step).floor()) as i32;
    let base_row = (-(camera.pan.y / minor_step).floor()) as i32;

    let mut major_xs = Vec::new();
    let mut x = rect.min.x + start_x;
    let mut col = base_col;
    while x < rect.max.x {
        let is_major = col.rem_euclid(major_every) == 0;
        let color = if is_major {
            major_xs.push(x);
            pal.bg_grid_major
        } else {
            pal.bg_grid_minor
        };
        painter.line_segment(
            [Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)],
            Stroke::new(1.0_f32, color),
        );
        x += minor_step;
        col += 1;
    }

    let mut major_ys = Vec::new();
    let mut y = rect.min.y + start_y;
    let mut row = base_row;
    while y < rect.max.y {
        let is_major = row.rem_euclid(major_every) == 0;
        let color = if is_major {
            major_ys.push(y);
            pal.bg_grid_major
        } else {
            pal.bg_grid_minor
        };
        painter.line_segment(
            [Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y)],
            Stroke::new(1.0_f32, color),
        );
        y += minor_step;
        row += 1;
    }

    // Observatory Star-Chart signature: calibrated (+) coordinate reticles at major intersections
    if pal.show_grid_reticles && minor_step >= 16.0 {
        let arm = (3.5 * camera.zoom).clamp(2.0, 5.0);
        let r_stroke = Stroke::new(1.0_f32, pal.bg_grid_reticle);
        for &mx in &major_xs {
            for &my in &major_ys {
                painter.line_segment([Pos2::new(mx - arm, my), Pos2::new(mx + arm, my)], r_stroke);
                painter.line_segment([Pos2::new(mx, my - arm), Pos2::new(mx, my + arm)], r_stroke);
            }
        }
    }
}

fn draw_canvas_button(
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    accent: Color32,
    pointer_pos: Option<Pos2>,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let hovered = pointer_pos.map(|p| rect.contains(p)).unwrap_or(false);
    let fill = if hovered {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 46)
    } else {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 18)
    };
    painter.rect_filled(rect, CornerRadius::same(3), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(
            1.0_f32,
            accent.linear_multiply(if hovered { 0.9 } else { 0.48 }),
        ),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional((10.0 * zoom).clamp(7.5, 13.0)),
        pal.text_primary,
    );
}

fn draw_station(
    painter: &egui::Painter,
    rect: Rect,
    station: &StationLayout,
    is_active: bool,
    lab_accent: Color32,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let is_pad = matches!(
        station.kind,
        StationKind::ThinkingDesk | StationKind::IdleLounge
    );
    let fill = if is_active {
        Color32::from_rgba_unmultiplied(
            pal.color_running.r(),
            pal.color_running.g(),
            pal.color_running.b(),
            28,
        )
    } else if is_pad {
        pal.bg_pad
    } else {
        pal.bg_station
    };
    let border = if is_active {
        Stroke::new(1.4_f32, pal.color_running)
    } else if matches!(station.kind, StationKind::Folder(_)) && station.sublabel == "root" {
        Stroke::new(1.0_f32, lab_accent.linear_multiply(0.65))
    } else {
        Stroke::new(1.0_f32, pal.border_subtle)
    };

    let rad = (3.5 * zoom).clamp(2.0, 5.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(rad), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(rad),
        border,
        egui::StrokeKind::Inside,
    );

    if zoom < 0.48 {
        return;
    }

    let font = FontId::monospace((9.5 * zoom).clamp(7.0, 12.0));
    let small_font = FontId::monospace((8.0 * zoom).clamp(6.0, 10.0));

    match &station.kind {
        StationKind::Folder(_) => {
            // Simple crisp folder glyph
            let gx = rect.min.x + 8.0 * zoom;
            let gy = rect.center().y;
            let icon_rect = Rect::from_center_size(
                Pos2::new(gx + 3.0 * zoom, gy + 1.0 * zoom),
                Vec2::new(9.0 * zoom, 7.0 * zoom),
            );
            painter.rect_filled(
                icon_rect,
                CornerRadius::same(1),
                lab_accent.linear_multiply(0.8),
            );
            let label = crate::runtime::protocol::truncate_str(&station.label, 12);
            painter.text(
                Pos2::new(rect.min.x + 19.0 * zoom, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                pal.text_primary,
            );
        }
        StationKind::Mcp(_) => {
            let dot_color = station
                .status_dot
                .map(theme::mcp_status_color)
                .unwrap_or(pal.color_thinking);
            painter.circle_filled(
                Pos2::new(rect.min.x + 9.0 * zoom, rect.center().y),
                3.2 * zoom,
                dot_color,
            );
            let label = crate::runtime::protocol::truncate_str(&station.label, 13);
            painter.text(
                Pos2::new(rect.min.x + 17.0 * zoom, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                pal.text_primary,
            );
        }
        StationKind::ThinkingDesk | StationKind::IdleLounge => {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                &station.label,
                small_font,
                if is_active {
                    pal.color_thinking
                } else {
                    pal.text_muted
                },
            );
        }
        _ => {
            // Tool workbenches
            painter.text(
                Pos2::new(rect.center().x, rect.center().y - 4.0 * zoom),
                Align2::CENTER_CENTER,
                &station.label,
                font,
                if is_active {
                    pal.color_running
                } else {
                    pal.text_primary
                },
            );
            painter.text(
                Pos2::new(rect.center().x, rect.center().y + 6.5 * zoom),
                Align2::CENTER_CENTER,
                &station.sublabel,
                small_font,
                pal.text_muted,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_agent_avatar(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    agent: &AgentConfig,
    status: &AgentStatus,
    pulse: f32,
    is_open: bool,
    is_hovered: bool,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let status_col = theme::status_color(status);
    let body_col = theme::rgb(agent.avatar_color);

    // Animated outer halo when busy / needs approval / selected
    if status.is_busy() || matches!(status, AgentStatus::NeedsApproval { .. }) {
        let wave = (pulse.sin() * 0.5 + 0.5) * 6.0 * zoom;
        let alpha = (68.0 - wave * 4.5).clamp(16.0, 82.0) as u8;
        painter.circle_filled(
            center,
            radius + 4.0 * zoom + wave,
            Color32::from_rgba_unmultiplied(status_col.r(), status_col.g(), status_col.b(), alpha),
        );
    }

    if is_open || is_hovered {
        painter.circle_stroke(
            center,
            radius + 4.5 * zoom,
            Stroke::new(1.5_f32, pal.text_primary.linear_multiply(0.85)),
        );
    }

    // Avatar geometric body
    let stroke = Stroke::new((2.2 * zoom).clamp(1.2, 3.0), status_col);
    match agent.avatar_shape {
        AvatarShape::Circle => {
            painter.circle_filled(center, radius, body_col);
            painter.circle_stroke(center, radius, stroke);
        }
        AvatarShape::RoundedSquare => {
            let r = Rect::from_center_size(center, Vec2::splat(radius * 1.85));
            let cr = CornerRadius::same((6.0 * zoom).clamp(3.0, 10.0) as u8);
            painter.rect_filled(r, cr, body_col);
            painter.rect_stroke(r, cr, stroke, egui::StrokeKind::Inside);
        }
        AvatarShape::Hexagon => {
            let pts: Vec<Pos2> = (0..6)
                .map(|i| {
                    let a = (i as f32) * std::f32::consts::TAU / 6.0 - std::f32::consts::FRAC_PI_6;
                    Pos2::new(
                        center.x + a.cos() * radius * 1.08,
                        center.y + a.sin() * radius * 1.08,
                    )
                })
                .collect();
            painter.add(egui::Shape::convex_polygon(pts, body_col, stroke));
        }
        AvatarShape::Diamond => {
            let r = radius * 1.15;
            let pts = vec![
                Pos2::new(center.x, center.y - r),
                Pos2::new(center.x + r, center.y),
                Pos2::new(center.x, center.y + r),
                Pos2::new(center.x - r, center.y),
            ];
            painter.add(egui::Shape::convex_polygon(pts, body_col, stroke));
        }
    }

    // Minimalist expressive eyes inside avatar
    let eye_y = center.y - radius * 0.12;
    let eye_dx = radius * 0.28;
    let eye_r = (2.1 * zoom).clamp(1.2, 3.2);
    painter.circle_filled(Pos2::new(center.x - eye_dx, eye_y), eye_r, pal.bg_canvas);
    painter.circle_filled(Pos2::new(center.x + eye_dx, eye_y), eye_r, pal.bg_canvas);

    // Provider mini-badge on bottom-right corner
    let badge_pos = Pos2::new(center.x + radius * 0.78, center.y + radius * 0.72);
    let badge_col = theme::provider_color(agent.provider);
    painter.circle_filled(badge_pos, (6.2 * zoom).clamp(4.0, 8.0), pal.bg_lab);
    painter.circle_filled(badge_pos, (5.0 * zoom).clamp(3.2, 7.0), badge_col);
    if zoom >= 0.65 {
        let letter = match agent.provider {
            crate::model::Provider::Agy => "A",
            crate::model::Provider::Claude => "C",
        };
        painter.text(
            badge_pos,
            Align2::CENTER_CENTER,
            letter,
            FontId::monospace((7.5 * zoom).clamp(6.0, 10.0)),
            pal.bg_canvas,
        );
    }

    // Nameplate below avatar
    if zoom >= 0.48 {
        painter.text(
            Pos2::new(center.x, center.y + radius + 9.0 * zoom),
            Align2::CENTER_CENTER,
            &agent.name,
            FontId::proportional((11.0 * zoom).clamp(8.0, 14.0)),
            pal.text_primary,
        );
    }

    // Floating activity pill above avatar when active or alerting
    if zoom >= 0.55 && !matches!(status, AgentStatus::Idle) {
        let label = crate::runtime::protocol::truncate_str(&status.short_text(), 22);
        let pill_w = ((label.len() as f32) * 5.8 + 14.0) * zoom;
        let pill_h = 16.0 * zoom;
        let pill_rect = Rect::from_center_size(
            Pos2::new(center.x, center.y - radius - 13.0 * zoom),
            Vec2::new(pill_w.max(46.0 * zoom), pill_h),
        );
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(
                pal.bg_panel.r(),
                pal.bg_panel.g(),
                pal.bg_panel.b(),
                238,
            ),
        );
        painter.rect_stroke(
            pill_rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, status_col.linear_multiply(0.85)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pill_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace((8.8 * zoom).clamp(7.0, 11.5)),
            status_col,
        );
    }
}

fn conduit_bezier_points(
    rect: Rect,
    camera: &CanvasCamera,
    from_lab: &Lab,
    to_lab: &Lab,
) -> (Pos2, Pos2, Pos2, Pos2) {
    let from_center = Pos2::new(
        from_lab.canvas_pos[0] + from_lab.canvas_size[0] * 0.5,
        from_lab.canvas_pos[1] + from_lab.canvas_size[1] * 0.5,
    );
    let to_center = Pos2::new(
        to_lab.canvas_pos[0] + to_lab.canvas_size[0] * 0.5,
        to_lab.canvas_pos[1] + to_lab.canvas_size[1] * 0.5,
    );

    let dx = to_center.x - from_center.x;
    let dy = to_center.y - from_center.y;

    let (w0, dir0, w3, dir3) = if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            (
                Pos2::new(
                    from_lab.canvas_pos[0] + from_lab.canvas_size[0],
                    from_center.y,
                ),
                Vec2::new(1.0, 0.0),
                Pos2::new(to_lab.canvas_pos[0], to_center.y),
                Vec2::new(-1.0, 0.0),
            )
        } else {
            (
                Pos2::new(from_lab.canvas_pos[0], from_center.y),
                Vec2::new(-1.0, 0.0),
                Pos2::new(to_lab.canvas_pos[0] + to_lab.canvas_size[0], to_center.y),
                Vec2::new(1.0, 0.0),
            )
        }
    } else if dy >= 0.0 {
        (
            Pos2::new(
                from_center.x,
                from_lab.canvas_pos[1] + from_lab.canvas_size[1],
            ),
            Vec2::new(0.0, 1.0),
            Pos2::new(to_center.x, to_lab.canvas_pos[1]),
            Vec2::new(0.0, -1.0),
        )
    } else {
        (
            Pos2::new(from_center.x, from_lab.canvas_pos[1]),
            Vec2::new(0.0, -1.0),
            Pos2::new(to_center.x, to_lab.canvas_pos[1] + to_lab.canvas_size[1]),
            Vec2::new(0.0, 1.0),
        )
    };

    let dist = w0.distance(w3);
    let handle = (dist * 0.42).clamp(40.0, 180.0);
    let p0 = camera.world_to_screen(rect, w0);
    let p1 = camera.world_to_screen(rect, w0 + dir0 * handle);
    let p2 = camera.world_to_screen(rect, w3 + dir3 * handle);
    let p3 = camera.world_to_screen(rect, w3);
    (p0, p1, p2, p3)
}

fn eval_cubic(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    Pos2::new(
        uuu * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + ttt * p3.x,
        uuu * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + ttt * p3.y,
    )
}

fn draw_conduit(
    painter: &egui::Painter,
    rect: Rect,
    camera: &CanvasCamera,
    from_lab: &Lab,
    to_lab: &Lab,
    conduit: &crate::sim::EffectiveConduit,
    elapsed: f32,
) {
    let (p0, p1, p2, p3) = conduit_bezier_points(rect, camera, from_lab, to_lab);
    let color = theme::link_color(conduit.kind);

    let steps = 28;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        pts.push(eval_cubic(p0, p1, p2, p3, i as f32 / steps as f32));
    }

    // Soft glow backing
    painter.add(egui::Shape::line(
        pts.clone(),
        Stroke::new(
            (5.0 * camera.zoom).clamp(2.5, 7.0),
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 36),
        ),
    ));

    if conduit.kind == LinkKind::SharedFolder {
        for pair in pts.chunks(2) {
            if pair.len() == 2 {
                painter.line_segment([pair[0], pair[1]], Stroke::new(2.0 * camera.zoom, color));
            }
        }
    } else {
        painter.add(egui::Shape::line(
            pts,
            Stroke::new((2.2 * camera.zoom).clamp(1.2, 3.2), color),
        ));
    }

    // Port sockets on each lab border
    painter.circle_filled(p0, 4.0 * camera.zoom, color);
    painter.circle_filled(p3, 4.0 * camera.zoom, color);

    // Animated directional pulse dot along workflow handoff conduits
    let pal = theme::palette();
    if conduit.kind == LinkKind::WorkflowHandoff {
        let t = (elapsed * 0.35) % 1.0;
        let dot = eval_cubic(p0, p1, p2, p3, t);
        painter.circle_filled(dot, 3.0 * camera.zoom, pal.text_primary);
    }

    // Midpoint label badge
    if camera.zoom >= 0.55 {
        let mid = eval_cubic(p0, p1, p2, p3, 0.5);
        let label = crate::runtime::protocol::truncate_str(&conduit.label, 24);
        let pill_w = ((label.len() as f32) * 5.8 + 14.0) * camera.zoom;
        let pill_rect = Rect::from_center_size(
            mid,
            Vec2::new(pill_w.max(60.0 * camera.zoom), 18.0 * camera.zoom),
        );
        painter.rect_filled(pill_rect, CornerRadius::same(4), pal.bg_panel);
        painter.rect_stroke(
            pill_rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, color.linear_multiply(0.75)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pill_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace((9.0 * camera.zoom).clamp(7.0, 12.0)),
            color,
        );
    }
}

fn draw_dashed_line(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    stroke: Stroke,
    dash: f32,
    gap: f32,
    phase: f32,
) {
    let dir = to - from;
    let total = dir.length();
    if total < 1.0 {
        return;
    }
    let unit = dir / total;
    let cycle = dash + gap;
    let mut dist = (phase % cycle) - cycle;
    while dist < total {
        let start = dist.max(0.0);
        let end = (dist + dash).min(total);
        if end > start {
            painter.line_segment([from + unit * start, from + unit * end], stroke);
        }
        dist += cycle;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_minimap(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    viewport: Rect,
    camera: &mut CanvasCamera,
    labs: &[Lab],
    agents: &[AgentConfig],
    statuses: &HashMap<Uuid, AgentStatus>,
    conduits: &[crate::sim::EffectiveConduit],
    pal: &theme::ThemePalette,
) {
    let mm_size = Vec2::new(172.0, 112.0);
    let mm_rect = Rect::from_min_size(
        Pos2::new(
            viewport.max.x - mm_size.x - 14.0,
            viewport.max.y - mm_size.y - 14.0,
        ),
        mm_size,
    );

    painter.rect_filled(
        mm_rect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(pal.bg_panel.r(), pal.bg_panel.g(), pal.bg_panel.b(), 238),
    );
    painter.rect_stroke(
        mm_rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, pal.border_subtle),
        egui::StrokeKind::Inside,
    );
    draw_corner_brackets(painter, mm_rect, 6.0, pal.border_strong);

    if labs.is_empty() {
        return;
    }

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for lab in labs {
        min_x = min_x.min(lab.canvas_pos[0]);
        min_y = min_y.min(lab.canvas_pos[1]);
        max_x = max_x.max(lab.canvas_pos[0] + lab.canvas_size[0]);
        max_y = max_y.max(lab.canvas_pos[1] + lab.canvas_size[1]);
    }
    let pad = 160.0;
    min_x -= pad;
    min_y -= pad;
    max_x += pad;
    max_y += pad;

    let world_w = (max_x - min_x).max(400.0);
    let world_h = (max_y - min_y).max(300.0);
    let inner = mm_rect.shrink(8.0);
    let scale = (inner.width() / world_w).min(inner.height() / world_h);

    let to_mm = |wx: f32, wy: f32| -> Pos2 {
        Pos2::new(
            inner.min.x + (wx - min_x) * scale,
            inner.min.y + (wy - min_y) * scale,
        )
    };

    // Draw conduits on minimap
    let lab_map: HashMap<Uuid, &Lab> = labs.iter().map(|l| (l.id, l)).collect();
    for c in conduits {
        if let (Some(a), Some(b)) = (lab_map.get(&c.from_lab_id), lab_map.get(&c.to_lab_id)) {
            let p1 = to_mm(
                a.canvas_pos[0] + a.canvas_size[0] * 0.5,
                a.canvas_pos[1] + a.canvas_size[1] * 0.5,
            );
            let p2 = to_mm(
                b.canvas_pos[0] + b.canvas_size[0] * 0.5,
                b.canvas_pos[1] + b.canvas_size[1] * 0.5,
            );
            painter.line_segment([p1, p2], Stroke::new(1.0_f32, theme::link_color(c.kind)));
        }
    }

    // Draw labs & active agent dots
    for lab in labs {
        let p0 = to_mm(lab.canvas_pos[0], lab.canvas_pos[1]);
        let p1 = to_mm(
            lab.canvas_pos[0] + lab.canvas_size[0],
            lab.canvas_pos[1] + lab.canvas_size[1],
        );
        let r = Rect::from_min_max(p0, p1);
        let accent = theme::rgb(lab.accent_color);
        painter.rect_filled(
            r,
            CornerRadius::same(2),
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 45),
        );
        painter.rect_stroke(
            r,
            CornerRadius::same(2),
            Stroke::new(1.0_f32, accent),
            egui::StrokeKind::Inside,
        );

        let busy_count = agents
            .iter()
            .filter(|a| {
                a.lab_id == lab.id && statuses.get(&a.id).map(|s| s.is_busy()).unwrap_or(false)
            })
            .count();
        if busy_count > 0 {
            painter.circle_filled(r.center(), 2.8, pal.color_running);
        }
    }

    // Draw current viewport rect on minimap
    let vp_w0 = camera.screen_to_world(viewport, viewport.min);
    let vp_w1 = camera.screen_to_world(viewport, viewport.max);
    let vp_mm =
        Rect::from_min_max(to_mm(vp_w0.x, vp_w0.y), to_mm(vp_w1.x, vp_w1.y)).intersect(mm_rect);
    painter.rect_stroke(
        vp_mm,
        CornerRadius::same(2),
        Stroke::new(1.2_f32, pal.accent_brand.linear_multiply(0.85)),
        egui::StrokeKind::Inside,
    );

    // Click minimap to jump camera
    let mm_resp = ui.interact(
        mm_rect,
        egui::Id::new("world_minimap"),
        Sense::click_and_drag(),
    );
    if (mm_resp.clicked() || mm_resp.dragged()) && mm_resp.interact_pointer_pos().is_some() {
        let p = mm_resp.interact_pointer_pos().unwrap();
        let wx = min_x + (p.x - inner.min.x) / scale;
        let wy = min_y + (p.y - inner.min.y) / scale;
        camera.pan = Vec2::new(
            viewport.width() * 0.5 - wx * camera.zoom,
            viewport.height() * 0.5 - wy * camera.zoom,
        );
    }
}

fn draw_canvas_hud(
    painter: &egui::Painter,
    viewport: Rect,
    camera: &CanvasCamera,
    lab_count: usize,
    conduit_count: usize,
    pal: &theme::ThemePalette,
) {
    let text = format!(
        "Zoom: {:.0}%  ·  {} Labs  ·  {} Links  ·  Drag empty space to pan, scroll to zoom, click any avatar to chat",
        camera.zoom * 100.0,
        lab_count,
        conduit_count
    );
    let galley = painter.layout_no_wrap(text, FontId::monospace(10.5), pal.text_muted);
    let pos = Pos2::new(viewport.min.x + 14.0, viewport.max.y - 16.0);
    let bg_rect = Rect::from_min_max(
        Pos2::new(pos.x - 6.0, pos.y - galley.size().y - 4.0),
        Pos2::new(pos.x + galley.size().x + 6.0, pos.y + 4.0),
    );
    painter.rect_filled(
        bg_rect,
        CornerRadius::same(3),
        Color32::from_rgba_unmultiplied(pal.bg_panel.r(), pal.bg_panel.g(), pal.bg_panel.b(), 220),
    );
    painter.rect_stroke(
        bg_rect,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, pal.border_subtle),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        Pos2::new(pos.x, pos.y - galley.size().y),
        galley,
        pal.text_muted,
    );
}
