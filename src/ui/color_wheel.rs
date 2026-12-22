use eframe::egui::{self, Color32, CornerRadius, Mesh, Pos2, RichText, Sense, Stroke, Vec2};
use std::f32::consts::TAU;

use crate::ui::theme;

const WHEEL_DIAMETER: f32 = 160.0;
const WHEEL_HUE_SEGMENTS: usize = 96;
const WHEEL_RINGS: usize = 12;

#[derive(Clone, Copy)]
struct WheelMemory {
    h: f32,
    s: f32,
    v: f32,
    last_rgb: [u8; 3],
}

pub fn rgb_to_hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let v = max;
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    let h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() <= 1e-6 {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if (max - g).abs() <= 1e-6 {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };

    (h.rem_euclid(1.0), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = if h.is_finite() {
        h.rem_euclid(1.0)
    } else {
        0.0
    };
    let s = if s.is_finite() {
        s.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let sector = h * 6.0;
    let i = sector.floor() as i32;
    let f = sector - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));

    let (r, g, b) = match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    [
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

pub fn offset_to_hs(offset: Vec2, radius: f32) -> (f32, f32) {
    if !radius.is_finite() || radius <= 0.0 || !offset.x.is_finite() || !offset.y.is_finite() {
        return (0.0, 0.0);
    }
    let dist = offset.length();
    let s = (dist / radius).clamp(0.0, 1.0);
    let h = if dist <= 1e-6 {
        0.0
    } else {
        (offset.y.atan2(offset.x) / TAU).rem_euclid(1.0)
    };
    (h, s)
}

pub fn hs_to_offset(h: f32, s: f32, radius: f32) -> Vec2 {
    if !radius.is_finite() || radius <= 0.0 || !h.is_finite() || !s.is_finite() {
        return Vec2::ZERO;
    }
    let angle = h.rem_euclid(1.0) * TAU;
    let r = s.clamp(0.0, 1.0) * radius;
    Vec2::new(angle.cos() * r, angle.sin() * r)
}

pub fn show_color_wheel(ui: &mut egui::Ui, id: egui::Id, color: &mut [u8; 3]) -> bool {
    let pal = theme::palette();
    let typo = theme::typography();

    let mut mem = ui
        .ctx()
        .data_mut(|d| d.get_temp::<WheelMemory>(id))
        .filter(|m| m.last_rgb == *color)
        .unwrap_or_else(|| {
            let (h, s, v) = rgb_to_hsv(*color);
            WheelMemory {
                h,
                s,
                v,
                last_rgb: *color,
            }
        });

    let mut changed = false;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;

        let (rect, resp) =
            ui.allocate_exact_size(Vec2::splat(WHEEL_DIAMETER), Sense::click_and_drag());
        let center = rect.center();
        let radius = rect.width() * 0.5;

        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let (h, s) = offset_to_hs(pos - center, radius);
                mem.h = h;
                mem.s = s;
                changed = true;
            }
        }

        let mesh = build_wheel_mesh(center, radius, mem.v);
        let painter = ui.painter();
        painter.add(egui::Shape::mesh(mesh));
        painter.circle_stroke(center, radius, Stroke::new(1.0_f32, pal.border_strong));

        let marker_pos = center + hs_to_offset(mem.h, mem.s, radius);
        painter.circle_stroke(marker_pos, 6.0, Stroke::new(2.0_f32, pal.bg_canvas));
        painter.circle_stroke(marker_pos, 4.5, Stroke::new(1.5_f32, pal.text_primary));

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Brightness")
                    .size(typo.scaled_ui(11.5))
                    .color(pal.text_secondary),
            );
            let slider_resp = ui.add(
                egui::Slider::new(&mut mem.v, 0.0..=1.0)
                    .show_value(false)
                    .trailing_fill(true),
            );
            if slider_resp.changed() {
                changed = true;
            }
        });

        if changed {
            *color = hsv_to_rgb(mem.h, mem.s, mem.v);
            mem.last_rgb = *color;
        }

        ui.horizontal(|ui| {
            let (swatch_rect, _) = ui.allocate_exact_size(Vec2::new(24.0, 18.0), Sense::hover());
            let preview_col = theme::rgb(*color);
            ui.painter()
                .rect_filled(swatch_rect, CornerRadius::same(3), preview_col);
            ui.painter().rect_stroke(
                swatch_rect,
                CornerRadius::same(3),
                Stroke::new(1.0_f32, pal.border_strong),
                egui::StrokeKind::Inside,
            );
            ui.label(
                RichText::new(format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2]))
                    .monospace()
                    .size(typo.scaled_mono(11.0))
                    .color(pal.text_primary),
            );
        });
    });

    ui.ctx().data_mut(|d| d.insert_temp(id, mem));
    changed
}

fn build_wheel_mesh(center: Pos2, radius: f32, v: f32) -> Mesh {
    let mut mesh = Mesh::default();
    let center_rgb = hsv_to_rgb(0.0, 0.0, v);
    mesh.colored_vertex(
        center,
        Color32::from_rgb(center_rgb[0], center_rgb[1], center_rgb[2]),
    );

    for ring in 1..=WHEEL_RINGS {
        let s = ring as f32 / WHEEL_RINGS as f32;
        let r = s * radius;
        for seg in 0..WHEEL_HUE_SEGMENTS {
            let h = seg as f32 / WHEEL_HUE_SEGMENTS as f32;
            let angle = h * TAU;
            let pos = Pos2::new(center.x + angle.cos() * r, center.y + angle.sin() * r);
            let rgb = hsv_to_rgb(h, s, v);
            mesh.colored_vertex(pos, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
        }
    }

    for seg in 0..WHEEL_HUE_SEGMENTS {
        let next = (seg + 1) % WHEEL_HUE_SEGMENTS;
        mesh.add_triangle(0, (1 + seg) as u32, (1 + next) as u32);
    }

    for ring in 1..WHEEL_RINGS {
        let inner_start = 1 + (ring - 1) * WHEEL_HUE_SEGMENTS;
        let outer_start = 1 + ring * WHEEL_HUE_SEGMENTS;
        for seg in 0..WHEEL_HUE_SEGMENTS {
            let next = (seg + 1) % WHEEL_HUE_SEGMENTS;
            let i0 = (inner_start + seg) as u32;
            let i1 = (inner_start + next) as u32;
            let o0 = (outer_start + seg) as u32;
            let o1 = (outer_start + next) as u32;
            mesh.add_triangle(i0, o0, o1);
            mesh.add_triangle(i0, o1, i1);
        }
    }

    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rgb_near(actual: [u8; 3], expected: [u8; 3]) {
        for i in 0..3 {
            let diff = (actual[i] as i16 - expected[i] as i16).abs();
            assert!(
                diff <= 1,
                "channel {i}: actual={actual:?}, expected={expected:?}"
            );
        }
    }

    #[test]
    fn rgb_hsv_round_trips_primitives_and_palette() {
        let samples = [
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 0],
            [0, 255, 255],
            [255, 0, 255],
        ];
        for rgb in samples.into_iter().chain(theme::AVATAR_COLOR_PALETTE) {
            let (h, s, v) = rgb_to_hsv(rgb);
            assert!(h.is_finite() && s.is_finite() && v.is_finite());
            let back = hsv_to_rgb(h, s, v);
            assert_rgb_near(back, rgb);
        }
    }

    #[test]
    fn point_to_hs_mapping_handles_center_rim_and_outside() {
        let radius = 80.0;
        let (h0, s0) = offset_to_hs(Vec2::ZERO, radius);
        assert_eq!((h0, s0), (0.0, 0.0));

        let (h_right, s_right) = offset_to_hs(Vec2::new(radius, 0.0), radius);
        assert!(h_right.abs() < 1e-5);
        assert!((s_right - 1.0).abs() < 1e-5);

        let (h_out, s_out) = offset_to_hs(Vec2::new(0.0, radius * 3.0), radius);
        assert!((h_out - 0.25).abs() < 1e-4);
        assert!((s_out - 1.0).abs() < 1e-5);

        let offset = hs_to_offset(0.5, 0.5, radius);
        assert!((offset.x + 40.0).abs() < 1e-3);
        assert!(offset.y.abs() < 1e-3);
    }

    #[test]
    fn zero_size_input_produces_finite_values() {
        let (h, s) = offset_to_hs(Vec2::new(10.0, 10.0), 0.0);
        assert!(h.is_finite() && s.is_finite());
        assert_eq!((h, s), (0.0, 0.0));

        let off = hs_to_offset(0.3, 0.7, 0.0);
        assert!(off.x.is_finite() && off.y.is_finite());
        assert_eq!(off, Vec2::ZERO);

        let mesh = build_wheel_mesh(Pos2::ZERO, 0.0, 1.0);
        for v in &mesh.vertices {
            assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
        }
    }
}
