use eframe::egui::{self, RichText};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::model::{AvatarImage, AvatarImageError, MAX_AVATAR_FILE_BYTES};
use crate::ui::theme;

#[derive(Debug, Clone)]
struct DirListing {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ImagePickerState {
    pub current_dir: PathBuf,
    pub path_input: String,
    pub error: Option<String>,
    listing: Option<(PathBuf, Result<DirListing, String>)>,
}

impl Default for ImagePickerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ImagePickerState {
    pub fn new() -> Self {
        Self {
            current_dir: home_dir(),
            path_input: String::new(),
            error: None,
            listing: None,
        }
    }

    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            current_dir: dir,
            path_input: String::new(),
            error: None,
            listing: None,
        }
    }

    fn current_listing(&mut self) -> &Result<DirListing, String> {
        let stale = self
            .listing
            .as_ref()
            .is_none_or(|(dir, _)| *dir != self.current_dir);
        if stale {
            let res =
                list_image_dir(&self.current_dir).map(|(dirs, files)| DirListing { dirs, files });
            self.listing = Some((self.current_dir.clone(), res));
        }
        &self.listing.as_ref().expect("listing populated").1
    }
}

fn home_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn is_supported_image_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .map(|n| n.to_string_lossy().starts_with('.'))
        .unwrap_or(false)
}

pub fn list_image_dir(dir: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format_dir_error(&e))?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                tracing::warn!(
                    dir = %dir.display(),
                    error = %err,
                    "Failed to read directory entry while listing avatar images"
                );
                continue;
            }
        };
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }
        if path.is_dir() {
            dirs.push(path);
        } else if path.is_file() && is_supported_image_ext(&path) {
            files.push(path);
        }
    }
    dirs.sort();
    files.sort();
    Ok((dirs, files))
}

fn format_dir_error(err: &std::io::Error) -> String {
    match err.kind() {
        ErrorKind::PermissionDenied => "Permission denied reading this folder.".to_string(),
        ErrorKind::NotFound => "Folder not found.".to_string(),
        _ => format!("Could not read folder: {err}"),
    }
}

fn format_file_error(err: &std::io::Error) -> String {
    match err.kind() {
        ErrorKind::NotFound => "File not found.".to_string(),
        ErrorKind::PermissionDenied => "Permission denied reading this file.".to_string(),
        _ => format!("Could not open file: {err}"),
    }
}

pub fn load_avatar_image_file(path: &Path) -> Result<AvatarImage, String> {
    let meta = std::fs::metadata(path).map_err(|e| format_file_error(&e))?;
    if !meta.is_file() {
        if meta.is_dir() {
            return Err("Selected path is a folder, not an image file.".to_string());
        }
        return Err("Selected path is not a regular file.".to_string());
    }
    if meta.len() > MAX_AVATAR_FILE_BYTES {
        return Err(AvatarImageError::TooLarge.to_string());
    }

    let file = File::open(path).map_err(|e| format_file_error(&e))?;
    let mut buf = Vec::new();
    file.take(MAX_AVATAR_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format_file_error(&e))?;

    AvatarImage::import(&buf).map_err(|e| e.to_string())
}

fn try_import_path(path: &Path, picker: &mut ImagePickerState) -> Option<AvatarImage> {
    match load_avatar_image_file(path) {
        Ok(img) => Some(img),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "Failed to import avatar image"
            );
            picker.error = Some(err);
            None
        }
    }
}

pub fn show_image_picker(
    ctx: &egui::Context,
    id: egui::Id,
    picker_slot: &mut Option<ImagePickerState>,
) -> Option<AvatarImage> {
    let mut picker = picker_slot.take()?;
    let pal = theme::palette();
    let typo = theme::typography();
    let mut open = true;
    let mut cancelled = false;
    let mut imported: Option<AvatarImage> = None;

    egui::Window::new("Choose Avatar Image")
        .id(id)
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([480.0, 420.0])
        .min_width(280.0)
        .min_height(220.0)
        .show(ctx, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                if ui.button("Home").clicked() {
                    picker.current_dir = home_dir();
                    picker.error = None;
                }
                if ui.button("Up ..").clicked() {
                    if let Some(parent) = picker.current_dir.parent() {
                        picker.current_dir = parent.to_path_buf();
                        picker.error = None;
                    }
                }
                let dir_display = picker.current_dir.display().to_string();
                ui.add(
                    egui::Label::new(
                        RichText::new(&dir_display)
                            .monospace()
                            .size(typo.scaled_mono(11.0))
                            .color(pal.text_secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(dir_display);
            });

            ui.add_space(4.0);
            let mut try_open_path: Option<PathBuf> = None;
            ui.horizontal(|ui| {
                ui.label("Path:");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let open_clicked = ui.button("Open").clicked();
                    let resp = ui.add_sized(
                        [ui.available_width().max(1.0), ui.spacing().interact_size.y],
                        egui::TextEdit::singleline(&mut picker.path_input)
                            .hint_text("Path to PNG or JPEG image...")
                            .desired_width(f32::INFINITY),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (open_clicked || enter) && !picker.path_input.trim().is_empty() {
                        let raw = PathBuf::from(picker.path_input.trim());
                        let resolved = if raw.is_absolute() {
                            raw
                        } else {
                            picker.current_dir.join(raw)
                        };
                        try_open_path = Some(resolved);
                    }
                });
            });

            ui.separator();

            if let Some(path) = try_open_path.take() {
                imported = try_import_path(&path, &mut picker);
            }

            egui::TopBottomPanel::bottom(id.with("footer"))
                .frame(egui::Frame::NONE)
                .show_separator_line(false)
                .show_inside(ui, |ui| {
                    if let Some(ref err) = picker.error {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(err)
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.color_error),
                            )
                            .wrap(),
                        );
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            cancelled = true;
                        }
                    });
                });

            let listing_snapshot = picker.current_listing().clone();
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width());
                            match listing_snapshot {
                                Err(err) => {
                                    ui.add(
                                        egui::Label::new(RichText::new(err).color(pal.color_error))
                                            .wrap(),
                                    );
                                }
                                Ok(listing) => {
                                    if listing.dirs.is_empty() && listing.files.is_empty() {
                                        ui.label(
                                            RichText::new("(No folders or PNG/JPEG images)")
                                                .color(pal.text_muted),
                                        );
                                    }
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                    for dir in listing.dirs {
                                        let name = dir
                                            .file_name()
                                            .map(|n| n.to_string_lossy().to_string())
                                            .unwrap_or_else(|| dir.display().to_string());
                                        if ui
                                            .selectable_label(false, format!("[DIR] {name}"))
                                            .clicked()
                                        {
                                            picker.current_dir = dir;
                                            picker.error = None;
                                        }
                                    }
                                    for file in listing.files {
                                        let name = file
                                            .file_name()
                                            .map(|n| n.to_string_lossy().to_string())
                                            .unwrap_or_else(|| file.display().to_string());
                                        if ui
                                            .selectable_label(false, format!("[IMG] {name}"))
                                            .clicked()
                                        {
                                            picker.path_input = file.display().to_string();
                                            try_open_path = Some(file);
                                        }
                                    }
                                }
                            }
                        });
                });

            if let Some(path) = try_open_path {
                imported = try_import_path(&path, &mut picker);
                if imported.is_none() {
                    ctx.request_repaint();
                }
            }
        });

    if imported.is_some() {
        return imported;
    }
    if open && !cancelled {
        *picker_slot = Some(picker);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
    use uuid::Uuid;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agent-lab-imgpick-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn listing_includes_png_and_jpeg_case_insensitively_and_excludes_others() {
        let dir = make_temp_dir("list");
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(dir.join("upper.PNG"), b"x").unwrap();
        std::fs::write(dir.join("photo.jpeg"), b"x").unwrap();
        std::fs::write(dir.join("pic.JpG"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("anim.gif"), b"x").unwrap();
        std::fs::write(dir.join(".hidden.png"), b"x").unwrap();

        let (dirs, files) = list_image_dir(&dir).unwrap();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].file_name().unwrap(), "sub");

        let names: Vec<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["photo.jpeg", "pic.JpG", "upper.PNG"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_invalid_paths_and_files_returns_errors() {
        let dir = make_temp_dir("errors");

        assert!(load_avatar_image_file(&dir).is_err());
        assert!(load_avatar_image_file(&dir.join("missing.png")).is_err());

        let fake_png = dir.join("fake.png");
        std::fs::write(&fake_png, b"plain text pretending to be png").unwrap();
        assert!(load_avatar_image_file(&fake_png).is_err());

        let big_file = dir.join("huge.png");
        let f = File::create(&big_file).unwrap();
        f.set_len(MAX_AVATAR_FILE_BYTES + 1).unwrap();
        let err = load_avatar_image_file(&big_file).unwrap_err();
        assert!(err.contains("20 MB"), "unexpected error: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_valid_png_file_returns_avatar_image() {
        let dir = make_temp_dir("valid");
        let path = dir.join("ok.png");
        let img = RgbaImage::from_pixel(24, 24, Rgba([40, 180, 120, 255]));
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(img.as_raw(), 24, 24, ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(&path, &bytes).unwrap();

        let loaded = load_avatar_image_file(&path).unwrap();
        assert!(!loaded.png.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
