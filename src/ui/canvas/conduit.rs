use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};

use super::CanvasCamera;
use crate::model::{Lab, LinkKind, StationKind};
use crate::sim::world::effective_lab_size;
use crate::ui::theme;

pub(super) fn conduit_bezier_points(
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

pub(super) fn eval_cubic(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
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
pub(super) fn draw_conduit(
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
pub(super) fn draw_live_edge(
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
