use chrono::Local;
use eframe::egui::{self, CornerRadius, RichText, Stroke};
use std::path::PathBuf;
use uuid::Uuid;

use crate::overseer::guard::MAX_CHAIN_DEPTH_LIMIT;
use crate::remote::auth::{PairedDevice, PairingStatus};
use crate::remote::RemoteStatus;
use crate::runtime::browser::{
    agy_register_command_display, chrome_launch_command, default_browser_profile_dir,
};
use crate::runtime::hermes::is_hermes_provider_name;
use crate::runtime::hermes_server::server_endpoint;
use crate::ui::theme::{self, AppSettings, ThemeConfig, TypographyConfig, UiDensity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Theme,
    Typography,
    Workspace,
    Remote,
}

impl SettingsTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "Theme & Colors",
            Self::Typography => "Typography",
            Self::Workspace => "Workspace",
            Self::Remote => "Remote",
        }
    }

    pub fn all() -> [Self; 4] {
        [Self::Theme, Self::Typography, Self::Workspace, Self::Remote]
    }
}

#[derive(Debug, Clone, Default)]
pub struct SettingsPanelState {
    pub tab: SettingsTab,
    pub browser_register_status: Option<Result<String, String>>,
    pub browser_register_in_flight: bool,
    pub remote_status: RemoteStatus,
    pub remote_port_draft: Option<u16>,
    pub remote_pairing: Option<PairingStatus>,
    pub remote_devices: Vec<PairedDevice>,
    pub remote_device_error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum SettingsPanelAction {
    UpdateTheme(ThemeConfig),
    UpdateAppSettings(AppSettings),
    SetSchedulerEnabled(bool),
    SetGlobalAutoWatch(bool),
    RegisterBrowserWithAgy,
    ApplyRemotePort(u16),
    CreatePairingCode,
    RemoveRemoteDevice(Uuid),
    Close,
}

#[allow(clippy::too_many_arguments)]
pub fn show_settings_panel(
    ctx: &egui::Context,
    state: &mut SettingsPanelState,
    theme_cfg: &mut ThemeConfig,
    app_settings: &mut AppSettings,
    scheduler_enabled: bool,
    auto_watch_default: bool,
) -> Vec<SettingsPanelAction> {
    let mut actions = Vec::new();
    let pal = theme::palette();
    let title_size = app_settings.typography.scaled_mono(12.0);
    let section_size = app_settings.typography.scaled_mono(10.5);
    let hint_size = app_settings.typography.scaled_ui(10.5);

    let mut theme_changed = false;
    let mut app_changed = false;
    let mut close_clicked = false;

    egui::SidePanel::right("agent_lab_settings_panel")
        .resizable(true)
        .default_width(370.0)
        .min_width(310.0)
        .max_width(490.0)
        .frame(
            egui::Frame::NONE
                .fill(pal.bg_panel)
                .inner_margin(egui::Margin::same(12))
                .stroke(Stroke::new(1.0_f32, pal.border_subtle)),
        )
        .show(ctx, |ui| {
            // Header
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("SETTINGS")
                        .monospace()
                        .size(title_size)
                        .strong()
                        .color(pal.accent_brand),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("Close")
                        .on_hover_text("Close Settings Panel")
                        .clicked()
                    {
                        close_clicked = true;
                    }
                });
            });

            ui.add_space(6.0);

            // Category tab bar
            ui.horizontal_wrapped(|ui| {
                for tab in SettingsTab::all() {
                    let active = state.tab == tab;
                    let label = if active {
                        RichText::new(tab.label()).strong().color(pal.text_primary)
                    } else {
                        RichText::new(tab.label()).color(pal.text_secondary)
                    };
                    if ui.selectable_label(active, label).clicked() {
                        state.tab = tab;
                    }
                }
            });

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(6.0);

            // Scrollable body
            let footer_reserve = 56.0;
            let scroll_h = (ui.available_height() - footer_reserve).max(120.0);
            egui::ScrollArea::vertical()
                .id_salt("settings_panel_scroll")
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| match state.tab {
                    SettingsTab::Theme => {
                        show_theme_tab(ui, theme_cfg, &pal, section_size, &mut theme_changed);
                    }
                    SettingsTab::Typography => {
                        show_typography_tab(
                            ui,
                            app_settings,
                            &pal,
                            section_size,
                            hint_size,
                            &mut app_changed,
                        );
                    }
                    SettingsTab::Workspace => {
                        show_workspace_tab(
                            ui,
                            state,
                            theme_cfg,
                            app_settings,
                            scheduler_enabled,
                            auto_watch_default,
                            &pal,
                            section_size,
                            hint_size,
                            &mut theme_changed,
                            &mut app_changed,
                            &mut actions,
                        );
                    }
                    SettingsTab::Remote => {
                        show_remote_tab(
                            ui,
                            state,
                            app_settings,
                            &pal,
                            section_size,
                            hint_size,
                            &mut app_changed,
                            &mut actions,
                        );
                    }
                });

            // Footer
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(
                RichText::new("Changes apply live and save automatically to SQLite.")
                    .size(hint_size)
                    .color(pal.text_muted),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .button("Reset All Defaults")
                    .on_hover_text("Reset theme colors, font sizes, and workspace settings")
                    .clicked()
                {
                    *theme_cfg = ThemeConfig::default();
                    *app_settings = AppSettings::default();
                    state.remote_port_draft = None;
                    theme_changed = true;
                    app_changed = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Done").clicked() {
                        close_clicked = true;
                    }
                });
            });
        });

    if theme_changed {
        actions.push(SettingsPanelAction::UpdateTheme(theme_cfg.clone()));
    }
    if app_changed {
        actions.push(SettingsPanelAction::UpdateAppSettings(app_settings.clone()));
    }
    if close_clicked {
        state.remote_port_draft = None;
        actions.push(SettingsPanelAction::Close);
    }

    actions
}

fn show_theme_tab(
    ui: &mut egui::Ui,
    config: &mut ThemeConfig,
    pal: &theme::ThemePalette,
    section_size: f32,
    changed: &mut bool,
) {
    ui.label(
        RichText::new("PRESETS")
            .monospace()
            .size(section_size)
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
                *changed = true;
            }
        }
    });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.label(
        RichText::new("SURFACES & GRID")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    egui::Grid::new("settings_surface_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("Main Window Background");
            if ui.color_edit_button_srgb(&mut config.canvas_bg).changed() {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Pane Background");
            if ui.color_edit_button_srgb(&mut config.pane_bg).changed() {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Canvas Grid Color");
            if ui.color_edit_button_srgb(&mut config.grid_color).changed() {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Grid Intensity");
            if ui
                .add(egui::Slider::new(&mut config.grid_intensity, 0.0..=0.85).fixed_decimals(2))
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Text Brightness");
            if ui
                .add(egui::Slider::new(&mut config.text_brightness, 0.50..=0.95).fixed_decimals(2))
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Grid Reticles (+)");
            if ui
                .checkbox(&mut config.show_grid_reticles, "Major intersections")
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("ACCENT & SEMANTIC COLORS")
                .monospace()
                .size(section_size)
                .strong()
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset Colors")
                .on_hover_text("Reset accent and semantic status colors to defaults")
                .clicked()
            {
                config.reset_semantic_colors();
                *changed = true;
            }
        });
    });
    ui.add_space(6.0);

    egui::Grid::new("settings_semantic_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("Brand Accent");
            let mut accent_rgb = config.effective_accent_rgb();
            if ui.color_edit_button_srgb(&mut accent_rgb).changed() {
                config.accent_color = Some(accent_rgb);
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("AGY Provider");
            if ui.color_edit_button_srgb(&mut config.color_agy).changed() {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Claude Provider");
            if ui
                .color_edit_button_srgb(&mut config.color_claude)
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Hermes Provider");
            if ui
                .color_edit_button_srgb(&mut config.color_hermes)
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Running / Active");
            if ui
                .color_edit_button_srgb(&mut config.color_running)
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Warning / Approval");
            if ui.color_edit_button_srgb(&mut config.color_warn).changed() {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Error");
            if ui.color_edit_button_srgb(&mut config.color_error).changed() {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Handoff / Conduit");
            if ui
                .color_edit_button_srgb(&mut config.color_handoff)
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();
        });
}

fn show_typography_tab(
    ui: &mut egui::Ui,
    settings: &mut AppSettings,
    pal: &theme::ThemePalette,
    section_size: f32,
    hint_size: f32,
    changed: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("FONT SIZES")
                .monospace()
                .size(section_size)
                .strong()
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset Type")
                .on_hover_text("Reset all font sizes and density to defaults")
                .clicked()
            {
                settings.typography = TypographyConfig::default();
                settings.density = UiDensity::Standard;
                *changed = true;
            }
        });
    });
    ui.add_space(6.0);

    egui::Grid::new("settings_typography_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("Base UI Text");
            if ui
                .add(
                    egui::Slider::new(&mut settings.typography.ui_font_size, 10.0..=20.0)
                        .step_by(0.5)
                        .suffix(" px"),
                )
                .changed()
            {
                *changed = true;
            }
            ui.end_row();

            ui.label("Chat Transcript");
            if ui
                .add(
                    egui::Slider::new(&mut settings.typography.chat_font_size, 10.0..=22.0)
                        .step_by(0.5)
                        .suffix(" px"),
                )
                .changed()
            {
                *changed = true;
            }
            ui.end_row();

            ui.label("Terminal");
            if ui
                .add(
                    egui::Slider::new(&mut settings.typography.terminal_font_size, 9.0..=22.0)
                        .step_by(0.5)
                        .suffix(" px"),
                )
                .changed()
            {
                *changed = true;
            }
            ui.end_row();

            ui.label("Monospace & Telemetry");
            if ui
                .add(
                    egui::Slider::new(&mut settings.typography.mono_font_size, 9.0..=18.0)
                        .step_by(0.5)
                        .suffix(" px"),
                )
                .changed()
            {
                *changed = true;
            }
            ui.end_row();

            ui.label("Canvas Labels");
            if ui
                .add(
                    egui::Slider::new(&mut settings.typography.canvas_font_scale, 0.75..=1.60)
                        .step_by(0.05)
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                )
                .changed()
            {
                *changed = true;
            }
            ui.end_row();
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.label(
        RichText::new("INTERFACE DENSITY")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        for d in UiDensity::all() {
            let active = settings.density == d;
            if ui
                .selectable_label(active, RichText::new(d.label()).strong())
                .clicked()
            {
                settings.density = d;
                *changed = true;
            }
        }
    });
    ui.add_space(2.0);
    ui.label(
        RichText::new("Adjusts control spacing, button padding, and window margins.")
            .size(hint_size)
            .color(pal.text_muted),
    );

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.label(
        RichText::new("LIVE PREVIEW")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Observatory Lab")
                        .size(settings.typography.ui_font_size)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::pill(ui, "Running", pal.color_running);
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Chat: Patched 2 files and verified all integration tests.")
                    .size(settings.typography.chat_font_size)
                    .color(pal.text_secondary),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("$ cargo test --quiet  ·  0 warnings")
                    .monospace()
                    .size(settings.typography.terminal_font_size)
                    .color(pal.accent_brand),
            );
        });
}

fn show_hermes_section(
    ui: &mut egui::Ui,
    settings: &mut AppSettings,
    pal: &theme::ThemePalette,
    section_size: f32,
    hint_size: f32,
    app_changed: &mut bool,
) {
    ui.label(
        RichText::new("HERMES")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Provider Name");
        let name = egui::TextEdit::singleline(&mut settings.hermes_provider)
            .desired_width(150.0)
            .hint_text("Name in your Hermes settings");
        *app_changed |= ui.add(name).changed();
    });
    let name = settings.hermes_provider.trim();
    if !name.is_empty() && !is_hermes_provider_name(name) {
        ui.label(
            RichText::new("A provider name has no spaces and does not start with a dash.")
                .size(hint_size)
                .color(pal.color_warn),
        );
    }
    ui.label(
        RichText::new(
            "The model server that Hermes agents use. Hermes keeps its address and API key; Agent Lab never reads them. If the address starts with http://, prompts and code travel unencrypted.",
        )
        .size(hint_size)
        .color(pal.text_muted),
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Server Address");
        let address = egui::TextEdit::singleline(&mut settings.hermes_server)
            .desired_width(220.0)
            .hint_text("http://192.168.1.10:8080");
        *app_changed |= ui.add(address).changed();
    });
    let address = settings.hermes_server.trim();
    if !address.is_empty() && server_endpoint(address).is_none() {
        ui.label(
            RichText::new(
                "Enter an address like http://192.168.1.10:8080, without a user name. https is not supported here.",
            )
            .size(hint_size)
            .color(pal.color_warn),
        );
    }
    ui.label(
        RichText::new(
            "Optional. Agent Lab only asks this address whether a model is loaded, without a key. Leave it empty and chats cannot show that a model is loading or that the server is off.",
        )
        .size(hint_size)
        .color(pal.text_muted),
    );
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);
}

#[allow(clippy::too_many_arguments)]
fn show_workspace_tab(
    ui: &mut egui::Ui,
    state: &mut SettingsPanelState,
    theme_cfg: &mut ThemeConfig,
    settings: &mut AppSettings,
    scheduler_enabled: bool,
    auto_watch_default: bool,
    pal: &theme::ThemePalette,
    section_size: f32,
    hint_size: f32,
    theme_changed: &mut bool,
    app_changed: &mut bool,
    actions: &mut Vec<SettingsPanelAction>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("CANVAS & VIEWPORT")
                .monospace()
                .size(section_size)
                .strong()
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset Workspace")
                .on_hover_text("Reset canvas, viewport, session, and token preferences")
                .clicked()
            {
                let def = AppSettings::default();
                settings.show_minimap = def.show_minimap;
                settings.show_canvas_hud = def.show_canvas_hud;
                settings.sidebar_open_on_startup = def.sidebar_open_on_startup;
                settings.zoom_sensitivity = def.zoom_sensitivity;
                settings.low_power_idle = def.low_power_idle;
                settings.session_idle_reset_enabled = def.session_idle_reset_enabled;
                settings.session_idle_reset_secs = def.session_idle_reset_secs;
                settings.idle_reset_min_context_tokens = def.idle_reset_min_context_tokens;
                settings.auto_compact_enabled = def.auto_compact_enabled;
                settings.auto_compact_tokens = def.auto_compact_tokens;
                settings.max_chain_depth = def.max_chain_depth;
                settings.browser_cdp_host = def.browser_cdp_host;
                settings.browser_cdp_port = def.browser_cdp_port;
                settings.browser_profile_dir = def.browser_profile_dir;
                *app_changed = true;
            }
        });
    });
    ui.add_space(6.0);

    if ui
        .checkbox(&mut settings.show_minimap, "Show Canvas Minimap")
        .changed()
    {
        *app_changed = true;
    }
    if ui
        .checkbox(&mut settings.show_canvas_hud, "Show Bottom Status HUD")
        .changed()
    {
        *app_changed = true;
    }
    if ui
        .checkbox(
            &mut theme_cfg.show_grid_reticles,
            "Show Grid Reticles (+) at Major Intersections",
        )
        .changed()
    {
        theme_cfg.preset_name = "Custom".to_string();
        *theme_changed = true;
    }

    ui.add_space(6.0);
    egui::Grid::new("settings_canvas_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("Zoom Sensitivity");
            if ui
                .add(
                    egui::Slider::new(&mut settings.zoom_sensitivity, 0.50..=2.00)
                        .step_by(0.05)
                        .suffix("×"),
                )
                .changed()
            {
                *app_changed = true;
            }
            ui.end_row();
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.label(
        RichText::new("APPLICATION")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    if ui
        .checkbox(
            &mut settings.sidebar_open_on_startup,
            "Open Labs Sidebar on Startup",
        )
        .changed()
    {
        *app_changed = true;
    }
    if ui
        .checkbox(&mut settings.low_power_idle, "Low-Power Idle Refresh")
        .changed()
    {
        *app_changed = true;
    }
    ui.label(
        RichText::new(
            "Lowers idle repaint rate (10 fps) during quiet overnight Night Shift sessions.",
        )
        .size(hint_size)
        .color(pal.text_muted),
    );

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.label(
        RichText::new("SESSIONS & TOKENS")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        if ui
            .checkbox(
                &mut settings.session_idle_reset_enabled,
                "Idle session reset",
            )
            .changed()
        {
            *app_changed = true;
        }
        let mut mins = (settings.session_idle_reset_secs / 60).max(1);
        if ui
            .add_enabled(
                settings.session_idle_reset_enabled,
                egui::DragValue::new(&mut mins)
                    .range(1..=1440)
                    .suffix(" min"),
            )
            .changed()
        {
            settings.session_idle_reset_secs = mins.saturating_mul(60);
            *app_changed = true;
        }
    });
    ui.label(
        RichText::new(
            "Starts a fresh CLI session after idle time (transcript kept; memory re-injected).",
        )
        .size(hint_size)
        .color(pal.text_muted),
    );

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Min context for idle reset");
        let mut min_k = settings.idle_reset_min_context_tokens / 1000;
        if ui
            .add_enabled(
                settings.session_idle_reset_enabled,
                egui::DragValue::new(&mut min_k)
                    .range(0..=2000)
                    .suffix("K tok"),
            )
            .changed()
        {
            settings.idle_reset_min_context_tokens = min_k.saturating_mul(1000);
            *app_changed = true;
        }
    });
    ui.label(
        RichText::new("Skips idle reset when the last turn's context is smaller than this guard.")
            .size(hint_size)
            .color(pal.text_muted),
    );

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut settings.auto_compact_enabled, "Auto-compact")
            .changed()
        {
            *app_changed = true;
        }
        let mut compact_k = (settings.auto_compact_tokens / 1000).clamp(100, 2000);
        if ui
            .add_enabled(
                settings.auto_compact_enabled,
                egui::DragValue::new(&mut compact_k)
                    .range(100..=2000)
                    .speed(10.0)
                    .suffix("K tok"),
            )
            .changed()
        {
            settings.auto_compact_tokens = compact_k.saturating_mul(1000);
            *app_changed = true;
        }
    });
    ui.label(
        RichText::new(
            "Claude uses CLAUDE_CODE_AUTO_COMPACT_WINDOW (capped at the model's window, so 200K models compact at their own limit). agy runs /compact after a turn above this threshold.",
        )
        .size(hint_size)
        .color(pal.text_muted),
    );

    ui.add_space(6.0);
    egui::Grid::new("settings_sessions_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("Max handoff chain depth");
            let mut depth = settings.max_chain_depth.clamp(1, MAX_CHAIN_DEPTH_LIMIT);
            if ui
                .add(egui::Slider::new(&mut depth, 1..=MAX_CHAIN_DEPTH_LIMIT))
                .changed()
            {
                settings.max_chain_depth = depth;
                *app_changed = true;
            }
            ui.end_row();
        });
    ui.label(
        RichText::new(
            "Overseer dispatch chain depth limit (10 tasks/min rate limit still applies).",
        )
        .size(hint_size)
        .color(pal.text_muted),
    );

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    ui.label(
        RichText::new("AUTOMATION & OVERSEER")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    let mut sched = scheduler_enabled;
    if ui
        .checkbox(&mut sched, "Night Shift Scheduler")
        .on_hover_text("Enable automatic interval & cron workflow execution")
        .changed()
    {
        actions.push(SettingsPanelAction::SetSchedulerEnabled(sched));
    }

    let mut auto_watch = auto_watch_default;
    if ui
        .checkbox(&mut auto_watch, "Lab Overseer Auto-Watch (Global Default)")
        .on_hover_text("Automatically notify Lab Overseers when workers finish or stall")
        .changed()
    {
        actions.push(SettingsPanelAction::SetGlobalAutoWatch(auto_watch));
    }

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    show_hermes_section(ui, settings, pal, section_size, hint_size, app_changed);

    ui.label(
        RichText::new("BROWSER (CHROME CDP)")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    egui::Grid::new("settings_browser_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("CDP Host");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut settings.browser_cdp_host)
                        .desired_width(150.0)
                        .hint_text("127.0.0.1"),
                )
                .changed()
            {
                *app_changed = true;
            }
            ui.end_row();

            ui.label("CDP Port");
            let mut port = settings.browser_cdp_port;
            if ui
                .add(egui::DragValue::new(&mut port).range(1..=65535))
                .changed()
            {
                settings.browser_cdp_port = port;
                *app_changed = true;
            }
            ui.end_row();

            ui.label("Dedicated Profile Dir");
            ui.horizontal(|ui| {
                let default_dir = default_browser_profile_dir();
                let mut dir_text = settings
                    .browser_profile_dir
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut dir_text)
                        .desired_width(150.0)
                        .hint_text(default_dir.display().to_string()),
                );
                if resp.changed() {
                    let trimmed = dir_text.trim();
                    settings.browser_profile_dir = if trimmed.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(trimmed))
                    };
                    *app_changed = true;
                }
                if settings.browser_profile_dir.is_some() && ui.small_button("Default").clicked() {
                    settings.browser_profile_dir = None;
                    *app_changed = true;
                }
            });
            ui.end_row();
        });

    ui.add_space(6.0);
    match settings.try_browser_mcp() {
        Ok(effective_browser) => {
            if let Ok(chrome_cmd) = chrome_launch_command(
                &effective_browser.host,
                effective_browser.port,
                &effective_browser.profile_dir,
            ) {
                ui.label(
                    RichText::new("Start Chrome with a dedicated profile:")
                        .size(hint_size)
                        .color(pal.text_secondary),
                );
                egui::Frame::NONE
                    .fill(pal.bg_input)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&chrome_cmd)
                                .monospace()
                                .size(settings.typography.scaled_mono(10.0))
                                .color(pal.text_primary),
                        );
                    });
                ui.add_space(4.0);
                if ui.small_button("Copy Chrome Command").clicked() {
                    ui.ctx().copy_text(chrome_cmd);
                }
            }
            ui.label(
                RichText::new(
                    "Loopback only (127.0.0.1, ::1, localhost; reachable by local processes). Chrome 159 requires a non-default --user-data-dir.",
                )
                .size(hint_size)
                .color(pal.text_muted),
            );

            ui.add_space(8.0);
            if let Ok(agy_cmd) =
                agy_register_command_display(&effective_browser.host, effective_browser.port)
            {
                ui.label(
                    RichText::new("Register labbrowser MCP for agy agents:")
                        .size(hint_size)
                        .color(pal.text_secondary),
                );
                egui::Frame::NONE
                    .fill(pal.bg_input)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&agy_cmd)
                                .monospace()
                                .size(settings.typography.scaled_mono(10.0))
                                .color(pal.text_primary),
                        );
                    });
                ui.add_space(4.0);
                let btn_label = if state.browser_register_in_flight {
                    "Registering with agy..."
                } else {
                    "Register browser with agy"
                };
                if ui
                    .add_enabled(
                        !state.browser_register_in_flight,
                        egui::Button::new(btn_label),
                    )
                    .clicked()
                {
                    state.browser_register_in_flight = true;
                    state.browser_register_status = None;
                    actions.push(SettingsPanelAction::RegisterBrowserWithAgy);
                }
            }
            ui.label(
                RichText::new(
                    "Writes labbrowser to ~/.gemini/config/mcp_config.json only on click. Agents with Browser Access Off are blocked per agent via agy --settings.",
                )
                .size(hint_size)
                .color(pal.text_muted),
            );
        }
        Err(err) => {
            ui.label(
                RichText::new(err)
                    .size(hint_size)
                    .strong()
                    .color(pal.color_error),
            );
        }
    }
    if let Some(ref status) = state.browser_register_status {
        ui.add_space(4.0);
        let (msg, color) = match status {
            Ok(ok) => (ok.as_str(), pal.color_running),
            Err(err) => (err.as_str(), pal.color_error),
        };
        ui.label(RichText::new(msg).size(hint_size).color(color));
    }
}

#[allow(clippy::too_many_arguments)]
fn show_remote_tab(
    ui: &mut egui::Ui,
    state: &mut SettingsPanelState,
    settings: &mut AppSettings,
    pal: &theme::ThemePalette,
    section_size: f32,
    hint_size: f32,
    app_changed: &mut bool,
    actions: &mut Vec<SettingsPanelAction>,
) {
    ui.label(
        RichText::new("REMOTE ACCESS")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(6.0);

    if ui
        .checkbox(&mut settings.remote_enabled, "Allow remote access")
        .changed()
    {
        *app_changed = true;
    }
    ui.label(
        RichText::new("Listens on 127.0.0.1 only, so other devices cannot connect directly.")
            .size(hint_size)
            .color(pal.text_muted),
    );

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Port");
        let mut port = state.remote_port_draft.unwrap_or(settings.remote_port);
        if ui
            .add(egui::DragValue::new(&mut port).range(1024..=u16::MAX))
            .changed()
        {
            state.remote_port_draft = Some(port);
        }
        if ui
            .button("Apply")
            .on_hover_text("Save the port and restart the remote server")
            .clicked()
        {
            state.remote_port_draft = None;
            actions.push(SettingsPanelAction::ApplyRemotePort(port));
        }
    });

    ui.add_space(6.0);
    let (status, color) = match &state.remote_status {
        RemoteStatus::Off => ("Off. No port is open.".to_string(), pal.text_muted),
        RemoteStatus::Running(port) => (
            format!("Running on http://127.0.0.1:{port}"),
            pal.color_running,
        ),
        RemoteStatus::Failed(message) => (message.clone(), pal.color_error),
    };
    ui.label(RichText::new(status).size(hint_size).color(color));

    ui.add_space(10.0);
    show_remote_pairing(ui, state, pal, section_size, hint_size, actions);
    ui.add_space(10.0);
    show_remote_devices(ui, state, pal, section_size, hint_size, actions);
}

fn show_remote_pairing(
    ui: &mut egui::Ui,
    state: &SettingsPanelState,
    pal: &theme::ThemePalette,
    section_size: f32,
    hint_size: f32,
    actions: &mut Vec<SettingsPanelAction>,
) {
    ui.label(
        RichText::new("PAIR A DEVICE")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(4.0);
    let running = matches!(state.remote_status, RemoteStatus::Running(_));
    if ui
        .add_enabled(running, egui::Button::new("Create pairing code"))
        .on_disabled_hover_text("Turn on remote access first")
        .clicked()
    {
        actions.push(SettingsPanelAction::CreatePairingCode);
    }
    let (hint, color) = match &state.remote_pairing {
        None => ("Each code pairs one device.".to_string(), pal.text_muted),
        Some(PairingStatus::Ready { code, expires_at }) => {
            ui.label(
                RichText::new(code.expose())
                    .monospace()
                    .size(section_size * 2.0)
                    .strong()
                    .color(pal.accent_brand),
            );
            let until = expires_at.with_timezone(&Local).format("%H:%M");
            (
                format!("Type this code on the device before {until}."),
                pal.text_muted,
            )
        }
        Some(PairingStatus::Expired) => (
            "The code expired. Create a new one.".to_string(),
            pal.color_warn,
        ),
        Some(PairingStatus::Locked) => (
            "Too many wrong codes. Create a new one.".to_string(),
            pal.color_error,
        ),
    };
    ui.label(RichText::new(hint).size(hint_size).color(color));
}

fn show_remote_devices(
    ui: &mut egui::Ui,
    state: &SettingsPanelState,
    pal: &theme::ThemePalette,
    section_size: f32,
    hint_size: f32,
    actions: &mut Vec<SettingsPanelAction>,
) {
    ui.label(
        RichText::new("PAIRED DEVICES")
            .monospace()
            .size(section_size)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(4.0);
    if let Some(error) = &state.remote_device_error {
        ui.label(RichText::new(error).size(hint_size).color(pal.color_error));
    }
    if state.remote_devices.is_empty() {
        ui.label(
            RichText::new("No paired devices")
                .size(hint_size)
                .color(pal.text_muted),
        );
    }
    for device in &state.remote_devices {
        ui.horizontal(|ui| {
            if ui.button("Remove").clicked() {
                actions.push(SettingsPanelAction::RemoveRemoteDevice(device.id));
            }
            ui.label(&device.name);
            let paired = device.paired_at.with_timezone(&Local).format("%Y-%m-%d");
            ui.label(
                RichText::new(format!("paired {paired}"))
                    .size(hint_size)
                    .color(pal.text_muted),
            );
        });
    }
}
