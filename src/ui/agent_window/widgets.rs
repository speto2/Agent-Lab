use eframe::egui::{self, Color32, CornerRadius, Pos2, Stroke};

use crate::model::AgentConfig;
use crate::ui::{avatar_editor, theme};

// ---------------------------------------------------------------------------
// Painted Observatory Primitives (consistent 1.25px vector geometry)
// ---------------------------------------------------------------------------

pub(super) fn paint_hairline(ui: &mut egui::Ui, color: Color32) {
    let w = ui.available_width().clamp(0.0, 2000.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, color),
    );
}

pub(super) fn paint_status_dot(ui: &mut egui::Ui, color: Color32, pulse: bool, radius: f32) {
    let side = (radius * 2.0 + 4.0).max(8.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    if pulse {
        let t = ui.input(|i| i.time);
        let wave = ((t * 3.2).sin() * 0.5 + 0.5) as f32;
        let ring_col = Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            (40.0 + wave * 85.0) as u8,
        );
        p.circle_stroke(c, radius + 1.4 + wave * 0.9, Stroke::new(1.0_f32, ring_col));
    }
    p.circle_filled(c, radius, color);
}

pub(super) fn paint_chevron(ui: &mut egui::Ui, open: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    let stroke = Stroke::new(1.25_f32, color);
    if open {
        p.line_segment(
            [Pos2::new(c.x - 3.0, c.y - 1.5), Pos2::new(c.x, c.y + 2.0)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(c.x, c.y + 2.0), Pos2::new(c.x + 3.0, c.y - 1.5)],
            stroke,
        );
    } else {
        p.line_segment(
            [Pos2::new(c.x - 1.5, c.y - 3.0), Pos2::new(c.x + 2.0, c.y)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(c.x + 2.0, c.y), Pos2::new(c.x - 1.5, c.y + 3.0)],
            stroke,
        );
    }
}

pub(super) fn paint_agent_avatar(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    ring_col: Color32,
    is_overseer: bool,
    size: f32,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let center = rect.center();
    let radius = (size * 0.36).max(4.0);
    let image_tex = agent
        .avatar_image
        .as_ref()
        .and_then(|img| avatar_editor::avatar_texture(ui.ctx(), img));
    let p = ui.painter();
    let stroke = Stroke::new(1.4_f32, ring_col);

    if let Some(tex) = image_tex {
        avatar_editor::paint_circular_avatar_image(p, center, radius, &tex);
        p.circle_stroke(center, radius, stroke);
    } else {
        let body_col = theme::rgb(agent.avatar_color);
        let fill = Color32::from_rgba_unmultiplied(body_col.r(), body_col.g(), body_col.b(), 210);

        avatar_editor::paint_avatar_shape(
            p,
            agent.avatar_shape,
            center,
            radius,
            radius * 1.8,
            CornerRadius::same((radius * 0.4).clamp(2.0, 6.0) as u8),
            fill,
            stroke,
        );
    }

    if is_overseer {
        let ov_col = theme::rgb(crate::model::COMMAND_LAB_ACCENT);
        p.circle_stroke(center, radius + 2.8, Stroke::new(1.2_f32, ov_col));
    }
}

pub(super) fn format_num(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}
