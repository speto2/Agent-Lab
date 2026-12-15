use eframe::egui::{self, Color32, CornerRadius, Stroke};
use serde::{Deserialize, Serialize};
use std::sync::{OnceLock, RwLock};

use crate::model::{AgentStatus, LinkKind, McpStatus, PermissionMode, Provider, RunStatus};

pub const THEME_SETTINGS_KEY: &str = "theme_config_json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemeConfig {
    pub preset_name: String,
    pub canvas_bg: [u8; 3],
    pub pane_bg: [u8; 3],
    pub grid_color: [u8; 3],
    pub grid_intensity: f32,
    pub text_brightness: f32,
    pub show_grid_reticles: bool,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self::observatory_void()
    }
}

impl ThemeConfig {
    /// Observatory Star-Chart (Default): void black main window & panes,
    /// calibrated low-glare terminal green grid, soft starlight-ash text.
    pub fn observatory_void() -> Self {
        Self {
            preset_name: "Observatory Void".to_string(),
            canvas_bg: [0, 0, 0],
            pane_bg: [0, 0, 0],
            grid_color: [28, 178, 86],
            grid_intensity: 0.36,
            text_brightness: 0.74,
            show_grid_reticles: true,
        }
    }

    /// Phosphor CRT: slightly brighter emerald grid & crisp green-tinted pane surface.
    pub fn phosphor_crt() -> Self {
        Self {
            preset_name: "Phosphor CRT".to_string(),
            canvas_bg: [0, 0, 0],
            pane_bg: [2, 6, 3],
            grid_color: [34, 214, 96],
            grid_intensity: 0.48,
            text_brightness: 0.78,
            show_grid_reticles: true,
        }
    }

    /// Classic Blueprint: legacy dark blue-slate look for users who want to switch back.
    pub fn classic_blueprint() -> Self {
        Self {
            preset_name: "Classic Blueprint".to_string(),
            canvas_bg: [13, 18, 27],
            pane_bg: [19, 26, 38],
            grid_color: [56, 110, 165],
            grid_intensity: 0.34,
            text_brightness: 0.84,
            show_grid_reticles: false,
        }
    }

    pub fn presets() -> [Self; 3] {
        [
            Self::observatory_void(),
            Self::phosphor_crt(),
            Self::classic_blueprint(),
        ]
    }

    pub fn to_palette(&self) -> ThemePalette {
        let canvas = rgb(self.canvas_bg);
        let pane = rgb(self.pane_bg);
        let grid = rgb(self.grid_color);
        let gi = self.grid_intensity.clamp(0.0, 1.0);
        let tb = self.text_brightness.clamp(0.45, 0.96);

        // Subtle surface elevation steps above pane_bg so void black stays void black
        // while Lab rooms, headers, and input wells remain legible through hairlines.
        let bg_lab = lift_surface(pane, grid, 6, 0.04);
        let bg_lab_header = lift_surface(pane, grid, 12, 0.07);
        let bg_station = lift_surface(pane, grid, 8, 0.05);
        let bg_pad = lift_surface(pane, grid, 10, 0.06);
        let bg_input = lift_surface(pane, grid, 5, 0.03);
        let bg_widget_inactive = lift_surface(pane, grid, 14, 0.08);
        let bg_widget_hover = lift_surface(pane, grid, 24, 0.14);
        let bg_widget_active = lift_surface(pane, grid, 34, 0.20);

        // Hairline borders subtly tinted from the grid hue
        let border_subtle = blend(lift_surface(pane, grid, 26, 0.0), grid, 0.16);
        let border_strong = blend(lift_surface(pane, grid, 40, 0.0), grid, 0.28);

        // Grid luminance calibrated to avoid glare over void black
        let bg_grid_minor = blend(canvas, grid, gi * 0.32);
        let bg_grid_major = blend(canvas, grid, gi * 0.66);
        let bg_grid_reticle = blend(canvas, grid, (gi * 1.12).min(0.88));

        // Low-glare starlight-ash text scaled by text_brightness
        // At default tb = 0.74: primary ~= #B4C0B7 (~10.8:1 on #000), muted ~= #6E7E74 (~4.9:1 on #000)
        let primary_base = Color32::from_rgb(240, 250, 243);
        let secondary_base = Color32::from_rgb(194, 210, 199);
        let muted_base = Color32::from_rgb(148, 170, 156);

        let text_primary = scale_color(primary_base, tb);
        let text_secondary = scale_color(secondary_base, (tb * 0.96).clamp(0.42, 0.94));
        let text_muted = scale_color(muted_base, (tb * 0.95).clamp(0.46, 0.92));

        // Accent brand color anchored gently to grid hue (clamped to comfortable brightness)
        let accent_brand = blend(grid, Color32::from_rgb(76, 198, 128), 0.35);

        // Semantic tokens tuned for dark-adapted eyes (clear hue separation, no neon glare)
        let color_agy = Color32::from_rgb(92, 156, 230);
        let color_claude = Color32::from_rgb(217, 138, 78);
        let color_idle = Color32::from_rgb(104, 119, 112);
        let color_thinking = Color32::from_rgb(79, 168, 200);
        let color_running = Color32::from_rgb(56, 193, 114);
        let color_warn = Color32::from_rgb(214, 166, 64);
        let color_error = Color32::from_rgb(214, 99, 99);
        let color_handoff = Color32::from_rgb(155, 130, 219);

        // Chat message card tints derived from pane_bg + semantic hue
        let msg_user_bg = blend(pane, color_agy, 0.08);
        let msg_assistant_bg = lift_surface(pane, grid, 7, 0.04);
        let msg_handoff_bg = blend(pane, color_handoff, 0.09);
        let msg_system_bg = blend(pane, color_error, 0.09);

        ThemePalette {
            bg_canvas: canvas,
            bg_grid_minor,
            bg_grid_major,
            bg_grid_reticle,
            bg_panel: pane,
            bg_lab,
            bg_lab_header,
            bg_station,
            bg_pad,
            bg_input,
            bg_widget_inactive,
            bg_widget_hover,
            bg_widget_active,
            border_subtle,
            border_strong,
            text_primary,
            text_secondary,
            text_muted,
            accent_brand,
            color_agy,
            color_claude,
            color_idle,
            color_thinking,
            color_running,
            color_warn,
            color_error,
            color_handoff,
            msg_user_bg,
            msg_assistant_bg,
            msg_handoff_bg,
            msg_system_bg,
            show_grid_reticles: self.show_grid_reticles,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub bg_canvas: Color32,
    pub bg_grid_minor: Color32,
    pub bg_grid_major: Color32,
    pub bg_grid_reticle: Color32,
    pub bg_panel: Color32,
    pub bg_lab: Color32,
    pub bg_lab_header: Color32,
    pub bg_station: Color32,
    pub bg_pad: Color32,
    pub bg_input: Color32,
    pub bg_widget_inactive: Color32,
    pub bg_widget_hover: Color32,
    pub bg_widget_active: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent_brand: Color32,
    pub color_agy: Color32,
    pub color_claude: Color32,
    pub color_idle: Color32,
    pub color_thinking: Color32,
    pub color_running: Color32,
    pub color_warn: Color32,
    pub color_error: Color32,
    pub color_handoff: Color32,
    pub msg_user_bg: Color32,
    pub msg_assistant_bg: Color32,
    pub msg_handoff_bg: Color32,
    pub msg_system_bg: Color32,
    pub show_grid_reticles: bool,
}

// Calibrated lab & avatar accents (legible on void black without glare)
pub const LAB_ACCENT_PALETTE: [[u8; 3]; 6] = [
    [56, 193, 114],  // Terminal Emerald
    [79, 168, 200],  // Observatory Cyan
    [155, 130, 219], // Nebula Violet
    [217, 138, 78],  // Copper Amber
    [208, 110, 156], // Dusty Rose
    [116, 138, 218], // Deep Indigo
];

pub const AVATAR_COLOR_PALETTE: [[u8; 3]; 8] = [
    [92, 156, 230],
    [217, 138, 78],
    [56, 193, 114],
    [155, 130, 219],
    [208, 110, 156],
    [214, 176, 68],
    [64, 184, 168],
    [136, 152, 144],
];

static ACTIVE_CONFIG: OnceLock<RwLock<ThemeConfig>> = OnceLock::new();
static ACTIVE_PALETTE: OnceLock<RwLock<ThemePalette>> = OnceLock::new();

fn config_lock() -> &'static RwLock<ThemeConfig> {
    ACTIVE_CONFIG.get_or_init(|| RwLock::new(ThemeConfig::default()))
}

fn palette_lock() -> &'static RwLock<ThemePalette> {
    ACTIVE_PALETTE.get_or_init(|| RwLock::new(ThemeConfig::default().to_palette()))
}

pub fn palette() -> ThemePalette {
    *palette_lock().read().unwrap_or_else(|e| e.into_inner())
}

pub fn active_config() -> ThemeConfig {
    config_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn apply_theme(ctx: &egui::Context, config: &ThemeConfig) {
    let p = config.to_palette();
    if let Ok(mut guard) = config_lock().write() {
        *guard = config.clone();
    }
    if let Ok(mut guard) = palette_lock().write() {
        *guard = p;
    }

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(7.0, 5.0);
    style.spacing.button_padding = egui::vec2(8.0, 3.5);
    style.spacing.window_margin = egui::Margin::same(10);

    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(p.text_primary);
    visuals.window_fill = p.bg_panel;
    visuals.panel_fill = p.bg_panel;
    visuals.faint_bg_color = p.bg_lab;
    visuals.extreme_bg_color = p.bg_input;
    visuals.window_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.window_corner_radius = CornerRadius::same(5);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 180),
    };

    visuals.widgets.noninteractive.bg_fill = p.bg_panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.bg_lab;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    visuals.widgets.inactive.bg_fill = p.bg_widget_inactive;
    visuals.widgets.inactive.weak_bg_fill = p.bg_lab;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = p.bg_widget_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_widget_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    visuals.widgets.active.bg_fill = p.bg_widget_active;
    visuals.widgets.active.weak_bg_fill = p.bg_widget_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent_brand);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    visuals.widgets.open.bg_fill = p.bg_widget_hover;
    visuals.widgets.open.weak_bg_fill = p.bg_widget_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent_brand.linear_multiply(0.8));
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(4);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(
        p.accent_brand.r(),
        p.accent_brand.g(),
        p.accent_brand.b(),
        48,
    );
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent_brand);
    visuals.hyperlink_color = p.color_thinking;
    visuals.warn_fg_color = p.color_warn;
    visuals.error_fg_color = p.color_error;

    style.visuals = visuals;
    ctx.set_style(style);
}

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgb(
        (a.r() as f32 * inv + b.r() as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (a.g() as f32 * inv + b.g() as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (a.b() as f32 * inv + b.b() as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    )
}

fn lift_surface(base: Color32, tint: Color32, delta: u8, tint_mix: f32) -> Color32 {
    let lifted = Color32::from_rgb(
        base.r().saturating_add(delta),
        base.g().saturating_add(delta),
        base.b().saturating_add(delta),
    );
    blend(lifted, tint, tint_mix)
}

fn scale_color(c: Color32, factor: f32) -> Color32 {
    let f = factor.clamp(0.0, 1.0);
    Color32::from_rgb(
        (c.r() as f32 * f).round().clamp(0.0, 255.0) as u8,
        (c.g() as f32 * f).round().clamp(0.0, 255.0) as u8,
        (c.b() as f32 * f).round().clamp(0.0, 255.0) as u8,
    )
}

pub fn provider_color(p: Provider) -> Color32 {
    let pal = palette();
    match p {
        Provider::Agy => pal.color_agy,
        Provider::Claude => pal.color_claude,
    }
}

pub fn status_color(s: &AgentStatus) -> Color32 {
    let pal = palette();
    match s {
        AgentStatus::Idle => pal.color_idle,
        AgentStatus::Thinking => pal.color_thinking,
        AgentStatus::RunningTool { .. } => pal.color_running,
        AgentStatus::NeedsApproval { .. } => pal.color_warn,
        AgentStatus::Error(_) => pal.color_error,
    }
}

pub fn mcp_status_color(s: McpStatus) -> Color32 {
    let pal = palette();
    match s {
        McpStatus::Connected => pal.color_running,
        McpStatus::NeedsAuth => pal.color_warn,
        McpStatus::Disabled => pal.color_idle,
        McpStatus::Unknown => pal.color_thinking,
    }
}

pub fn link_color(k: LinkKind) -> Color32 {
    let pal = palette();
    match k {
        LinkKind::Manual => pal.color_thinking,
        LinkKind::SharedFolder => pal.color_running,
        LinkKind::WorkflowHandoff => pal.color_handoff,
        LinkKind::Overseer => rgb(crate::model::COMMAND_LAB_ACCENT),
    }
}

pub fn permission_color(m: PermissionMode) -> Color32 {
    let pal = palette();
    match m {
        PermissionMode::Plan => pal.color_thinking,
        PermissionMode::AcceptEdits => pal.color_running,
        PermissionMode::Auto => pal.color_handoff,
        PermissionMode::Sandbox => Color32::from_rgb(64, 184, 168),
        PermissionMode::Bypass => pal.color_warn,
    }
}

pub fn run_status_color(s: RunStatus) -> Color32 {
    let pal = palette();
    match s {
        RunStatus::Queued => pal.color_idle,
        RunStatus::Running => pal.color_thinking,
        RunStatus::Succeeded => pal.color_running,
        RunStatus::Failed => pal.color_error,
        RunStatus::Cancelled => pal.color_warn,
    }
}

pub fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26);
    egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, color.linear_multiply(0.68)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(10.5).strong());
        });
}
