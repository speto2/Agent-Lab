mod avatar;
mod conduit;
mod hud;
mod lab_card;
mod station;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, Vec2,
};
use std::collections::HashMap;
use uuid::Uuid;

use crate::model::{
    AgentAttention, AgentConfig, AgentStatus, AgentUsageStats, BehaviorPreset, DiscoveredMcp, Lab,
    LabGitStatus, LabLink, LinkKind, StationKind, Workflow,
};
use crate::overseer::log::ActionLogEntry;
use crate::sim::world::{
    agent_live_edges, collect_linked_dirs_for_lab, compute_lab_auto_fit_size, effective_lab_size,
    ring_agent_count, ring_center, ring_min_lab_size,
};
use crate::sim::{compute_lab_stations, derive_effective_conduits, StationLayout, WorldSim};
use crate::ui::theme;

use avatar::draw_agent_avatar;
pub(crate) use conduit::draw_dashed_line;
use conduit::{conduit_bezier_points, draw_conduit, draw_live_edge, eval_cubic};
use hud::{draw_blueprint_grid, draw_canvas_button, draw_canvas_hud, draw_minimap};
use lab_card::{
    draw_activity_strip, draw_collapsed_lab_body, draw_corner_brackets, draw_header_pill,
    draw_resize_highlight, format_agent_trait_summary, format_elapsed_mmss,
};
use station::{chevron_rect, draw_station, station_matches, station_tooltip};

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
    RevealFolder { lab_id: Uuid, path: std::path::PathBuf },
    ToggleFolderPanel {
        lab_id: Uuid,
        path: std::path::PathBuf,
        at: Pos2,
    },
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

            let mut draw_pill = |label: &str, color: Color32| {
                let prect = draw_header_pill(
                    &painter,
                    right_used_x,
                    min_pills_x,
                    pill_y,
                    pill_h,
                    label,
                    color,
                    lab_pointer,
                    camera.zoom,
                )?;
                right_used_x = prect.min.x - 5.0 * camera.zoom;
                Some(prect)
            };

            // Command Lab badge
            if lab.is_command() {
                draw_pill("COMMAND", accent);
            }

            // Priority 0: overseer actions waiting for approval (Command Lab)
            if lab.is_command() && telemetry.pending_approvals > 0 {
                let label = format!("{} to approve", telemetry.pending_approvals);
                if let Some(prect) = draw_pill(&label, pal.color_warn) {
                    header_control_rects.push(prect);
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
                if let Some(prect) = draw_pill(&label, pal.color_warn) {
                    header_control_rects.push(prect);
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
                draw_pill(
                    &label,
                    if any_running_tool {
                        pal.color_running
                    } else {
                        pal.color_thinking
                    },
                );
            }

            // Priority 3: Error clickable badge
            if let Some(&first_err) = error_agents.first() {
                let label = format!("{} err", error_agents.len());
                if let Some(prect) = draw_pill(&label, pal.color_error) {
                    header_control_rects.push(prect);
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
            let mut folder_click: Option<(std::path::PathBuf, Option<Pos2>)> = None;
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
                if let (StationKind::Folder(path), Some(p)) = (&station.kind, lab_pointer) {
                    if srect.contains(p) && hit_test_resize_edge(lab_rect, p, false).is_none() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        if response.clicked() {
                            let at = if camera.zoom >= 0.48
                                && chevron_rect(srect, camera.zoom).contains(p)
                            {
                                Some(Pos2::new(srect.max.x, srect.min.y))
                            } else {
                                None
                            };
                            folder_click = Some((path.clone(), at));
                        }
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
                        _ => status
                            .wait_note(chrono::Utc::now())
                            .unwrap_or_else(|| status.short_text()),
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
            if let Some((path, at)) = folder_click {
                if !consumed_click {
                    match at {
                        Some(at) => actions.push(CanvasAction::ToggleFolderPanel {
                            lab_id: lab.id,
                            path,
                            at,
                        }),
                        None => {
                            actions.push(CanvasAction::RevealFolder { lab_id: lab.id, path });
                        }
                    }
                    consumed_click = true;
                }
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
