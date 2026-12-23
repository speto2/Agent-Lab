use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, TextureFilter, TextureHandle,
    TextureOptions, Vec2,
};
use std::collections::HashMap;
use std::hash::Hash;

use crate::model::{AvatarImage, AvatarShape};
use crate::ui::{color_wheel, theme};

const TEXTURE_CACHE_ID: &str = "agent_lab_avatar_textures";
const EYE_LUMA_THRESHOLD: f32 = 0.32;

pub fn avatar_eye_color(body_rgb: [u8; 3], pal: &theme::ThemePalette) -> Color32 {
    let luma =
        (0.2126 * body_rgb[0] as f32 + 0.7152 * body_rgb[1] as f32 + 0.0722 * body_rgb[2] as f32)
            / 255.0;
    if luma < EYE_LUMA_THRESHOLD {
        pal.text_primary
    } else {
        pal.bg_canvas
    }
}

pub fn avatar_texture(ctx: &egui::Context, image: &AvatarImage) -> Option<TextureHandle> {
    let cache_id = egui::Id::new(TEXTURE_CACHE_ID);
    let cached = ctx.data_mut(|d| {
        d.get_temp::<HashMap<u64, Option<TextureHandle>>>(cache_id)
            .and_then(|m| m.get(&image.key).cloned())
    });
    if let Some(entry) = cached {
        return entry;
    }

    let loaded = match image::load_from_memory(&image.png) {
        Ok(dyn_img) => {
            let rgba = dyn_img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            Some(ctx.load_texture(
                format!("avatar-{}", image.key),
                color_img,
                TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear)),
            ))
        }
        Err(err) => {
            tracing::warn!(
                key = image.key,
                bytes = image.png.len(),
                error = %err,
                "Failed to decode stored avatar image"
            );
            None
        }
    };

    ctx.data_mut(|d| {
        let map = d.get_temp_mut_or_default::<HashMap<u64, Option<TextureHandle>>>(cache_id);
        map.insert(image.key, loaded.clone());
    });

    loaded
}

pub fn paint_circular_avatar_image(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    tex: &TextureHandle,
) {
    let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.add(
        egui::epaint::RectShape::filled(rect, radius, Color32::WHITE)
            .with_texture(tex.id(), full_uv),
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_avatar_shape(
    painter: &egui::Painter,
    shape: AvatarShape,
    center: Pos2,
    radius: f32,
    square_side: f32,
    square_corner: CornerRadius,
    fill: Color32,
    stroke: Stroke,
) {
    match shape {
        AvatarShape::Circle => {
            painter.circle_filled(center, radius, fill);
            painter.circle_stroke(center, radius, stroke);
        }
        AvatarShape::RoundedSquare => {
            let r = Rect::from_center_size(center, Vec2::splat(square_side));
            painter.rect_filled(r, square_corner, fill);
            painter.rect_stroke(r, square_corner, stroke, egui::StrokeKind::Inside);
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
            painter.add(egui::Shape::convex_polygon(pts, fill, stroke));
        }
        AvatarShape::Diamond => {
            let r = radius * 1.15;
            let pts = vec![
                Pos2::new(center.x, center.y - r),
                Pos2::new(center.x + r, center.y),
                Pos2::new(center.x, center.y + r),
                Pos2::new(center.x - r, center.y),
            ];
            painter.add(egui::Shape::convex_polygon(pts, fill, stroke));
        }
    }
}

pub fn show_avatar_color_row(ui: &mut egui::Ui, id_salt: impl Hash, color: &mut [u8; 3]) -> bool {
    let pal = theme::palette();
    let typo = theme::typography();
    let mut changed = false;

    ui.horizontal_wrapped(|ui| {
        for c in theme::AVATAR_COLOR_PALETTE {
            let col = theme::rgb(c);
            let selected = *color == c;
            let (r, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
            ui.painter().circle_filled(r.center(), 7.5, col);
            if selected {
                ui.painter()
                    .circle_stroke(r.center(), 8.5, Stroke::new(1.5_f32, pal.text_primary));
            }
            if resp.clicked() {
                *color = c;
                changed = true;
            }
        }

        let is_custom = !theme::AVATAR_COLOR_PALETTE.contains(color);
        let popup_id = ui.make_persistent_id(id_salt);
        let custom_fill = if is_custom {
            pal.bg_widget_active
        } else {
            pal.bg_widget_inactive
        };
        let custom_stroke = if is_custom {
            Stroke::new(1.5_f32, pal.text_primary)
        } else {
            Stroke::new(1.0_f32, pal.border_subtle)
        };

        let btn_resp = egui::Frame::NONE
            .fill(custom_fill)
            .stroke(custom_stroke)
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
                    let dot_col = if is_custom {
                        theme::rgb(*color)
                    } else {
                        pal.accent_brand
                    };
                    ui.painter().circle_filled(dot_rect.center(), 5.0, dot_col);
                    if is_custom {
                        ui.painter().circle_stroke(
                            dot_rect.center(),
                            5.5,
                            Stroke::new(1.0_f32, pal.text_primary),
                        );
                    }
                    ui.label(
                        RichText::new("Custom")
                            .size(typo.scaled_ui(11.5))
                            .color(pal.text_primary),
                    );
                });
            })
            .response
            .interact(Sense::click());

        if btn_resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        egui::popup_below_widget(
            ui,
            popup_id,
            &btn_resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .stroke(Stroke::new(1.0_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        if color_wheel::show_color_wheel(ui, popup_id.with("wheel"), color) {
                            changed = true;
                        }
                    });
            },
        );
    });

    changed
}

pub fn show_avatar_image_row(
    ui: &mut egui::Ui,
    avatar_image: &mut Option<AvatarImage>,
    open_picker: &mut bool,
) -> bool {
    let pal = theme::palette();
    let typo = theme::typography();
    let mut changed = false;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let mut decode_failed = false;

        ui.horizontal_wrapped(|ui| {
            if let Some(ref img) = avatar_image {
                let (preview_rect, _) =
                    ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                let center = preview_rect.center();
                let radius = 12.0;
                if let Some(tex) = avatar_texture(ui.ctx(), img) {
                    paint_circular_avatar_image(ui.painter(), center, radius, &tex);
                    ui.painter().circle_stroke(
                        center,
                        radius,
                        Stroke::new(1.2_f32, pal.border_strong),
                    );
                } else {
                    decode_failed = true;
                    ui.painter()
                        .circle_filled(center, radius, pal.bg_lab_header);
                    ui.painter().circle_stroke(
                        center,
                        radius,
                        Stroke::new(1.2_f32, pal.color_error),
                    );
                }
            }

            if ui.button("Upload Image").clicked() {
                *open_picker = true;
            }

            if avatar_image.is_some() && ui.button("Remove Image").clicked() {
                *avatar_image = None;
                changed = true;
            }
        });

        if decode_failed {
            ui.label(
                RichText::new(
                    "Stored image could not be decoded. Remove it to restore shape and color.",
                )
                .size(typo.scaled_ui(11.0))
                .color(pal.color_error),
            );
        } else if avatar_image.is_some() {
            ui.label(
                RichText::new("Image overrides shape and color. Remove it to use them again.")
                    .size(typo.scaled_ui(11.0))
                    .color(pal.text_muted),
            );
        }
    });

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;

    #[test]
    fn eye_contrast_keeps_bg_canvas_for_palette_and_defaults_and_flips_for_black() {
        let pal = theme::palette();
        for c in theme::AVATAR_COLOR_PALETTE {
            assert_eq!(avatar_eye_color(c, &pal), pal.bg_canvas);
        }
        assert_eq!(
            avatar_eye_color(Provider::Agy.default_avatar().0, &pal),
            pal.bg_canvas
        );
        assert_eq!(
            avatar_eye_color(Provider::Claude.default_avatar().0, &pal),
            pal.bg_canvas
        );
        assert_eq!(avatar_eye_color([0, 0, 0], &pal), pal.text_primary);
        assert_eq!(avatar_eye_color([15, 20, 30], &pal), pal.text_primary);
    }
}
