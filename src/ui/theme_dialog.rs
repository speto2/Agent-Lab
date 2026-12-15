use eframe::egui::{self, RichText};

use crate::ui::theme::{self, ThemeConfig};

#[derive(Debug, Clone)]
pub enum ThemeDialogAction {
    Update(ThemeConfig),
    Close,
}

pub fn show_theme_dialog(
    ctx: &egui::Context,
    config: &mut ThemeConfig,
) -> Option<ThemeDialogAction> {
    let mut open = true;
    let mut done_clicked = false;
    let mut changed = false;
    let pal = theme::palette();

    egui::Window::new("Theme & Surface Settings")
        .id(egui::Id::new("theme_settings_window"))
        .open(&mut open)
        .default_width(370.0)
        .resizable(false)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("PRESETS")
                    .monospace()
                    .size(10.5)
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for preset in ThemeConfig::presets() {
                    let is_active = config.preset_name == preset.preset_name;
                    if ui
                        .selectable_label(is_active, RichText::new(&preset.preset_name).strong())
                        .clicked()
                    {
                        *config = preset;
                        changed = true;
                    }
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(
                RichText::new("SURFACES & GRID")
                    .monospace()
                    .size(10.5)
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(6.0);

            egui::Grid::new("theme_color_grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Main Window Background:");
                    if ui.color_edit_button_srgb(&mut config.canvas_bg).changed() {
                        config.preset_name = "Custom".to_string();
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Pane Background:");
                    if ui.color_edit_button_srgb(&mut config.pane_bg).changed() {
                        config.preset_name = "Custom".to_string();
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Canvas Grid Color:");
                    if ui.color_edit_button_srgb(&mut config.grid_color).changed() {
                        config.preset_name = "Custom".to_string();
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Grid Intensity:");
                    if ui
                        .add(
                            egui::Slider::new(&mut config.grid_intensity, 0.0..=0.85)
                                .fixed_decimals(2),
                        )
                        .changed()
                    {
                        config.preset_name = "Custom".to_string();
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Text Brightness:");
                    if ui
                        .add(
                            egui::Slider::new(&mut config.text_brightness, 0.50..=0.95)
                                .fixed_decimals(2),
                        )
                        .changed()
                    {
                        config.preset_name = "Custom".to_string();
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Grid Reticles (+):");
                    if ui
                        .checkbox(
                            &mut config.show_grid_reticles,
                            "Show at major intersections",
                        )
                        .changed()
                    {
                        config.preset_name = "Custom".to_string();
                        changed = true;
                    }
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.label(
                RichText::new("Changes apply live and are saved automatically to SQLite.")
                    .size(10.5)
                    .color(pal.text_muted),
            );

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                if ui.button("Reset to Default").clicked() {
                    *config = ThemeConfig::default();
                    changed = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Done").clicked() {
                        done_clicked = true;
                    }
                });
            });
        });

    if !open || done_clicked {
        Some(ThemeDialogAction::Close)
    } else if changed {
        Some(ThemeDialogAction::Update(config.clone()))
    } else {
        None
    }
}
