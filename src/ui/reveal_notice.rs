use std::path::Path;

use eframe::egui;

pub fn show_reveal_notice(ctx: &egui::Context, path: &Path, message: &str) -> bool {
    let mut close = false;
    egui::Window::new("Could not open folder")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(message);
            let display: String = path
                .display()
                .to_string()
                .chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect();
            ui.label(display);
            ui.horizontal(|ui| {
                if ui.button("Copy path").clicked() {
                    ctx.copy_text(path.display().to_string());
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
    close
}
