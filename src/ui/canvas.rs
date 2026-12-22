use chrono::Utc;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, Vec2,
};
use std::collections::HashMap;
use uuid::Uuid;

use crate::model::{
    find_preset_by_id, ActivityChip, ActivityChipKind, AgentAttention, AgentConfig, AgentStatus,
    AgentUsageStats, AvatarShape, BehaviorPreset, DiscoveredMcp, Lab, LabGitStatus, LabLink,
    LinkKind, StationKind, Workflow,
};
use crate::overseer::log::ActionLogEntry;
use crate::sim::world::{
    agent_live_edges, collect_linked_dirs_for_lab, compute_lab_auto_fit_size, effective_lab_size,
    ring_agent_count, ring_center, ring_min_lab_size,
};
use crate::sim::{compute_lab_stations, derive_effective_conduits, StationLayout, WorldSim};
use crate::ui::{avatar_editor, theme};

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
            let eff = effective_lab_size(lab);
            min_x = min_x.min(lab.canvas_pos[0]);
            min_y = min_y.min(lab.canvas_pos[1]);
            max_x = max_x.max(lab.canvas_pos[0] + eff[0]);
            max_y = max_y.max(lab.canvas_pos[1] + eff[1]);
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
        let eff = effective_lab_size(lab);
        let cx = lab.canvas_pos[0] + eff[0] * 0.5;
        let cy = lab.canvas_pos[1] + eff[1] * 0.5;
        self.pan = Vec2::new(
            viewport.width() * 0.5 - cx * self.zoom,
            viewport.height() * 0.5 - cy * self.zoom,
        );
    }
}

#[derive(Default)]
pub struct CanvasTelemetry<'a> {
    pub usage_stats: Option<&'a HashMap<Uuid, AgentUsageStats>>,
    pub git_statuses: Option<&'a HashMap<Uuid, LabGitStatus>>,
    /// Overseer actions waiting for approval (badge on the Command Lab header).
    pub pending_approvals: usize,
    /// Global Lab Overseer auto-watch default (a Lab may override it).
    pub auto_watch_default: bool,
    /// User-created Role & Personality presets for tooltip labels.
    pub custom_presets: &'a [BehaviorPreset],
    pub action_log: &'a [ActionLogEntry],
}

#[derive(Debug, Clone)]
pub enum CanvasAction {
    OpenAgent(Uuid),
    OpenAddAgent(Uuid),
    OpenEditLab(Uuid),
    LabMovedOrResized(Uuid),
    ToggleLabCollapsed(Uuid),
    OpenConnectLabs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

pub fn hit_test_resize_edge(lab_rect: Rect, pointer: Pos2, collapsed: bool) -> Option<ResizeEdge> {
    const OUT: f32 = 4.0;
    const EDGE: f32 = 8.0;
    const CORNER: f32 = 12.0;

    if !lab_rect.expand(OUT).contains(pointer) {
        return None;
    }

    let dx_l = pointer.x - lab_rect.min.x;
    let dx_r = lab_rect.max.x - pointer.x;
    let dy_t = pointer.y - lab_rect.min.y;
    let dy_b = lab_rect.max.y - pointer.y;

    if collapsed {
        if dx_l <= EDGE {
            return Some(ResizeEdge::W);
        }
        if dx_r <= EDGE {
            return Some(ResizeEdge::E);
        }
        return None;
    }

    if dx_l <= CORNER && dy_t <= CORNER {
        return Some(ResizeEdge::Nw);
    }
    if dx_r <= CORNER && dy_t <= CORNER {
        return Some(ResizeEdge::Ne);
    }
    if dx_l <= CORNER && dy_b <= CORNER {
        return Some(ResizeEdge::Sw);
    }
    if dx_r <= CORNER && dy_b <= CORNER {
        return Some(ResizeEdge::Se);
    }

    if dy_t <= EDGE {
        return Some(ResizeEdge::N);
    }
    if dy_b <= EDGE {
        return Some(ResizeEdge::S);
    }
    if dx_l <= EDGE {
        return Some(ResizeEdge::W);
    }
    if dx_r <= EDGE {
        return Some(ResizeEdge::E);
    }
    None
}

fn resize_cursor_icon(edge: ResizeEdge) -> CursorIcon {
    match edge {
        ResizeEdge::E | ResizeEdge::W => CursorIcon::ResizeHorizontal,
        ResizeEdge::N | ResizeEdge::S => CursorIcon::ResizeVertical,
        ResizeEdge::Nw | ResizeEdge::Se => CursorIcon::ResizeNwSe,
        ResizeEdge::Ne | ResizeEdge::Sw => CursorIcon::ResizeNeSw,
    }
}

fn snap_grid(v: f32) -> f32 {
    (v / 32.0).round() * 32.0
}

#[derive(Default)]
pub struct CanvasInteraction {
    dragging_lab: Option<Uuid>,
    resizing_lab: Option<(Uuid, ResizeEdge)>,
    drag_raw_pos: Option<[f32; 2]>,
    resize_raw_rect: Option<([f32; 2], [f32; 2])>,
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
    telemetry: CanvasTelemetry<'_>,
) -> Vec<CanvasAction> {
    let mut actions = Vec::new();
    let pal = theme::palette();
    let settings = theme::app_settings();
    let typo = &settings.typography;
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
                let sens = settings.zoom_sensitivity.clamp(0.5, 2.0);
                let factor = (1.0 + scroll_delta * 0.0014 * sens).clamp(0.78, 1.28);
                camera.zoom = (camera.zoom * factor).clamp(0.35, 2.0);
                let after = camera.screen_to_world(rect, pointer);
                camera.pan += (after - before) * camera.zoom;
            }
        }
    }

    // Build lookup maps & precomputed station layouts
    let mut pending_by_actor: HashMap<Uuid, usize> = HashMap::new();
    for entry in telemetry.action_log {
        if entry.is_pending() {
            *pending_by_actor.entry(entry.actor).or_insert(0) += 1;
        }
    }
    let labs_snapshot: HashMap<Uuid, Lab> = labs.iter().map(|l| (l.id, l.clone())).collect();
    let labs_ref_map: HashMap<Uuid, &Lab> = labs_snapshot.iter().map(|(k, v)| (*k, v)).collect();
    let mut stations_by_lab: HashMap<Uuid, Vec<StationLayout>> = HashMap::new();
    let mut linked_dirs_by_lab: HashMap<Uuid, Vec<std::path::PathBuf>> = HashMap::new();
    let mut skills_by_lab: HashMap<Uuid, Vec<String>> = HashMap::new();
    for lab in labs.iter() {
        let lab_agents: Vec<&AgentConfig> = agents.iter().filter(|a| a.lab_id == lab.id).collect();
        let linked_dirs = collect_linked_dirs_for_lab(lab.id, &labs_ref_map, links);
        let active_skills = sim.active_skills_for_lab(lab.id, agents);
        stations_by_lab.insert(
            lab.id,
            compute_lab_stations(lab, &lab_agents, &linked_dirs, mcps, &active_skills),
        );
        linked_dirs_by_lab.insert(lab.id, linked_dirs);
        skills_by_lab.insert(lab.id, active_skills);
    }

    // 2. Draw Cross-Lab Conduits (under labs' headers, clearly visible between rooms)
    let conduits = derive_effective_conduits(labs, agents, links, workflows);
    for conduit in &conduits {
        if let (Some(from_lab), Some(to_lab)) = (
            labs_snapshot.get(&conduit.from_lab_id),
            labs_snapshot.get(&conduit.to_lab_id),
        ) {
            let in_flight = sim.packets.iter().any(|p| {
                (p.from_lab == conduit.from_lab_id && p.to_lab == conduit.to_lab_id)
                    || (p.from_lab == conduit.to_lab_id && p.to_lab == conduit.from_lab_id)
            });
            draw_conduit(
                &painter,
                rect,
                camera,
                from_lab,
                to_lab,
                conduit,
                sim.elapsed,
                in_flight,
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
        interaction.drag_raw_pos = None;
        interaction.resize_raw_rect = None;
    }

    let mut consumed_click = false;
    let mut hover_tooltip: Option<String> = None;
    let mut hovered_resize_cursor: Option<CursorIcon> = None;

    // Determine topmost lab under pointer in reverse paint order so overlapping labs
    // never let a covered lab steal clicks, drags, tooltips, or resize handles.
    let top_lab_under_pointer: Option<Uuid> = pointer_pos.and_then(|p| {
        labs.iter().rev().find_map(|lab| {
            let eff = effective_lab_size(lab);
            let lmin =
                camera.world_to_screen(rect, Pos2::new(lab.canvas_pos[0], lab.canvas_pos[1]));
            let lmax = camera.world_to_screen(
                rect,
                Pos2::new(lab.canvas_pos[0] + eff[0], lab.canvas_pos[1] + eff[1]),
            );
            Rect::from_min_max(lmin, lmax)
                .expand(4.0)
                .contains(p)
                .then_some(lab.id)
        })
    });

    for lab in labs.iter_mut() {
        let lab_pointer = if top_lab_under_pointer == Some(lab.id) {
            pointer_pos
        } else {
            None
        };
        let eff_size = effective_lab_size(lab);
        let lab_min = camera.world_to_screen(rect, Pos2::new(lab.canvas_pos[0], lab.canvas_pos[1]));
        let lab_max = camera.world_to_screen(
            rect,
            Pos2::new(
                lab.canvas_pos[0] + eff_size[0],
                lab.canvas_pos[1] + eff_size[1],
            ),
        );
        let lab_rect = Rect::from_min_max(lab_min, lab_max);
        let header_h = 34.0 * camera.zoom;
        let header_rect = Rect::from_min_max(lab_min, Pos2::new(lab_max.x, lab_min.y + header_h));
        let accent = theme::rgb(lab.accent_color);

        let lab_agents: Vec<&AgentConfig> = agents.iter().filter(|a| a.lab_id == lab.id).collect();
        let mut busy_count = 0usize;
        let mut any_running_tool = false;
        let mut longest_turn_secs: f32 = 0.0;
        let mut approval_agents: Vec<Uuid> = Vec::new();
        let mut error_agents: Vec<Uuid> = Vec::new();
        for a in &lab_agents {
            let st = statuses.get(&a.id);
            if let Some(st) = st {
                if st.is_busy() {
                    busy_count += 1;
                    if matches!(st, AgentStatus::RunningTool { .. }) {
                        any_running_tool = true;
                    }
                    if let Some(secs) = sim.turn_elapsed_secs(a.id) {
                        longest_turn_secs = longest_turn_secs.max(secs);
                    }
                }
                match st {
                    AgentStatus::NeedsApproval { .. } => approval_agents.push(a.id),
                    AgentStatus::Error(_) => error_agents.push(a.id),
                    _ => {}
                }
            }
        }

        // Lab outer drop shadow & room body
        let shadow_rect = lab_rect.translate(Vec2::new(0.0, 3.0 * camera.zoom));
        let radius = (5.0 * camera.zoom).clamp(2.0, 8.0) as u8;
        painter.rect_filled(
            shadow_rect,
            CornerRadius::same(radius),
            Color32::from_rgba_unmultiplied(0, 0, 0, 140),
        );
        painter.rect_filled(lab_rect, CornerRadius::same(radius), pal.bg_lab);
        // The Command Lab gets an accent frame so it reads as the control room.
        let frame_stroke = if lab.is_command() {
            Stroke::new(
                (1.6 * camera.zoom).clamp(1.0, 2.4),
                accent.linear_multiply(0.8),
            )
        } else {
            Stroke::new(1.0_f32, pal.border_subtle)
        };
        painter.rect_stroke(
            lab_rect,
            CornerRadius::same(radius),
            frame_stroke,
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
        let top_bar_x0 = lab_rect.min.x + 4.0;
        let top_bar_x1 = lab_rect.max.x - 4.0;
        let top_bar_y = lab_rect.min.y + 1.0;
        let top_bar_w = (top_bar_x1 - top_bar_x0).max(1.0);
        let top_stroke_w = (2.2 * camera.zoom).clamp(1.2, 3.0);
        painter.line_segment(
            [
                Pos2::new(top_bar_x0, top_bar_y),
                Pos2::new(top_bar_x1, top_bar_y),
            ],
            Stroke::new(top_stroke_w, accent.linear_multiply(0.85)),
        );
        // #2 Animated progress shimmer along the top accent bar while any agent is busy
        if busy_count > 0 && top_bar_w > 16.0 {
            let t = (sim.elapsed * 0.45) % 1.0;
            let seg_w = (top_bar_w * 0.28).clamp(10.0, top_bar_w);
            let sx0 = top_bar_x0 + t * (top_bar_w - seg_w);
            let pulse_col = if any_running_tool {
                pal.color_running
            } else {
                pal.color_thinking
            };
            painter.line_segment(
                [Pos2::new(sx0, top_bar_y), Pos2::new(sx0 + seg_w, top_bar_y)],
                Stroke::new(top_stroke_w, pulse_col),
            );
        }

        draw_corner_brackets(
            &painter,
            lab_rect,
            (7.0 * camera.zoom).clamp(4.0, 10.0),
            pal.border_strong,
        );

        // Header interactive control rects (take priority over top-edge resize & header drag)
        let mut header_control_rects: Vec<Rect> = Vec::new();
        let btn_h = 20.0 * camera.zoom;
        let btn_y = header_rect.center().y - btn_h * 0.5;
        let collapse_btn = Rect::from_min_size(
            Pos2::new(header_rect.min.x + 6.0 * camera.zoom, btn_y),
            Vec2::new(18.0 * camera.zoom, btn_h),
        );
        let edit_btn = Rect::from_min_size(
            Pos2::new(header_rect.max.x - 46.0 * camera.zoom, btn_y),
            Vec2::new(38.0 * camera.zoom, btn_h),
        );
        let add_btn = Rect::from_min_size(
            Pos2::new(edit_btn.min.x - 62.0 * camera.zoom, btn_y),
            Vec2::new(56.0 * camera.zoom, btn_h),
        );

        // #4 Collapse toggle button (▾ / ▸)
        if camera.zoom >= 0.45 {
            header_control_rects.push(collapse_btn);
            let glyph = if lab.collapsed { "▸" } else { "▾" };
            let col_hovered = lab_pointer
                .map(|p| collapse_btn.contains(p))
                .unwrap_or(false);
            if col_hovered {
                painter.rect_filled(
                    collapse_btn,
                    CornerRadius::same(3),
                    Color32::from_rgba_unmultiplied(
                        pal.accent_brand.r(),
                        pal.accent_brand.g(),
                        pal.accent_brand.b(),
                        32,
                    ),
                );
                hover_tooltip = Some(if lab.collapsed {
                    "Expand Lab room".to_string()
                } else {
                    "Collapse Lab room to compact card".to_string()
                });
            }
            painter.text(
                collapse_btn.center(),
                Align2::CENTER_CENTER,
                glyph,
                FontId::monospace((11.0 * camera.zoom).clamp(7.5, 14.0)),
                if col_hovered {
                    pal.text_primary
                } else {
                    pal.text_muted
                },
            );
            if response.clicked() && !consumed_click && col_hovered {
                actions.push(CanvasAction::ToggleLabCollapsed(lab.id));
                consumed_click = true;
            }
        }

        // Header right-side buttons & #3 Summary pills
        let mut right_used_x = header_rect.max.x - 8.0 * camera.zoom;
        if camera.zoom >= 0.55 {
            header_control_rects.push(add_btn);
            header_control_rects.push(edit_btn);
            draw_canvas_button(
                &painter,
                add_btn,
                "+ Agent",
                accent,
                lab_pointer,
                camera.zoom,
                &pal,
            );
            draw_canvas_button(
                &painter,
                edit_btn,
                "Edit",
                pal.text_muted,
                lab_pointer,
                camera.zoom,
                &pal,
            );

            if response.clicked() && !consumed_click {
                if let Some(p) = lab_pointer {
                    if add_btn.contains(p) && !lab.is_command() {
                        actions.push(CanvasAction::OpenAddAgent(lab.id));
                        consumed_click = true;
                    } else if edit_btn.contains(p) {
                        actions.push(CanvasAction::OpenEditLab(lab.id));
                        consumed_click = true;
                    }
                }
            }

            right_used_x = add_btn.min.x - 6.0 * camera.zoom;
            let min_pills_x = header_rect.min.x + (eff_size[0] * 0.42) * camera.zoom;
            let pill_h = 17.0 * camera.zoom;
            let pill_y = header_rect.center().y - pill_h * 0.5;

            // Command Lab badge
            if lab.is_command() {
                if let Some(prect) = draw_header_pill(
                    &painter,
                    right_used_x,
                    min_pills_x,
                    pill_y,
                    pill_h,
                    "COMMAND",
                    accent,
                    lab_pointer,
                    camera.zoom,
                ) {
                    right_used_x = prect.min.x - 5.0 * camera.zoom;
                }
            }

            // Priority 0: overseer actions waiting for approval (Command Lab)
            if lab.is_command() && telemetry.pending_approvals > 0 {
                let label = format!("{} to approve", telemetry.pending_approvals);
                if let Some(prect) = draw_header_pill(
                    &painter,
                    right_used_x,
                    min_pills_x,
                    pill_y,
                    pill_h,
                    &label,
                    pal.color_warn,
                    lab_pointer,
                    camera.zoom,
                ) {
                    header_control_rects.push(prect);
                    right_used_x = prect.min.x - 5.0 * camera.zoom;
                    if let (Some(p), Some(eo)) = (
                        lab_pointer,
                        lab_agents
                            .iter()
                            .find(|a| a.kind == crate::model::AgentKind::EnvOverseer),
                    ) {
                        if prect.contains(p) {
                            hover_tooltip =
                                Some("Overseer actions waiting for your approval".to_string());
                            if response.clicked() && !consumed_click {
                                actions.push(CanvasAction::OpenAgent(eo.id));
                                consumed_click = true;
                            }
                        }
                    }
                }
            }

            // Priority 1: NeedsApproval clickable badge
            if let Some(&first_blocked) = approval_agents.first() {
                let label = format!("{} approval", approval_agents.len());
                if let Some(prect) = draw_header_pill(
                    &painter,
                    right_used_x,
                    min_pills_x,
                    pill_y,
                    pill_h,
                    &label,
                    pal.color_warn,
                    lab_pointer,
                    camera.zoom,
                ) {
                    header_control_rects.push(prect);
                    right_used_x = prect.min.x - 5.0 * camera.zoom;
                    if let Some(p) = lab_pointer {
                        if prect.contains(p) {
                            hover_tooltip =
                                Some("Click to jump to agent waiting for approval".to_string());
                            if response.clicked() && !consumed_click {
                                actions.push(CanvasAction::OpenAgent(first_blocked));
                                consumed_click = true;
                            }
                        }
                    }
                }
            }

            // Priority 2: Active count + longest turn timer (#2 + #3)
            if busy_count > 0 {
                let label = if longest_turn_secs >= 1.0 {
                    format!(
                        "{}/{} · {}",
                        busy_count,
                        lab_agents.len(),
                        format_elapsed_mmss(longest_turn_secs)
                    )
                } else {
                    format!("{}/{} active", busy_count, lab_agents.len())
                };
                if let Some(prect) = draw_header_pill(
                    &painter,
                    right_used_x,
                    min_pills_x,
                    pill_y,
                    pill_h,
                    &label,
                    if any_running_tool {
                        pal.color_running
                    } else {
                        pal.color_thinking
                    },
                    lab_pointer,
                    camera.zoom,
                ) {
                    right_used_x = prect.min.x - 5.0 * camera.zoom;
                }
            }

            // Priority 3: Error clickable badge
            if let Some(&first_err) = error_agents.first() {
                let label = format!("{} err", error_agents.len());
                if let Some(prect) = draw_header_pill(
                    &painter,
                    right_used_x,
                    min_pills_x,
                    pill_y,
                    pill_h,
                    &label,
                    pal.color_error,
                    lab_pointer,
                    camera.zoom,
                ) {
                    header_control_rects.push(prect);
                    right_used_x = prect.min.x - 5.0 * camera.zoom;
                    if let Some(p) = lab_pointer {
                        if prect.contains(p) {
                            hover_tooltip = Some("Click to open agent with error".to_string());
                            if response.clicked() && !consumed_click {
                                actions.push(CanvasAction::OpenAgent(first_err));
                                consumed_click = true;
                            }
                        }
                    }
                }
            }
        }

        // Lab title, root folder path & #1 Live Git Status Badge (clipped before right controls)
        if camera.zoom >= 0.45 {
            let title_x = header_rect.min.x + 28.0 * camera.zoom;
            let title_clip = Rect::from_min_max(
                Pos2::new(title_x, header_rect.min.y),
                Pos2::new(
                    (right_used_x - 4.0 * camera.zoom).max(title_x + 10.0),
                    header_rect.max.y,
                ),
            );
            let title_painter = painter.with_clip_rect(title_clip);
            let show_sub = camera.zoom >= 0.55;
            let title_y = if show_sub {
                header_rect.center().y - 5.0 * camera.zoom
            } else {
                header_rect.center().y
            };
            title_painter.text(
                Pos2::new(title_x, title_y),
                Align2::LEFT_CENTER,
                &lab.name,
                FontId::proportional(typo.scaled_canvas(13.0, camera.zoom, 8.0, 17.0)),
                pal.text_primary,
            );
            if show_sub {
                let path_display = lab
                    .root_path
                    .file_name()
                    .map(|n| format!("~/{}", n.to_string_lossy()))
                    .unwrap_or_else(|| lab.root_path.display().to_string());
                let git_status = telemetry.git_statuses.and_then(|m| m.get(&lab.id));
                let sub_text = match git_status {
                    Some(gs) if gs.is_git_repo && !gs.branch.is_empty() => {
                        format!("{} · {}", path_display, gs.branch)
                    }
                    _ => path_display,
                };
                let sub_font = FontId::monospace(typo.scaled_canvas(9.5, camera.zoom, 7.0, 13.0));
                let sub_y = header_rect.center().y + 7.5 * camera.zoom;
                let sub_galley =
                    title_painter.layout_no_wrap(sub_text, sub_font.clone(), pal.text_muted);
                let sub_w = sub_galley.size().x;
                let sub_h = sub_galley.size().y;
                title_painter.galley(
                    Pos2::new(title_x, sub_y - sub_h * 0.5),
                    sub_galley,
                    pal.text_muted,
                );
                if let Some(gs) = git_status {
                    if gs.is_git_repo && gs.dirty_count > 0 {
                        title_painter.text(
                            Pos2::new(title_x + sub_w + 4.0 * camera.zoom, sub_y),
                            Align2::LEFT_CENTER,
                            format!("*{}", gs.dirty_count),
                            sub_font,
                            pal.color_warn,
                        );
                    }
                }
            }
        }

        let mut hovered_collapsed_chip = false;
        if lab.collapsed {
            // #4 Compact collapsed body: agent status chips on left, live ticker or telemetry on right
            let body_rect =
                Rect::from_min_max(Pos2::new(lab_rect.min.x, header_rect.max.y), lab_rect.max);
            let (clicked_agent, any_chip_hovered) = draw_collapsed_lab_body(
                &painter,
                body_rect,
                &lab_agents,
                statuses,
                sim,
                telemetry.usage_stats,
                telemetry.custom_presets,
                lab_pointer,
                response.clicked() && !consumed_click,
                camera.zoom,
                &pal,
                &mut hover_tooltip,
            );
            hovered_collapsed_chip = any_chip_hovered;
            if let Some(clicked_agent) = clicked_agent {
                actions.push(CanvasAction::OpenAgent(clicked_agent));
                consumed_click = true;
            }
        } else {
            // Expanded Lab room body
            let notes_offset = if lab.notes.trim().is_empty() {
                0.0
            } else {
                18.0
            };

            // #5 Quick-Peek Notes / Mission Banner
            if notes_offset > 0.0 && camera.zoom >= 0.55 {
                let notes_min = camera.world_to_screen(
                    rect,
                    Pos2::new(lab.canvas_pos[0] + 1.0, lab.canvas_pos[1] + 34.0),
                );
                let notes_max = camera.world_to_screen(
                    rect,
                    Pos2::new(
                        lab.canvas_pos[0] + lab.canvas_size[0] - 1.0,
                        lab.canvas_pos[1] + 52.0,
                    ),
                );
                let notes_rect = Rect::from_min_max(notes_min, notes_max);
                painter.rect_filled(notes_rect, CornerRadius::ZERO, pal.bg_pad);
                painter.line_segment(
                    [
                        Pos2::new(notes_rect.min.x, notes_rect.max.y),
                        Pos2::new(notes_rect.max.x, notes_rect.max.y),
                    ],
                    Stroke::new(1.0_f32, pal.border_subtle),
                );
                let first_line = lab
                    .notes
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("");
                let n_clip = notes_rect.shrink2(Vec2::new(10.0 * camera.zoom, 0.0));
                painter.with_clip_rect(n_clip).text(
                    Pos2::new(n_clip.min.x, notes_rect.center().y),
                    Align2::LEFT_CENTER,
                    first_line,
                    FontId::proportional(typo.scaled_canvas(9.5, camera.zoom, 7.0, 12.0)),
                    pal.text_secondary,
                );
                if let Some(p) = lab_pointer {
                    if notes_rect.contains(p) {
                        hover_tooltip = Some(lab.notes.trim().to_string());
                    }
                }
            }

            let stations = stations_by_lab
                .get(&lab.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);

            // Zone section labels
            if camera.zoom >= 0.55 {
                let z_font = FontId::monospace(typo.scaled_canvas(8.5, camera.zoom, 6.5, 11.0));
                painter.text(
                    camera.world_to_screen(
                        rect,
                        Pos2::new(
                            lab.canvas_pos[0] + 14.0,
                            lab.canvas_pos[1] + 50.0 + notes_offset,
                        ),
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
                            lab.canvas_pos[1] + 50.0 + notes_offset,
                        ),
                    ),
                    Align2::RIGHT_CENTER,
                    "MCPS & SERVICES",
                    z_font.clone(),
                    pal.text_muted.linear_multiply(0.85),
                );

                // #6 SKILLS bay sub-header above any Skill stations in the right column
                if let Some(first_skill) = stations
                    .iter()
                    .find(|s| matches!(s.kind, StationKind::Skill(_)))
                {
                    painter.text(
                        camera.world_to_screen(
                            rect,
                            Pos2::new(
                                lab.canvas_pos[0] + lab.canvas_size[0] - 14.0,
                                lab.canvas_pos[1] + first_skill.local_min[1] - 8.0,
                            ),
                        ),
                        Align2::RIGHT_CENTER,
                        "SKILLS",
                        z_font,
                        pal.color_handoff.linear_multiply(0.85),
                    );
                }
            }

            // Determine which stations are actively occupied by agents in this lab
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

            // Draw interior stations (with #7 Tool Call Heat / Afterglow)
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
                let heat = sim.station_heat_info(lab.id, &station.kind);

                draw_station(
                    &painter,
                    srect,
                    station,
                    is_active,
                    heat,
                    accent,
                    camera.zoom,
                    &pal,
                );

                if let Some(p) = lab_pointer {
                    if srect.contains(p) {
                        hover_tooltip = Some(station_tooltip(station));
                    }
                }
            }

            // Option B — Live Lab Activity Strip + #8 Session Telemetry
            if camera.zoom >= 0.48 {
                let strip_min = camera.world_to_screen(
                    rect,
                    Pos2::new(
                        lab.canvas_pos[0] + 14.0,
                        lab.canvas_pos[1] + lab.canvas_size[1] - 68.0,
                    ),
                );
                let strip_max = camera.world_to_screen(
                    rect,
                    Pos2::new(
                        lab.canvas_pos[0] + lab.canvas_size[0] - 14.0,
                        lab.canvas_pos[1] + lab.canvas_size[1] - 48.0,
                    ),
                );
                let strip_rect = Rect::from_min_max(strip_min, strip_max);
                draw_activity_strip(
                    &painter,
                    strip_rect,
                    &lab_agents,
                    sim,
                    telemetry.usage_stats,
                    camera.zoom,
                    &pal,
                );
            }

            // Live usage edges (agent -> stations it is using now or just used), plus a
            // faint ring guide. Drawn before the avatars so avatars sit on top.
            let lab_to_screen = |p: [f32; 2]| {
                camera.world_to_screen(
                    rect,
                    Pos2::new(lab.canvas_pos[0] + p[0], lab.canvas_pos[1] + p[1]),
                )
            };
            let (ring_mid, _) = ring_center(lab.canvas_size, notes_offset);
            if camera.zoom >= 0.55 {
                let mut radii: Vec<f32> = Vec::new();
                for a in lab_agents.iter() {
                    let Some(s) = sim.agents.get(&a.id) else {
                        continue;
                    };
                    let r = ((s.local_pos[0] - ring_mid[0]).powi(2)
                        + (s.local_pos[1] - ring_mid[1]).powi(2))
                    .sqrt();
                    if r > 1.0 && !radii.iter().any(|x| (x - r).abs() < 1.0) {
                        radii.push(r);
                    }
                }
                for r in radii {
                    painter.circle_stroke(
                        lab_to_screen(ring_mid),
                        r * camera.zoom,
                        Stroke::new(1.0_f32, pal.border_subtle.linear_multiply(0.45)),
                    );
                }
            }
            for agent in &lab_agents {
                let Some(sim_state) = sim.agents.get(&agent.id) else {
                    continue;
                };
                let edges = agent_live_edges(sim, agent.id, stations);
                if edges.is_empty() {
                    continue;
                }
                let from = lab_to_screen(sim_state.local_pos);
                let hovered =
                    lab_pointer.is_some_and(|p| p.distance(from) <= 16.0 * camera.zoom + 6.0);
                for edge in &edges {
                    draw_live_edge(
                        &painter,
                        from,
                        lab_to_screen(edge.anchor),
                        edge,
                        hovered,
                        camera.zoom,
                        sim.elapsed,
                        &pal,
                    );
                }
            }

            let sat_tooltip = crate::ui::sub_agents::draw_sub_agent_orbits(
                &painter,
                camera,
                rect,
                lab,
                &lab_agents,
                sim,
                &pal,
                lab_pointer,
            );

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

                // Watch lines: an auto-watching Lab Overseer to each busy worker
                if agent.kind == crate::model::AgentKind::LabOverseer
                    && lab.effective_auto_watch(telemetry.auto_watch_default)
                {
                    for worker in lab_agents.iter().filter(|w| !w.is_overseer()) {
                        let busy = statuses.get(&worker.id).is_some_and(|s| s.is_busy());
                        let Some(ws) = sim.agents.get(&worker.id) else {
                            continue;
                        };
                        if !busy {
                            continue;
                        }
                        let wp = camera.world_to_screen(
                            rect,
                            Pos2::new(
                                lab.canvas_pos[0] + ws.local_pos[0],
                                lab.canvas_pos[1] + ws.local_pos[1],
                            ),
                        );
                        let col = theme::link_color(LinkKind::Overseer);
                        draw_dashed_line(
                            &painter,
                            center,
                            wp,
                            Stroke::new(
                                (1.0 * camera.zoom).clamp(0.6, 1.4),
                                col.linear_multiply(0.35),
                            ),
                            3.0 * camera.zoom,
                            5.0 * camera.zoom,
                            sim.elapsed * 8.0,
                        );
                    }
                }

                let radius_px = 16.0 * camera.zoom;
                let is_open = open_agent_windows.contains(&agent.id);
                let is_hovered = lab_pointer
                    .map(|p| p.distance(center) <= radius_px + 6.0)
                    .unwrap_or(false);
                let pending_actions = if agent.is_overseer() {
                    pending_by_actor.get(&agent.id).copied().unwrap_or(0)
                } else {
                    0
                };
                let attention = status.attention(pending_actions);

                draw_agent_avatar(
                    &painter,
                    center,
                    radius_px,
                    agent,
                    &status,
                    attention,
                    pulse,
                    is_open,
                    is_hovered,
                    camera.zoom,
                    &pal,
                );

                if is_hovered {
                    let trait_label = format_agent_trait_summary(agent, telemetry.custom_presets);
                    let status_line = match (&status, attention) {
                        (AgentStatus::NeedsApproval { reason, .. }, _) if !reason.is_empty() => {
                            format!(
                                "Needs Approval: {}",
                                crate::runtime::protocol::truncate_str(reason, 80)
                            )
                        }
                        (AgentStatus::Error(err), _) if !err.is_empty() => {
                            format!("Error: {}", crate::runtime::protocol::truncate_str(err, 80))
                        }
                        (_, Some(AgentAttention::PendingActions(n))) => {
                            format!("Idle — {n} to approve")
                        }
                        _ => status.short_text(),
                    };
                    hover_tooltip = Some(format!(
                        "{} ({}) — {}\nStatus: {}\nClick to open Inspector & Chat",
                        agent.name,
                        agent.provider.short_badge(),
                        trait_label,
                        status_line
                    ));
                    if response.clicked() && !consumed_click {
                        actions.push(CanvasAction::OpenAgent(agent.id));
                        consumed_click = true;
                    }
                }
            }
            if hover_tooltip.is_none() {
                hover_tooltip = sat_tooltip;
            }
        }

        // 8-way resize hit-testing (header controls & collapsed agent chips take priority)
        let on_interactive_control = hovered_collapsed_chip
            || lab_pointer
                .map(|p| header_control_rects.iter().any(|r| r.contains(p)))
                .unwrap_or(false);
        let hovered_edge = if on_interactive_control {
            None
        } else {
            lab_pointer.and_then(|p| hit_test_resize_edge(lab_rect, p, lab.collapsed))
        };

        let active_edge = match interaction.resizing_lab {
            Some((id, edge)) if id == lab.id => Some(edge),
            _ => hovered_edge,
        };
        if let Some(edge) = active_edge {
            draw_resize_highlight(
                &painter,
                lab_rect,
                edge,
                pal.accent_brand.linear_multiply(0.85),
                camera.zoom,
            );
            if hovered_edge.is_some() {
                hovered_resize_cursor = Some(resize_cursor_icon(edge));
            }
        }

        // Double-click any resize edge/corner on an expanded lab to Auto-Fit
        if response.double_clicked() && !consumed_click && !lab.collapsed && hovered_edge.is_some()
        {
            let linked_dirs = linked_dirs_by_lab
                .get(&lab.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let active_skills = skills_by_lab
                .get(&lab.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            lab.canvas_size =
                compute_lab_auto_fit_size(lab, &lab_agents, linked_dirs, mcps, active_skills);
            interaction.resizing_lab = None;
            interaction.resize_raw_rect = None;
            actions.push(CanvasAction::LabMovedOrResized(lab.id));
            consumed_click = true;
        }

        // Start dragging or 8-way resizing Lab
        if primary_pressed && !consumed_click {
            if let Some(p) = lab_pointer {
                if let Some(edge) = hovered_edge {
                    interaction.resizing_lab = Some((lab.id, edge));
                    interaction.resize_raw_rect = Some((lab.canvas_pos, lab.canvas_size));
                    consumed_click = true;
                } else if header_rect.contains(p) && !on_interactive_control {
                    interaction.dragging_lab = Some(lab.id);
                    interaction.drag_raw_pos = Some(lab.canvas_pos);
                    consumed_click = true;
                }
            }
        }
    }

    // Set OS resize cursor when hovering or actively resizing a Lab edge/corner
    if let Some((_, edge)) = interaction.resizing_lab {
        ui.ctx().set_cursor_icon(resize_cursor_icon(edge));
    } else if let Some(icon) = hovered_resize_cursor {
        ui.ctx().set_cursor_icon(icon);
    }

    // Apply Lab drag / 8-way resize (with optional Shift-drag 32px grid snap) or Canvas pan
    let shift_held = ui.input(|i| i.modifiers.shift);
    if primary_down {
        if let Some(drag_id) = interaction.dragging_lab {
            if let Some(lab) = labs.iter_mut().find(|l| l.id == drag_id) {
                let raw = interaction.drag_raw_pos.get_or_insert(lab.canvas_pos);
                raw[0] += drag_delta.x / camera.zoom;
                raw[1] += drag_delta.y / camera.zoom;
                if shift_held {
                    lab.canvas_pos = [snap_grid(raw[0]), snap_grid(raw[1])];
                } else {
                    lab.canvas_pos = *raw;
                }
            }
        } else if let Some((res_id, edge)) = interaction.resizing_lab {
            if let Some(lab) = labs.iter_mut().find(|l| l.id == res_id) {
                // The agent ring and center overseer must fit between the side columns
                // and the bottom bay, so the floor grows with the Lab's worker count.
                let lab_agents: Vec<&AgentConfig> =
                    agents.iter().filter(|a| a.lab_id == lab.id).collect();
                let notes_offset = if lab.notes.trim().is_empty() {
                    0.0
                } else {
                    18.0
                };
                let ring_min = ring_min_lab_size(ring_agent_count(lab, &lab_agents), notes_offset);
                let min_w = ring_min[0].max(380.0);
                let min_h = ring_min[1].max(290.0);
                let (raw_pos, raw_size) = interaction
                    .resize_raw_rect
                    .get_or_insert((lab.canvas_pos, lab.canvas_size));
                let dx = drag_delta.x / camera.zoom;
                let dy = drag_delta.y / camera.zoom;

                match edge {
                    ResizeEdge::E => {
                        raw_size[0] = (raw_size[0] + dx).max(min_w);
                    }
                    ResizeEdge::S => {
                        raw_size[1] = (raw_size[1] + dy).max(min_h);
                    }
                    ResizeEdge::Se => {
                        raw_size[0] = (raw_size[0] + dx).max(min_w);
                        raw_size[1] = (raw_size[1] + dy).max(min_h);
                    }
                    ResizeEdge::W => {
                        let right = raw_pos[0] + raw_size[0];
                        let new_x = (raw_pos[0] + dx).min(right - min_w);
                        raw_pos[0] = new_x;
                        raw_size[0] = right - new_x;
                    }
                    ResizeEdge::N => {
                        let bottom = raw_pos[1] + raw_size[1];
                        let new_y = (raw_pos[1] + dy).min(bottom - min_h);
                        raw_pos[1] = new_y;
                        raw_size[1] = bottom - new_y;
                    }
                    ResizeEdge::Nw => {
                        let right = raw_pos[0] + raw_size[0];
                        let new_x = (raw_pos[0] + dx).min(right - min_w);
                        raw_pos[0] = new_x;
                        raw_size[0] = right - new_x;

                        let bottom = raw_pos[1] + raw_size[1];
                        let new_y = (raw_pos[1] + dy).min(bottom - min_h);
                        raw_pos[1] = new_y;
                        raw_size[1] = bottom - new_y;
                    }
                    ResizeEdge::Ne => {
                        raw_size[0] = (raw_size[0] + dx).max(min_w);

                        let bottom = raw_pos[1] + raw_size[1];
                        let new_y = (raw_pos[1] + dy).min(bottom - min_h);
                        raw_pos[1] = new_y;
                        raw_size[1] = bottom - new_y;
                    }
                    ResizeEdge::Sw => {
                        let right = raw_pos[0] + raw_size[0];
                        let new_x = (raw_pos[0] + dx).min(right - min_w);
                        raw_pos[0] = new_x;
                        raw_size[0] = right - new_x;

                        raw_size[1] = (raw_size[1] + dy).max(min_h);
                    }
                }

                if shift_held {
                    let mut pos = *raw_pos;
                    let mut size = *raw_size;
                    match edge {
                        ResizeEdge::E => {
                            size[0] = snap_grid(size[0]).max(min_w);
                        }
                        ResizeEdge::S => {
                            size[1] = snap_grid(size[1]).max(min_h);
                        }
                        ResizeEdge::Se => {
                            size[0] = snap_grid(size[0]).max(min_w);
                            size[1] = snap_grid(size[1]).max(min_h);
                        }
                        ResizeEdge::W => {
                            let right = raw_pos[0] + raw_size[0];
                            pos[0] = snap_grid(raw_pos[0]).min(right - min_w);
                            size[0] = (right - pos[0]).max(min_w);
                        }
                        ResizeEdge::N => {
                            let bottom = raw_pos[1] + raw_size[1];
                            pos[1] = snap_grid(raw_pos[1]).min(bottom - min_h);
                            size[1] = (bottom - pos[1]).max(min_h);
                        }
                        ResizeEdge::Nw => {
                            let right = raw_pos[0] + raw_size[0];
                            pos[0] = snap_grid(raw_pos[0]).min(right - min_w);
                            size[0] = (right - pos[0]).max(min_w);
                            let bottom = raw_pos[1] + raw_size[1];
                            pos[1] = snap_grid(raw_pos[1]).min(bottom - min_h);
                            size[1] = (bottom - pos[1]).max(min_h);
                        }
                        ResizeEdge::Ne => {
                            size[0] = snap_grid(size[0]).max(min_w);
                            let bottom = raw_pos[1] + raw_size[1];
                            pos[1] = snap_grid(raw_pos[1]).min(bottom - min_h);
                            size[1] = (bottom - pos[1]).max(min_h);
                        }
                        ResizeEdge::Sw => {
                            let right = raw_pos[0] + raw_size[0];
                            pos[0] = snap_grid(raw_pos[0]).min(right - min_w);
                            size[0] = (right - pos[0]).max(min_w);
                            size[1] = snap_grid(size[1]).max(min_h);
                        }
                    }
                    lab.canvas_pos = pos;
                    lab.canvas_size = size;
                } else {
                    lab.canvas_pos = *raw_pos;
                    lab.canvas_size = *raw_size;
                }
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
        interaction.drag_raw_pos = None;
        interaction.resize_raw_rect = None;
        if let Some(id) = interaction.dragging_lab.take() {
            actions.push(CanvasAction::LabMovedOrResized(id));
        }
        if let Some((id, _)) = interaction.resizing_lab.take() {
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
                let (a_pos, b_pos) = if from_lab.collapsed {
                    (
                        [from_lab.canvas_size[0] * 0.25, 56.0],
                        [from_lab.canvas_size[0] * 0.75, 56.0],
                    )
                } else {
                    (
                        sim.agents
                            .get(&pkt.from_agent)
                            .map(|s| s.local_pos)
                            .unwrap_or([120.0, 120.0]),
                        sim.agents
                            .get(&pkt.to_agent)
                            .map(|s| s.local_pos)
                            .unwrap_or([260.0, 180.0]),
                    )
                };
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
                let arc_lift = if from_lab.collapsed { 18.0 } else { 35.0 };
                let mid = Pos2::new(
                    (s0.x + s3.x) * 0.5,
                    (s0.y + s3.y) * 0.5 - arc_lift * camera.zoom,
                );
                (s0, mid, mid, s3)
            } else {
                conduit_bezier_points(rect, camera, from_lab, to_lab)
            };

            let pos = eval_cubic(p0, p1, p2, p3, pkt.progress);
            let pkt_col = if from_lab.is_command() || to_lab.is_command() {
                theme::link_color(LinkKind::Overseer)
            } else {
                pal.color_handoff
            };
            painter.circle_filled(
                pos,
                9.5 * camera.zoom,
                Color32::from_rgba_unmultiplied(pkt_col.r(), pkt_col.g(), pkt_col.b(), 65),
            );
            painter.circle_filled(pos, 4.8 * camera.zoom, pkt_col);
            painter.circle_filled(pos, 2.2 * camera.zoom, pal.text_primary);
            painter.text(
                Pos2::new(pos.x, pos.y - 14.0 * camera.zoom),
                Align2::CENTER_BOTTOM,
                &pkt.label,
                FontId::proportional(typo.scaled_canvas(10.0, camera.zoom, 8.0, 13.0)),
                pkt_col,
            );
        }
    }

    // 5. Minimap overlay in bottom-right corner
    if settings.show_minimap {
        draw_minimap(
            ui, &painter, rect, camera, labs, agents, statuses, &conduits, &pal,
        );
    }

    // 6. Floating canvas legend & zoom badge in bottom-left
    if settings.show_canvas_hud {
        let user_conduits = conduits
            .iter()
            .filter(|c| c.kind != LinkKind::Overseer)
            .count();
        draw_canvas_hud(&painter, rect, camera, labs.len(), user_conduits, &pal);
    }

    // Hover tooltip
    if let Some(tip) = hover_tooltip {
        egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), egui::Id::new("canvas_tip"), |ui| {
            // Every canvas tooltip shares one Area id, and an Area keeps the width
            // of the previous frame. Without an explicit width, a long tip shown
            // after a short one wraps into a one-word-per-line column. Size it to
            // the text's natural width, capped so long notes still wrap sensibly.
            const MAX_TIP_WIDTH: f32 = 420.0;
            let font_id = egui::TextStyle::Body.resolve(ui.style());
            let natural_width = ui.fonts(|f| {
                f.layout_no_wrap(tip.clone(), font_id, egui::Color32::PLACEHOLDER)
                    .size()
                    .x
            });
            ui.set_width(natural_width.ceil().min(MAX_TIP_WIDTH));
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
    if let (StationKind::Skill(x), StationKind::Skill(y)) = (a, b) {
        return x.eq_ignore_ascii_case(y);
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
        StationKind::Skill(name) => format!("Active Skill: {}\nInvoked by agent in this Lab", name),
        StationKind::ToolCode => "Code & File Editing Workbench".to_string(),
        StationKind::ToolTerminal => "Terminal / Shell Command Workbench".to_string(),
        StationKind::ToolWeb => "Web Search & Network Workbench".to_string(),
        StationKind::ToolBrowser => "Live Browser (Chrome CDP)".to_string(),
        StationKind::ToolGit => "Git / Version Control Bay".to_string(),
        // Kept for stored tool calls; these are no longer laid out in a Lab.
        StationKind::ThinkingDesk | StationKind::IdleLounge | StationKind::Command => {
            st.kind.short_label()
        }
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

#[allow(clippy::too_many_arguments)]
fn draw_station(
    painter: &egui::Painter,
    rect: Rect,
    station: &StationLayout,
    is_active: bool,
    heat: Option<(u32, f32)>,
    lab_accent: Color32,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let is_skill = matches!(station.kind, StationKind::Skill(_));
    let glow_col = if is_skill {
        pal.color_handoff
    } else {
        pal.color_running
    };
    let glow = heat.map(|(_, g)| g).unwrap_or(0.0);
    let hits = heat.map(|(h, _)| h).unwrap_or(0);

    let fill = if is_active {
        Color32::from_rgba_unmultiplied(glow_col.r(), glow_col.g(), glow_col.b(), 28)
    } else {
        pal.bg_station
    };
    let border = if is_active {
        Stroke::new(1.4_f32, glow_col)
    } else if glow > 0.02 {
        Stroke::new(
            1.0_f32,
            theme::blend(pal.border_subtle, glow_col, glow * 0.65),
        )
    } else if is_skill {
        Stroke::new(1.0_f32, pal.color_handoff.linear_multiply(0.55))
    } else if matches!(station.kind, StationKind::Folder(_)) && station.sublabel == "root" {
        Stroke::new(1.0_f32, lab_accent.linear_multiply(0.65))
    } else {
        Stroke::new(1.0_f32, pal.border_subtle)
    };

    let rad = (3.5 * zoom).clamp(2.0, 5.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(rad), fill);
    if !is_active && glow > 0.02 {
        let alpha = (glow * 24.0).clamp(0.0, 24.0) as u8;
        painter.rect_filled(
            rect,
            CornerRadius::same(rad),
            Color32::from_rgba_unmultiplied(glow_col.r(), glow_col.g(), glow_col.b(), alpha),
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(rad),
        border,
        egui::StrokeKind::Inside,
    );

    if zoom < 0.48 {
        return;
    }

    let typo = theme::typography();
    let font = FontId::monospace(typo.scaled_canvas(9.5, zoom, 7.0, 12.0));
    let small_font = FontId::monospace(typo.scaled_canvas(8.0, zoom, 6.0, 10.0));
    let show_hits = hits > 0 && zoom >= 0.6;
    let hits_text = if show_hits {
        Some(format!("· {}", hits))
    } else {
        None
    };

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
            let mut label_right = rect.max.x - 4.0 * zoom;
            if let Some(ref ht) = hits_text {
                let hg = painter.layout_no_wrap(
                    ht.clone(),
                    small_font.clone(),
                    glow_col.linear_multiply(0.85),
                );
                let hx = rect.max.x - 5.0 * zoom - hg.size().x;
                let hy = rect.center().y - hg.size().y * 0.5;
                painter.galley(Pos2::new(hx, hy), hg, glow_col.linear_multiply(0.85));
                label_right = (hx - 3.0 * zoom).max(rect.min.x + 19.0 * zoom);
            }
            let label = crate::runtime::protocol::truncate_str(&station.label, 14);
            let clip = Rect::from_min_max(
                Pos2::new(rect.min.x + 19.0 * zoom, rect.min.y),
                Pos2::new(label_right, rect.max.y),
            );
            painter.with_clip_rect(clip).text(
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
            let mut label_right = rect.max.x - 4.0 * zoom;
            if let Some(ref ht) = hits_text {
                let hg = painter.layout_no_wrap(
                    ht.clone(),
                    small_font.clone(),
                    glow_col.linear_multiply(0.85),
                );
                let hx = rect.max.x - 5.0 * zoom - hg.size().x;
                let hy = rect.center().y - hg.size().y * 0.5;
                painter.galley(Pos2::new(hx, hy), hg, glow_col.linear_multiply(0.85));
                label_right = (hx - 3.0 * zoom).max(rect.min.x + 17.0 * zoom);
            }
            let label = crate::runtime::protocol::truncate_str(&station.label, 14);
            let clip = Rect::from_min_max(
                Pos2::new(rect.min.x + 17.0 * zoom, rect.min.y),
                Pos2::new(label_right, rect.max.y),
            );
            painter.with_clip_rect(clip).text(
                Pos2::new(rect.min.x + 17.0 * zoom, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                pal.text_primary,
            );
        }
        StationKind::Skill(_) => {
            painter.text(
                Pos2::new(rect.min.x + 8.0 * zoom, rect.center().y),
                Align2::LEFT_CENTER,
                "✦",
                font.clone(),
                pal.color_handoff,
            );
            let mut label_right = rect.max.x - 4.0 * zoom;
            if let Some(ref ht) = hits_text {
                let hg = painter.layout_no_wrap(
                    ht.clone(),
                    small_font.clone(),
                    pal.color_handoff.linear_multiply(0.85),
                );
                let hx = rect.max.x - 5.0 * zoom - hg.size().x;
                let hy = rect.center().y - hg.size().y * 0.5;
                painter.galley(
                    Pos2::new(hx, hy),
                    hg,
                    pal.color_handoff.linear_multiply(0.85),
                );
                label_right = (hx - 3.0 * zoom).max(rect.min.x + 19.0 * zoom);
            }
            let label = crate::runtime::protocol::truncate_str(&station.label, 14);
            let clip = Rect::from_min_max(
                Pos2::new(rect.min.x + 19.0 * zoom, rect.min.y),
                Pos2::new(label_right, rect.max.y),
            );
            painter.with_clip_rect(clip).text(
                Pos2::new(rect.min.x + 19.0 * zoom, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                if is_active {
                    pal.color_handoff
                } else {
                    pal.text_primary
                },
            );
        }
        _ => {
            // Tool workbenches
            let title_text = if let Some(ref ht) = hits_text {
                format!("{} {}", station.label, ht)
            } else {
                station.label.clone()
            };
            let tp = painter.with_clip_rect(rect.shrink2(Vec2::new(3.0 * zoom, 0.0)));
            tp.text(
                Pos2::new(rect.center().x, rect.center().y - 4.0 * zoom),
                Align2::CENTER_CENTER,
                title_text,
                font,
                if is_active {
                    pal.color_running
                } else {
                    pal.text_primary
                },
            );
            tp.text(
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
    attention: Option<AgentAttention>,
    pulse: f32,
    is_open: bool,
    is_hovered: bool,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let status_col = theme::status_color(status);
    let body_col = theme::rgb(agent.avatar_color);

    // Animated outer halo when busy / needs approval / selected
    if status.is_busy() || attention.is_some() {
        let halo_col = if attention.is_some() {
            pal.color_error
        } else {
            status_col
        };
        let wave = (pulse.sin() * 0.5 + 0.5) * 6.0 * zoom;
        let alpha = (68.0 - wave * 4.5).clamp(16.0, 82.0) as u8;
        painter.circle_filled(
            center,
            radius + 4.0 * zoom + wave,
            Color32::from_rgba_unmultiplied(halo_col.r(), halo_col.g(), halo_col.b(), alpha),
        );
    }

    if is_open || is_hovered {
        painter.circle_stroke(
            center,
            radius + 4.5 * zoom,
            Stroke::new(1.5_f32, pal.text_primary.linear_multiply(0.85)),
        );
    }

    let image_tex = agent
        .avatar_image
        .as_ref()
        .and_then(|img| avatar_editor::avatar_texture(painter.ctx(), img));

    // Avatar geometric body
    let stroke = Stroke::new((2.2 * zoom).clamp(1.2, 3.0), status_col);
    if let Some(tex) = image_tex.as_ref() {
        avatar_editor::paint_circular_avatar_image(painter, center, radius, tex);
        painter.circle_stroke(center, radius, stroke);
    } else {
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
                        let a =
                            (i as f32) * std::f32::consts::TAU / 6.0 - std::f32::consts::FRAC_PI_6;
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
    }

    // Overseer marker: amber ring and a small crown above the head
    if agent.is_overseer() {
        let col = theme::rgb(crate::model::COMMAND_LAB_ACCENT);
        painter.circle_stroke(
            center,
            radius + 2.6 * zoom,
            Stroke::new((1.4 * zoom).clamp(0.8, 2.0), col),
        );
        let top = center.y - radius * 1.18;
        let half = radius * 0.5;
        let h = radius * 0.42;
        let crown = vec![
            Pos2::new(center.x - half, top),
            Pos2::new(center.x - half * 0.55, top - h),
            Pos2::new(center.x - half * 0.2, top - h * 0.45),
            Pos2::new(center.x, top - h * 1.1),
            Pos2::new(center.x + half * 0.2, top - h * 0.45),
            Pos2::new(center.x + half * 0.55, top - h),
            Pos2::new(center.x + half, top),
        ];
        // Not convex, so draw only the outline.
        painter.add(egui::Shape::closed_line(
            crown,
            Stroke::new((1.4 * zoom).clamp(0.8, 2.0), col),
        ));
    }

    // Minimalist expressive eyes inside avatar
    if image_tex.is_none() {
        let eye_col = avatar_editor::avatar_eye_color(agent.avatar_color, pal);
        let eye_y = center.y - radius * 0.12;
        let eye_dx = radius * 0.28;
        let eye_r = (2.1 * zoom).clamp(1.2, 3.2);
        painter.circle_filled(Pos2::new(center.x - eye_dx, eye_y), eye_r, eye_col);
        painter.circle_filled(Pos2::new(center.x + eye_dx, eye_y), eye_r, eye_col);
    }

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
            FontId::proportional(theme::typography().scaled_canvas(11.0, zoom, 8.0, 14.0)),
            pal.text_primary,
        );
    }

    // Floating activity pill above avatar when active or alerting
    if let Some(attn) = attention {
        let label = crate::runtime::protocol::truncate_str(&attn.pill_label(), 22);
        let font_size = if zoom < 0.55 {
            theme::typography().scaled_canvas(8.8, zoom, 6.0, 11.5)
        } else {
            theme::typography().scaled_canvas(8.8, zoom, 7.0, 11.5)
        };
        let (pill_w, pill_h) = if zoom < 0.55 {
            let h = (16.0 * zoom).max(font_size + 5.0);
            let w = ((label.len() as f32) * (font_size * 0.64) + 10.0).max(36.0);
            (w, h)
        } else {
            let w = (((label.len() as f32) * 5.8 + 14.0) * zoom).max(46.0 * zoom);
            (w, 16.0 * zoom)
        };
        let y_offset = (13.0 * zoom).max(pill_h * 0.5 + 4.0);
        let pill_rect = Rect::from_center_size(
            Pos2::new(center.x, center.y - radius - y_offset),
            Vec2::new(pill_w, pill_h),
        );
        let fill = Color32::from_rgba_unmultiplied(
            ((pal.bg_panel.r() as u16 * 3 + pal.color_error.r() as u16) / 4) as u8,
            ((pal.bg_panel.g() as u16 * 3 + pal.color_error.g() as u16) / 4) as u8,
            ((pal.bg_panel.b() as u16 * 3 + pal.color_error.b() as u16) / 4) as u8,
            242,
        );
        painter.rect_filled(pill_rect, CornerRadius::same(4), fill);
        painter.rect_stroke(
            pill_rect,
            CornerRadius::same(4),
            Stroke::new(1.5_f32, pal.color_error),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pill_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(font_size),
            pal.color_error,
        );
    } else if zoom >= 0.55 && !matches!(status, AgentStatus::Idle) {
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
            FontId::monospace(theme::typography().scaled_canvas(8.8, zoom, 7.0, 11.5)),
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
    let from_eff = effective_lab_size(from_lab);
    let to_eff = effective_lab_size(to_lab);
    let from_center = Pos2::new(
        from_lab.canvas_pos[0] + from_eff[0] * 0.5,
        from_lab.canvas_pos[1] + from_eff[1] * 0.5,
    );
    let to_center = Pos2::new(
        to_lab.canvas_pos[0] + to_eff[0] * 0.5,
        to_lab.canvas_pos[1] + to_eff[1] * 0.5,
    );

    let dx = to_center.x - from_center.x;
    let dy = to_center.y - from_center.y;

    let (w0, dir0, w3, dir3) = if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            (
                Pos2::new(from_lab.canvas_pos[0] + from_eff[0], from_center.y),
                Vec2::new(1.0, 0.0),
                Pos2::new(to_lab.canvas_pos[0], to_center.y),
                Vec2::new(-1.0, 0.0),
            )
        } else {
            (
                Pos2::new(from_lab.canvas_pos[0], from_center.y),
                Vec2::new(-1.0, 0.0),
                Pos2::new(to_lab.canvas_pos[0] + to_eff[0], to_center.y),
                Vec2::new(1.0, 0.0),
            )
        }
    } else if dy >= 0.0 {
        (
            Pos2::new(from_center.x, from_lab.canvas_pos[1] + from_eff[1]),
            Vec2::new(0.0, 1.0),
            Pos2::new(to_center.x, to_lab.canvas_pos[1]),
            Vec2::new(0.0, -1.0),
        )
    } else {
        (
            Pos2::new(from_center.x, from_lab.canvas_pos[1]),
            Vec2::new(0.0, -1.0),
            Pos2::new(to_center.x, to_lab.canvas_pos[1] + to_eff[1]),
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

#[allow(clippy::too_many_arguments)]
fn draw_conduit(
    painter: &egui::Painter,
    rect: Rect,
    camera: &CanvasCamera,
    from_lab: &Lab,
    to_lab: &Lab,
    conduit: &crate::sim::EffectiveConduit,
    elapsed: f32,
    in_flight: bool,
) {
    let (p0, p1, p2, p3) = conduit_bezier_points(rect, camera, from_lab, to_lab);
    let base_color = theme::link_color(conduit.kind);
    // Overseer conduits stay faint until a task or report travels on them.
    let is_overseer = conduit.kind == LinkKind::Overseer;
    let color = if is_overseer && !in_flight {
        base_color.linear_multiply(0.35)
    } else if is_overseer {
        let pulse = 0.75 + 0.25 * (elapsed * 6.0).sin();
        base_color.linear_multiply(pulse)
    } else {
        base_color
    };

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

    // Midpoint label badge (Overseer conduits only while busy, to keep the canvas calm)
    if camera.zoom >= 0.55 && (!is_overseer || in_flight) {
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

/// Flattened gentle cubic bezier from `from` to `to`, bowed sideways by a
/// fixed fraction of the chord so edges to stacked stations don't overlap.
fn live_edge_path(from: Pos2, to: Pos2) -> Vec<Pos2> {
    let chord = to - from;
    let bow = chord.rot90() * 0.12;
    let bezier = egui::epaint::CubicBezierShape::from_points_stroke(
        [
            from,
            from + chord * 0.33 + bow,
            from + chord * 0.67 + bow,
            to,
        ],
        false,
        Color32::TRANSPARENT,
        Stroke::NONE,
    );
    bezier.flatten(Some(0.5))
}

/// One agent -> station usage line. Active: animated dashes. Recently used: thin solid line
/// fading with `edge.glow`. Skills use the handoff colour, everything else the running colour.
#[allow(clippy::too_many_arguments)]
fn draw_live_edge(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    edge: &crate::sim::world::LiveEdge,
    hovered: bool,
    zoom: f32,
    elapsed: f32,
    pal: &theme::ThemePalette,
) {
    let base = if matches!(edge.kind, StationKind::Skill(_)) {
        pal.color_handoff
    } else {
        pal.color_running
    };
    let boost = if hovered { 1.6 } else { 1.0 };
    let path = live_edge_path(from, to);
    if edge.active {
        let width = 1.6 * zoom * boost;
        let dash = 6.0 * zoom;
        let gap = 4.0 * zoom;
        let col = if hovered {
            base
        } else {
            base.linear_multiply(0.85)
        };
        // Shift the dash pattern by trimming a moving prefix off the path.
        let shift = (elapsed * 26.0) % (dash + gap);
        let mut shapes = egui::Shape::dashed_line_with_offset(
            &path,
            Stroke::new(width, col),
            &[dash],
            &[gap],
            dash + gap - shift,
        );
        painter.extend(shapes.drain(..));
    } else {
        let alpha = (edge.glow * if hovered { 0.9 } else { 0.55 }).clamp(0.0, 1.0);
        painter.line(
            path,
            Stroke::new(1.0 * zoom * boost, base.linear_multiply(alpha)),
        );
    }
}

pub(crate) fn draw_dashed_line(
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
        let eff = effective_lab_size(lab);
        min_x = min_x.min(lab.canvas_pos[0]);
        min_y = min_y.min(lab.canvas_pos[1]);
        max_x = max_x.max(lab.canvas_pos[0] + eff[0]);
        max_y = max_y.max(lab.canvas_pos[1] + eff[1]);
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
            let a_eff = effective_lab_size(a);
            let b_eff = effective_lab_size(b);
            let p1 = to_mm(
                a.canvas_pos[0] + a_eff[0] * 0.5,
                a.canvas_pos[1] + a_eff[1] * 0.5,
            );
            let p2 = to_mm(
                b.canvas_pos[0] + b_eff[0] * 0.5,
                b.canvas_pos[1] + b_eff[1] * 0.5,
            );
            painter.line_segment([p1, p2], Stroke::new(1.0_f32, theme::link_color(c.kind)));
        }
    }

    // Draw labs & active agent dots
    for lab in labs {
        let eff = effective_lab_size(lab);
        let p0 = to_mm(lab.canvas_pos[0], lab.canvas_pos[1]);
        let p1 = to_mm(lab.canvas_pos[0] + eff[0], lab.canvas_pos[1] + eff[1]);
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
        "Zoom: {:.0}%  ·  {} Labs  ·  {} Links  ·  Drag edges to resize (Shift=snap, 2×click=auto-fit)  ·  Click avatar to chat",
        camera.zoom * 100.0,
        lab_count,
        conduit_count
    );
    let hud_size = theme::typography().scaled_mono(10.5);
    let galley = painter.layout_no_wrap(text, FontId::monospace(hud_size), pal.text_muted);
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

fn draw_resize_highlight(
    painter: &egui::Painter,
    rect: Rect,
    edge: ResizeEdge,
    color: Color32,
    zoom: f32,
) {
    let stroke = Stroke::new(2.0_f32, color);
    let arm = (10.0 * zoom).clamp(6.0, 14.0);
    match edge {
        ResizeEdge::N => {
            painter.line_segment([rect.left_top(), rect.right_top()], stroke);
        }
        ResizeEdge::S => {
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], stroke);
        }
        ResizeEdge::W => {
            painter.line_segment([rect.left_top(), rect.left_bottom()], stroke);
        }
        ResizeEdge::E => {
            painter.line_segment([rect.right_top(), rect.right_bottom()], stroke);
        }
        ResizeEdge::Nw => {
            let c = rect.left_top();
            painter.line_segment([c, Pos2::new(c.x + arm, c.y)], stroke);
            painter.line_segment([c, Pos2::new(c.x, c.y + arm)], stroke);
        }
        ResizeEdge::Ne => {
            let c = rect.right_top();
            painter.line_segment([c, Pos2::new(c.x - arm, c.y)], stroke);
            painter.line_segment([c, Pos2::new(c.x, c.y + arm)], stroke);
        }
        ResizeEdge::Sw => {
            let c = rect.left_bottom();
            painter.line_segment([c, Pos2::new(c.x + arm, c.y)], stroke);
            painter.line_segment([c, Pos2::new(c.x, c.y - arm)], stroke);
        }
        ResizeEdge::Se => {
            let c = rect.right_bottom();
            painter.line_segment([c, Pos2::new(c.x - arm, c.y)], stroke);
            painter.line_segment([c, Pos2::new(c.x, c.y - arm)], stroke);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_header_pill(
    painter: &egui::Painter,
    right_x: f32,
    min_x: f32,
    pill_y: f32,
    pill_h: f32,
    label: &str,
    color: Color32,
    pointer_pos: Option<Pos2>,
    zoom: f32,
) -> Option<Rect> {
    let font = FontId::monospace((8.8 * zoom).clamp(6.5, 11.5));
    let galley = painter.layout_no_wrap(label.to_string(), font, color);
    let pill_w = galley.size().x + 10.0 * zoom;
    let left_x = right_x - pill_w;
    if left_x < min_x {
        return None;
    }
    let prect = Rect::from_min_size(Pos2::new(left_x, pill_y), Vec2::new(pill_w, pill_h));
    let hovered = pointer_pos.map(|p| prect.contains(p)).unwrap_or(false);
    let alpha = if hovered { 48 } else { 26 };
    painter.rect_filled(
        prect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha),
    );
    painter.rect_stroke(
        prect,
        CornerRadius::same(4),
        Stroke::new(
            1.0_f32,
            color.linear_multiply(if hovered { 0.95 } else { 0.68 }),
        ),
        egui::StrokeKind::Inside,
    );
    let g_size = galley.size();
    painter.galley(
        Pos2::new(
            prect.center().x - g_size.x * 0.5,
            prect.center().y - g_size.y * 0.5,
        ),
        galley,
        color,
    );
    Some(prect)
}

fn format_elapsed_mmss(secs: f32) -> String {
    let total = secs.max(0.0) as u64;
    let mins = total / 60;
    let rem = total % 60;
    format!("{:02}:{:02}", mins, rem)
}

fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.0}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn format_lab_telemetry(
    lab_agents: &[&AgentConfig],
    usage_stats: Option<&HashMap<Uuid, AgentUsageStats>>,
    include_age: bool,
) -> Option<String> {
    let stats_map = usage_stats?;
    let mut total_turns = 0u64;
    let mut total_tokens = 0u64;
    let mut latest: Option<chrono::DateTime<Utc>> = None;
    for a in lab_agents {
        if let Some(st) = stats_map.get(&a.id) {
            total_turns = total_turns.saturating_add(st.total_turns);
            total_tokens = total_tokens
                .saturating_add(st.input_tokens)
                .saturating_add(st.output_tokens)
                .saturating_add(st.thinking_tokens);
            if let Some(dt) = st.last_active {
                if latest.is_none_or(|cur| dt > cur) {
                    latest = Some(dt);
                }
            }
        }
    }
    if total_turns == 0 && total_tokens == 0 {
        return None;
    }
    let mut base = format!(
        "{}t · {} tok",
        total_turns,
        format_compact_tokens(total_tokens)
    );
    if include_age {
        if let Some(dt) = latest {
            let secs = (Utc::now() - dt).num_seconds().max(0);
            let age = if secs < 60 {
                format!("{}s ago", secs)
            } else if secs < 3600 {
                format!("{}m ago", secs / 60)
            } else if secs < 86_400 {
                format!("{}h ago", secs / 3600)
            } else {
                format!("{}d ago", secs / 86_400)
            };
            base.push_str(&format!(" · {}", age));
        }
    }
    Some(base)
}

fn chip_style(kind: ActivityChipKind, pal: &theme::ThemePalette) -> (&'static str, Color32) {
    match kind {
        ActivityChipKind::Skill => ("✦", pal.color_handoff),
        ActivityChipKind::Mcp => ("◈", pal.color_thinking),
        ActivityChipKind::Tool => ("⚙", pal.color_running),
    }
}

fn draw_activity_strip(
    painter: &egui::Painter,
    strip_rect: Rect,
    lab_agents: &[&AgentConfig],
    sim: &WorldSim,
    usage_stats: Option<&HashMap<Uuid, AgentUsageStats>>,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let rad = (3.0 * zoom).clamp(2.0, 4.0) as u8;
    painter.rect_filled(strip_rect, CornerRadius::same(rad), pal.bg_pad);
    painter.rect_stroke(
        strip_rect,
        CornerRadius::same(rad),
        Stroke::new(1.0_f32, pal.border_subtle),
        egui::StrokeKind::Inside,
    );

    let font = FontId::monospace((8.5 * zoom).clamp(6.5, 11.0));
    let pad_x = 6.0 * zoom;
    let mut right_limit_x = strip_rect.max.x - pad_x;

    // #8 Right-side session telemetry readout
    if let Some(telem) = format_lab_telemetry(lab_agents, usage_stats, true) {
        let galley = painter.layout_no_wrap(telem, font.clone(), pal.text_muted);
        let tw = galley.size().x;
        let th = galley.size().y;
        if strip_rect.width() > tw + 24.0 * zoom {
            let tx = strip_rect.max.x - pad_x - tw;
            painter.galley(
                Pos2::new(tx, strip_rect.center().y - th * 0.5),
                galley,
                pal.text_muted,
            );
            right_limit_x = tx - 8.0 * zoom;
        }
    }

    // Left-side live + recent tool/skill chips
    let clip_rect = Rect::from_min_max(
        Pos2::new(strip_rect.min.x + 2.0 * zoom, strip_rect.min.y),
        Pos2::new(
            right_limit_x.max(strip_rect.min.x + 2.0 * zoom),
            strip_rect.max.y,
        ),
    );
    let chip_painter = painter.with_clip_rect(clip_rect);

    let mut entries: Vec<(&str, &ActivityChip)> = Vec::new();
    for a in lab_agents {
        if let Some(chips) = sim.agent_chips.get(&a.id) {
            for chip in chips {
                entries.push((a.name.as_str(), chip));
            }
        }
    }
    entries.sort_by(|a, b| {
        b.1.active.cmp(&a.1.active).then_with(|| {
            b.1.last_touched
                .partial_cmp(&a.1.last_touched)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });

    if entries.is_empty() {
        chip_painter.text(
            Pos2::new(strip_rect.min.x + pad_x, strip_rect.center().y),
            Align2::LEFT_CENTER,
            "activity: idle",
            font,
            pal.text_muted.linear_multiply(0.7),
        );
        return;
    }

    let mut x = strip_rect.min.x + pad_x;
    let chip_h = (strip_rect.height() - 4.0 * zoom).max(10.0);
    let chip_y = strip_rect.center().y - chip_h * 0.5;
    let mut last_agent: Option<&str> = None;

    for (agent_name, chip) in entries {
        if x >= right_limit_x - 12.0 * zoom {
            break;
        }
        if last_agent != Some(agent_name) {
            let prefix = format!(
                "{}:",
                crate::runtime::protocol::truncate_str(agent_name, 10)
            );
            let pg = chip_painter.layout_no_wrap(prefix, font.clone(), pal.text_secondary);
            let pw = pg.size().x;
            let ph = pg.size().y;
            chip_painter.galley(
                Pos2::new(x, strip_rect.center().y - ph * 0.5),
                pg,
                pal.text_secondary,
            );
            x += pw + 4.0 * zoom;
            last_agent = Some(agent_name);
        }

        let (glyph, base_col) = chip_style(chip.kind, pal);
        let fade = if chip.active {
            1.0
        } else {
            (1.0 - (sim.elapsed - chip.last_touched) / 12.0).clamp(0.0, 1.0) * 0.72 + 0.18
        };
        let col = base_col.linear_multiply(fade);
        let text = format!(
            "{} {}",
            glyph,
            crate::runtime::protocol::truncate_str(&chip.label, 18)
        );
        let cg = chip_painter.layout_no_wrap(text, font.clone(), col);
        let cw = cg.size().x + 8.0 * zoom;
        let ch = cg.size().y;
        let crect = Rect::from_min_size(Pos2::new(x, chip_y), Vec2::new(cw, chip_h));
        let fill_alpha = if chip.active { 32 } else { (16.0 * fade) as u8 };
        chip_painter.rect_filled(
            crect,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(base_col.r(), base_col.g(), base_col.b(), fill_alpha),
        );
        chip_painter.rect_stroke(
            crect,
            CornerRadius::same(3),
            Stroke::new(
                1.0_f32,
                col.linear_multiply(if chip.active { 0.85 } else { 0.45 }),
            ),
            egui::StrokeKind::Inside,
        );
        chip_painter.galley(
            Pos2::new(crect.min.x + 4.0 * zoom, crect.center().y - ch * 0.5),
            cg,
            col,
        );
        x += cw + 4.0 * zoom;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_collapsed_lab_body(
    painter: &egui::Painter,
    body_rect: Rect,
    lab_agents: &[&AgentConfig],
    statuses: &HashMap<Uuid, AgentStatus>,
    sim: &WorldSim,
    usage_stats: Option<&HashMap<Uuid, AgentUsageStats>>,
    custom_presets: &[BehaviorPreset],
    pointer_pos: Option<Pos2>,
    clicked: bool,
    zoom: f32,
    pal: &theme::ThemePalette,
    hover_tooltip: &mut Option<String>,
) -> (Option<Uuid>, bool) {
    if zoom < 0.45 {
        return (None, false);
    }
    let font = FontId::monospace((9.0 * zoom).clamp(6.8, 12.0));
    let pad_x = 10.0 * zoom;
    let mut right_limit_x = body_rect.max.x - pad_x;

    // Right side: active tool/skill ticker pill if busy, else #8 compact telemetry
    let mut active_ticker: Option<(String, Color32)> = None;
    for a in lab_agents {
        if let Some(chips) = sim.agent_chips.get(&a.id) {
            if let Some(chip) = chips.iter().rev().find(|c| c.active) {
                let (glyph, col) = chip_style(chip.kind, pal);
                active_ticker = Some((
                    format!(
                        "{} {}",
                        glyph,
                        crate::runtime::protocol::truncate_str(&chip.label, 18)
                    ),
                    col,
                ));
                break;
            }
        }
    }
    if active_ticker.is_none() {
        for a in lab_agents {
            if let Some(st) = statuses.get(&a.id) {
                if st.is_busy() {
                    active_ticker = Some((
                        crate::runtime::protocol::truncate_str(&st.short_text(), 20),
                        theme::status_color(st),
                    ));
                    break;
                }
            }
        }
    }

    if let Some((text, col)) = active_ticker {
        let g = painter.layout_no_wrap(text, font.clone(), col);
        let pw = g.size().x + 10.0 * zoom;
        let ph = 18.0 * zoom;
        if body_rect.width() > pw + 40.0 * zoom {
            let prect = Rect::from_min_size(
                Pos2::new(
                    body_rect.max.x - pad_x - pw,
                    body_rect.center().y - ph * 0.5,
                ),
                Vec2::new(pw, ph),
            );
            painter.rect_filled(
                prect,
                CornerRadius::same(3),
                Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 26),
            );
            painter.rect_stroke(
                prect,
                CornerRadius::same(3),
                Stroke::new(1.0_f32, col.linear_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
            let gs = g.size();
            painter.galley(
                Pos2::new(prect.center().x - gs.x * 0.5, prect.center().y - gs.y * 0.5),
                g,
                col,
            );
            right_limit_x = prect.min.x - 8.0 * zoom;
        }
    } else if let Some(telem) = format_lab_telemetry(lab_agents, usage_stats, false) {
        let g = painter.layout_no_wrap(telem, font.clone(), pal.text_muted);
        let tw = g.size().x;
        let th = g.size().y;
        if body_rect.width() > tw + 30.0 * zoom {
            let tx = body_rect.max.x - pad_x - tw;
            painter.galley(
                Pos2::new(tx, body_rect.center().y - th * 0.5),
                g,
                pal.text_muted,
            );
            right_limit_x = tx - 8.0 * zoom;
        }
    }

    // Left side: clickable agent status chips
    let clip_rect = Rect::from_min_max(
        Pos2::new(body_rect.min.x + 4.0 * zoom, body_rect.min.y),
        Pos2::new(
            right_limit_x.max(body_rect.min.x + 4.0 * zoom),
            body_rect.max.y,
        ),
    );
    let chip_painter = painter.with_clip_rect(clip_rect);
    let mut x = body_rect.min.x + pad_x;
    let chip_h = 20.0 * zoom;
    let chip_y = body_rect.center().y - chip_h * 0.5;
    let mut clicked_agent = None;
    let mut any_hovered = false;

    for agent in lab_agents {
        if x >= right_limit_x - 16.0 * zoom {
            break;
        }
        let status = statuses
            .get(&agent.id)
            .cloned()
            .unwrap_or(AgentStatus::Idle);
        let scol = theme::status_color(&status);
        let name = crate::runtime::protocol::truncate_str(&agent.name, 12);
        let g = chip_painter.layout_no_wrap(name, font.clone(), pal.text_primary);
        let cw = g.size().x + 18.0 * zoom;
        let crect = Rect::from_min_size(Pos2::new(x, chip_y), Vec2::new(cw, chip_h));
        let hovered = pointer_pos
            .map(|p| crect.contains(p) && clip_rect.contains(p))
            .unwrap_or(false);
        chip_painter.rect_filled(
            crect,
            CornerRadius::same(4),
            if hovered {
                pal.bg_widget_hover
            } else {
                pal.bg_station
            },
        );
        chip_painter.rect_stroke(
            crect,
            CornerRadius::same(4),
            Stroke::new(
                1.0_f32,
                if hovered {
                    pal.border_strong
                } else {
                    pal.border_subtle
                },
            ),
            egui::StrokeKind::Inside,
        );
        chip_painter.circle_filled(
            Pos2::new(crect.min.x + 7.5 * zoom, crect.center().y),
            3.2 * zoom,
            scol,
        );
        let gs = g.size();
        chip_painter.galley(
            Pos2::new(crect.min.x + 14.0 * zoom, crect.center().y - gs.y * 0.5),
            g,
            pal.text_primary,
        );

        if hovered {
            any_hovered = true;
            let trait_label = format_agent_trait_summary(agent, custom_presets);
            *hover_tooltip = Some(format!(
                "{} ({}) — {}\nStatus: {}\nClick to open Inspector & Chat",
                agent.name,
                agent.provider.short_badge(),
                trait_label,
                status.short_text()
            ));
            if clicked {
                clicked_agent = Some(agent.id);
            }
        }
        x += cw + 5.0 * zoom;
    }

    (clicked_agent, any_hovered)
}

fn format_agent_trait_summary(agent: &AgentConfig, custom_presets: &[BehaviorPreset]) -> String {
    let role = agent
        .role_id
        .as_deref()
        .and_then(|id| find_preset_by_id(id, custom_presets))
        .map(|p| p.name)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let trimmed = agent.role.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        });
    let personality = agent
        .personality_id
        .as_deref()
        .and_then(|id| find_preset_by_id(id, custom_presets))
        .map(|p| p.name);
    match (role, personality) {
        (Some(r), Some(p)) => format!("{r} · {p}"),
        (Some(r), None) => r,
        (None, Some(p)) => p,
        (None, None) => "Agent".to_string(),
    }
}
