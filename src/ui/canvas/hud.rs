use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::HashMap;
use uuid::Uuid;

use super::lab_card::draw_corner_brackets;
use super::CanvasCamera;
use crate::model::{AgentConfig, AgentStatus, Lab};
use crate::sim::world::effective_lab_size;
use crate::ui::theme;

pub(super) fn draw_blueprint_grid(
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

pub(super) fn draw_canvas_button(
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
pub(super) fn draw_minimap(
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

pub(super) fn draw_canvas_hud(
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
