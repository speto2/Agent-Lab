use eframe::egui::{self, Align2, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};

use crate::model::{AgentConfig, Lab};
use crate::sim::world::{
    sorted_sub_agents, sub_agent_orbit_offset, WorldSim, SUB_AGENT_FADE_SECS,
    SUB_AGENT_MAX_VISIBLE, SUB_AGENT_ORBIT_RADIUS,
};
use crate::ui::canvas::{draw_dashed_line, CanvasCamera};
use crate::ui::theme;

#[allow(clippy::too_many_arguments)]
pub fn draw_sub_agent_orbits(
    painter: &egui::Painter,
    camera: &CanvasCamera,
    rect: Rect,
    lab: &Lab,
    lab_agents: &[&AgentConfig],
    sim: &WorldSim,
    pal: &theme::ThemePalette,
    pointer: Option<Pos2>,
) -> Option<String> {
    let zoom = camera.zoom;
    if lab.collapsed || !zoom.is_finite() || zoom < 0.55 {
        return None;
    }

    let mut hovered_tooltip: Option<String> = None;

    for agent in lab_agents {
        let Some(sats) = sim.sub_agents.get(&agent.id) else {
            continue;
        };
        if sats.is_empty() {
            continue;
        }
        let Some(sim_state) = sim.agents.get(&agent.id) else {
            continue;
        };

        let parent_pos = camera.world_to_screen(
            rect,
            Pos2::new(
                lab.canvas_pos[0] + sim_state.local_pos[0],
                lab.canvas_pos[1] + sim_state.local_pos[1],
            ),
        );
        if !parent_pos.x.is_finite() || !parent_pos.y.is_finite() {
            continue;
        }

        let orbit_r = SUB_AGENT_ORBIT_RADIUS * zoom;
        if !orbit_r.is_finite() || orbit_r <= 0.0 {
            continue;
        }

        painter.circle_stroke(
            parent_pos,
            orbit_r,
            Stroke::new(1.0_f32, pal.border_subtle.linear_multiply(0.35)),
        );

        let ordered = sorted_sub_agents(sats);
        let visible = ordered.len().min(SUB_AGENT_MAX_VISIBLE);
        let overflow = ordered.len().saturating_sub(visible);
        let accent = theme::rgb(agent.avatar_color);
        let sat_r = (16.0 * 0.4 * zoom).clamp(3.0, 12.0);

        for (slot, sat) in ordered.iter().take(visible).enumerate() {
            let alpha = match sat.finished_at {
                None => 1.0_f32,
                Some(t) => (1.0 - (sim.elapsed - t) / SUB_AGENT_FADE_SECS).clamp(0.0, 1.0),
            };
            if !alpha.is_finite() || alpha <= 0.01 {
                continue;
            }

            let offset = sub_agent_orbit_offset(slot, visible, sim.elapsed);
            let sat_pos = parent_pos + Vec2::new(offset[0] * zoom, offset[1] * zoom);
            if !sat_pos.x.is_finite() || !sat_pos.y.is_finite() {
                continue;
            }

            if sat.finished_at.is_none() {
                draw_dashed_line(
                    painter,
                    parent_pos,
                    sat_pos,
                    Stroke::new(
                        (1.2 * zoom).clamp(0.7, 2.0),
                        pal.color_running.linear_multiply(0.65),
                    ),
                    3.0 * zoom,
                    3.0 * zoom,
                    sim.elapsed * 10.0,
                );
                let wave = ((sim.elapsed * 3.5 + slot as f32).sin() * 0.5 + 0.5) * 2.5 * zoom;
                painter.circle_filled(
                    sat_pos,
                    sat_r + 2.0 * zoom + wave,
                    pal.color_running.linear_multiply(0.22),
                );
            } else {
                painter.line_segment(
                    [parent_pos, sat_pos],
                    Stroke::new(
                        (1.0 * zoom).clamp(0.6, 1.6),
                        pal.color_handoff.linear_multiply(0.55 * alpha),
                    ),
                );
            }

            let border_col = if sat.finished_at.is_none() {
                pal.color_running
            } else {
                pal.border_subtle
            };
            painter.circle_filled(sat_pos, sat_r, accent.linear_multiply(alpha));
            painter.circle_stroke(
                sat_pos,
                sat_r,
                Stroke::new(
                    (1.2 * zoom).clamp(0.8, 2.0),
                    border_col.linear_multiply(alpha),
                ),
            );

            if hovered_tooltip.is_none()
                && pointer.is_some_and(|p| p.distance(sat_pos) <= sat_r + 4.0)
            {
                let status_str = if sat.finished_at.is_none() {
                    "Running"
                } else {
                    "Finished"
                };
                hovered_tooltip = Some(if sat.kind.is_empty() {
                    format!("Sub-agent: {}\n{}", sat.label, status_str)
                } else {
                    format!("Sub-agent: {} ({})\n{}", sat.label, sat.kind, status_str)
                });
            }
        }

        if overflow > 0 {
            let badge_pos = parent_pos + Vec2::new(orbit_r * 0.72, -orbit_r * 0.72);
            if badge_pos.x.is_finite() && badge_pos.y.is_finite() {
                let text = format!("+{overflow}");
                let font_size = (9.5 * zoom).clamp(7.5, 13.0);
                let badge_size = Vec2::new(
                    (18.0 + (text.len().saturating_sub(2) as f32) * 5.0) * zoom,
                    13.0 * zoom,
                );
                let badge_rect = Rect::from_center_size(badge_pos, badge_size);
                let cr = CornerRadius::same((4.0 * zoom).clamp(2.0, 6.0) as u8);
                painter.rect_filled(badge_rect, cr, pal.bg_panel);
                painter.rect_stroke(
                    badge_rect,
                    cr,
                    Stroke::new(1.0_f32, pal.border_subtle),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    badge_pos,
                    Align2::CENTER_CENTER,
                    text,
                    FontId::monospace(font_size),
                    pal.text_primary,
                );
            }
        }
    }

    hovered_tooltip
}
