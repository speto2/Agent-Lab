use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};

use crate::model::{AgentAttention, AgentConfig, AgentStatus};
use crate::ui::{avatar_editor, theme};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_agent_avatar(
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
        avatar_editor::paint_avatar_shape(
            painter,
            agent.avatar_shape,
            center,
            radius,
            radius * 1.85,
            CornerRadius::same((6.0 * zoom).clamp(3.0, 10.0) as u8),
            body_col,
            stroke,
        );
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
