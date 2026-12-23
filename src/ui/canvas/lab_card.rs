use chrono::Utc;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};
use std::collections::HashMap;
use uuid::Uuid;

use super::ResizeEdge;
use crate::model::{
    find_preset_by_id, ActivityChip, ActivityChipKind, AgentConfig, AgentStatus, AgentUsageStats,
    BehaviorPreset,
};
use crate::sim::WorldSim;
use crate::ui::theme;

pub(super) fn draw_corner_brackets(painter: &egui::Painter, rect: Rect, len: f32, color: Color32) {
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

pub(super) fn draw_resize_highlight(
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
pub(super) fn draw_header_pill(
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

pub(super) fn format_elapsed_mmss(secs: f32) -> String {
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

pub(super) fn draw_activity_strip(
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
pub(super) fn draw_collapsed_lab_body(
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

pub(super) fn format_agent_trait_summary(
    agent: &AgentConfig,
    custom_presets: &[BehaviorPreset],
) -> String {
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
