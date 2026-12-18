use eframe::egui::{self, CornerRadius, RichText, Stroke};

use crate::ui::theme::{self, AppSettings, ThemeConfig, TypographyConfig, UiDensity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Theme,
    Typography,
    Workspace,
}

impl SettingsTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "Theme & Colors",
            Self::Typography => "Typography",
            Self::Workspace => "Workspace",
        }
    }

    pub fn all() -> [Self; 3] {
        [Self::Theme, Self::Typography, Self::Workspace]
    }
}

#[derive(Debug, Clone, Default)]
pub struct SettingsPanelState {
    pub tab: SettingsTab,
}

#[derive(Debug, Clone)]
pub enum SettingsPanelAction {
    UpdateTheme(ThemeConfig),
    UpdateAppSettings(AppSettings),
    SetSchedulerEnabled(bool),
    SetGlobalAutoWatch(bool),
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
                .add(
                    egui::Slider::new(&mut config.grid_intensity, 0.0..=0.85).fixed_decimals(2),
                )
                .changed()
            {
                config.preset_name = "Custom".to_string();
                *changed = true;
            }
            ui.end_row();

            ui.label("Text Brightness");
            if ui
                .add(
                    egui::Slider::new(&mut config.text_brightness, 0.50..=0.95)
                        .fixed_decimals(2),
                )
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
            if ui.color_edit_button_srgb(&mut config.color_claude).changed() {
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

#[allow(clippy::too_many_arguments)]
fn show_workspace_tab(
    ui: &mut egui::Ui,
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
        RichText::new("Lowers idle repaint rate (10 fps) during quiet overnight Night Shift sessions.")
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
            .checkbox(&mut settings.session_idle_reset_enabled, "Idle session reset")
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
            let mut depth = settings.max_chain_depth.clamp(1, 20);
            if ui
                .add(egui::Slider::new(&mut depth, 1..=20))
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
}
