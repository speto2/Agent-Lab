use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use crate::model::{AgentStatus, LinkKind, McpStatus, PermissionMode, Provider, RunStatus};

pub const THEME_SETTINGS_KEY: &str = "theme_config_json";
pub const APP_SETTINGS_KEY: &str = "app_settings_json";

pub const DEFAULT_COLOR_AGY: [u8; 3] = [92, 156, 230];
pub const DEFAULT_COLOR_CLAUDE: [u8; 3] = [217, 138, 78];
pub const DEFAULT_COLOR_HERMES: [u8; 3] = [207, 120, 176];
pub const DEFAULT_COLOR_RUNNING: [u8; 3] = [56, 193, 114];
pub const DEFAULT_COLOR_WARN: [u8; 3] = [214, 166, 64];
pub const DEFAULT_COLOR_ERROR: [u8; 3] = [214, 99, 99];
pub const DEFAULT_COLOR_HANDOFF: [u8; 3] = [155, 130, 219];

fn default_color_agy() -> [u8; 3] {
    DEFAULT_COLOR_AGY
}
fn default_color_claude() -> [u8; 3] {
    DEFAULT_COLOR_CLAUDE
}
fn default_color_hermes() -> [u8; 3] {
    DEFAULT_COLOR_HERMES
}
fn default_color_running() -> [u8; 3] {
    DEFAULT_COLOR_RUNNING
}
fn default_color_warn() -> [u8; 3] {
    DEFAULT_COLOR_WARN
}
fn default_color_error() -> [u8; 3] {
    DEFAULT_COLOR_ERROR
}
fn default_color_handoff() -> [u8; 3] {
    DEFAULT_COLOR_HANDOFF
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemeConfig {
    pub preset_name: String,
    pub canvas_bg: [u8; 3],
    pub pane_bg: [u8; 3],
    pub grid_color: [u8; 3],
    pub grid_intensity: f32,
    pub text_brightness: f32,
    pub show_grid_reticles: bool,
    /// Optional explicit brand accent override. When `None`, derived from `grid_color`.
    #[serde(default)]
    pub accent_color: Option<[u8; 3]>,
    #[serde(default = "default_color_agy")]
    pub color_agy: [u8; 3],
    #[serde(default = "default_color_claude")]
    pub color_claude: [u8; 3],
    #[serde(default = "default_color_hermes")]
    pub color_hermes: [u8; 3],
    #[serde(default = "default_color_running")]
    pub color_running: [u8; 3],
    #[serde(default = "default_color_warn")]
    pub color_warn: [u8; 3],
    #[serde(default = "default_color_error")]
    pub color_error: [u8; 3],
    #[serde(default = "default_color_handoff")]
    pub color_handoff: [u8; 3],
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum UiDensity {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

impl UiDensity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Standard => "Standard",
            Self::Comfortable => "Comfortable",
        }
    }

    pub fn all() -> [Self; 3] {
        [Self::Compact, Self::Standard, Self::Comfortable]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TypographyConfig {
    /// Base body & control font size in points (default 13.0, range 10.0..=20.0).
    pub ui_font_size: f32,
    /// Monospace / telemetry / section label font size (default 11.0, range 9.0..=18.0).
    pub mono_font_size: f32,
    /// Agent chat message text size (default 12.5, range 10.0..=22.0).
    pub chat_font_size: f32,
    /// Interactive terminal font size (default 13.0, range 9.0..=22.0).
    pub terminal_font_size: f32,
    /// Multiplier for 2D canvas labels (default 1.0, range 0.75..=1.60).
    pub canvas_font_scale: f32,
}

impl Default for TypographyConfig {
    fn default() -> Self {
        Self {
            ui_font_size: 13.0,
            mono_font_size: 11.0,
            chat_font_size: 12.5,
            terminal_font_size: 13.0,
            canvas_font_scale: 1.0,
        }
    }
}

impl TypographyConfig {
    pub fn ui_scale(&self) -> f32 {
        (self.ui_font_size / 13.0).clamp(0.75, 1.60)
    }

    pub fn mono_scale(&self) -> f32 {
        (self.mono_font_size / 11.0).clamp(0.80, 1.65)
    }

    pub fn scaled_ui(&self, base: f32) -> f32 {
        (base * self.ui_scale()).clamp(8.0, 28.0)
    }

    pub fn scaled_mono(&self, base: f32) -> f32 {
        (base * self.mono_scale()).clamp(8.0, 26.0)
    }

    pub fn scaled_canvas(&self, base: f32, zoom: f32, min: f32, max: f32) -> f32 {
        let s = self.canvas_font_scale.clamp(0.75, 1.60);
        (base * zoom * s).clamp(min * s, max * s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub typography: TypographyConfig,
    pub density: UiDensity,
    pub show_minimap: bool,
    pub show_canvas_hud: bool,
    pub sidebar_open_on_startup: bool,
    pub zoom_sensitivity: f32,
    pub low_power_idle: bool,
    pub session_idle_reset_enabled: bool,
    pub session_idle_reset_secs: u64,
    pub idle_reset_min_context_tokens: u64,
    pub auto_compact_enabled: bool,
    pub auto_compact_tokens: u64,
    pub max_chain_depth: u8,
    pub browser_cdp_host: String,
    pub browser_cdp_port: u16,
    pub browser_profile_dir: Option<PathBuf>,
    pub remote_enabled: bool,
    pub remote_port: u16,
    pub hermes_provider: String,
    #[serde(serialize_with = "only_a_valid_server")]
    pub hermes_server: String,
}

fn only_a_valid_server<S: serde::Serializer>(address: &str, out: S) -> Result<S::Ok, S::Error> {
    let is_valid = crate::runtime::hermes_server::server_endpoint(address).is_ok();
    out.serialize_str(if is_valid { address } else { "" })
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            typography: TypographyConfig::default(),
            density: UiDensity::Standard,
            show_minimap: true,
            show_canvas_hud: true,
            sidebar_open_on_startup: true,
            zoom_sensitivity: 1.0,
            low_power_idle: false,
            session_idle_reset_enabled: true,
            session_idle_reset_secs: 300,
            idle_reset_min_context_tokens: 30_000,
            auto_compact_enabled: true,
            auto_compact_tokens: 400_000,
            max_chain_depth: crate::overseer::guard::DEFAULT_MAX_CHAIN_DEPTH,
            browser_cdp_host: crate::runtime::browser::DEFAULT_CDP_HOST.to_string(),
            browser_cdp_port: crate::runtime::browser::DEFAULT_CDP_PORT,
            browser_profile_dir: None,
            remote_enabled: false,
            remote_port: crate::remote::DEFAULT_REMOTE_PORT,
            hermes_provider: String::new(),
            hermes_server: String::new(),
        }
    }
}

impl AppSettings {
    pub fn stored_in(store: &crate::db::Store) -> Self {
        store
            .get_setting(APP_SETTINGS_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn try_browser_mcp(&self) -> Result<crate::runtime::browser::BrowserMcp, String> {
        crate::runtime::browser::BrowserMcp::try_new(
            &self.browser_cdp_host,
            self.browser_cdp_port,
            self.browser_profile_dir.clone(),
        )
    }

    pub fn browser_mcp_raw(&self) -> crate::runtime::browser::BrowserMcp {
        crate::runtime::browser::BrowserMcp::from_raw(
            &self.browser_cdp_host,
            self.browser_cdp_port,
            self.browser_profile_dir.clone(),
        )
    }

    pub fn session_policy(&self) -> crate::runtime::protocol::SessionPolicy {
        crate::runtime::protocol::SessionPolicy {
            idle_reset_secs: if self.session_idle_reset_enabled {
                self.session_idle_reset_secs
            } else {
                0
            },
            min_context_tokens: self.idle_reset_min_context_tokens,
            auto_compact_tokens: if self.auto_compact_enabled {
                self.auto_compact_tokens
            } else {
                0
            },
        }
    }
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
            accent_color: None,
            color_agy: DEFAULT_COLOR_AGY,
            color_claude: DEFAULT_COLOR_CLAUDE,
            color_hermes: DEFAULT_COLOR_HERMES,
            color_running: DEFAULT_COLOR_RUNNING,
            color_warn: DEFAULT_COLOR_WARN,
            color_error: DEFAULT_COLOR_ERROR,
            color_handoff: DEFAULT_COLOR_HANDOFF,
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
            accent_color: None,
            color_agy: DEFAULT_COLOR_AGY,
            color_claude: DEFAULT_COLOR_CLAUDE,
            color_hermes: DEFAULT_COLOR_HERMES,
            color_running: DEFAULT_COLOR_RUNNING,
            color_warn: DEFAULT_COLOR_WARN,
            color_error: DEFAULT_COLOR_ERROR,
            color_handoff: DEFAULT_COLOR_HANDOFF,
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
            accent_color: None,
            color_agy: DEFAULT_COLOR_AGY,
            color_claude: DEFAULT_COLOR_CLAUDE,
            color_hermes: DEFAULT_COLOR_HERMES,
            color_running: DEFAULT_COLOR_RUNNING,
            color_warn: DEFAULT_COLOR_WARN,
            color_error: DEFAULT_COLOR_ERROR,
            color_handoff: DEFAULT_COLOR_HANDOFF,
        }
    }

    /// Reset only the semantic & accent color overrides to defaults while preserving surfaces/grid.
    pub fn reset_semantic_colors(&mut self) {
        self.accent_color = None;
        self.color_agy = DEFAULT_COLOR_AGY;
        self.color_claude = DEFAULT_COLOR_CLAUDE;
        self.color_hermes = DEFAULT_COLOR_HERMES;
        self.color_running = DEFAULT_COLOR_RUNNING;
        self.color_warn = DEFAULT_COLOR_WARN;
        self.color_error = DEFAULT_COLOR_ERROR;
        self.color_handoff = DEFAULT_COLOR_HANDOFF;
    }

    /// Effective brand accent as `[u8; 3]` for color pickers.
    pub fn effective_accent_rgb(&self) -> [u8; 3] {
        if let Some(c) = self.accent_color {
            c
        } else {
            let c = blend(rgb(self.grid_color), Color32::from_rgb(76, 198, 128), 0.35);
            [c.r(), c.g(), c.b()]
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

        // Accent brand color anchored gently to grid hue unless explicitly overridden
        let accent_brand = self
            .accent_color
            .map(rgb)
            .unwrap_or_else(|| blend(grid, Color32::from_rgb(76, 198, 128), 0.35));

        // Semantic tokens tuned for dark-adapted eyes (clear hue separation, no neon glare)
        let color_agy = rgb(self.color_agy);
        let color_claude = rgb(self.color_claude);
        let color_hermes = rgb(self.color_hermes);
        let color_idle = Color32::from_rgb(104, 119, 112);
        let color_thinking = Color32::from_rgb(79, 168, 200);
        let color_running = rgb(self.color_running);
        let color_warn = rgb(self.color_warn);
        let color_error = rgb(self.color_error);
        let color_handoff = rgb(self.color_handoff);

        // Chat message card tints derived from pane_bg + semantic hue
        let msg_user_bg = blend(pane, color_agy, 0.08);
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
            color_hermes,
            color_idle,
            color_thinking,
            color_running,
            color_warn,
            color_error,
            color_handoff,
            msg_user_bg,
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
    pub color_hermes: Color32,
    pub color_idle: Color32,
    pub color_thinking: Color32,
    pub color_running: Color32,
    pub color_warn: Color32,
    pub color_error: Color32,
    pub color_handoff: Color32,
    pub msg_user_bg: Color32,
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

static ACTIVE_PALETTE: OnceLock<RwLock<ThemePalette>> = OnceLock::new();
static ACTIVE_SETTINGS: OnceLock<RwLock<AppSettings>> = OnceLock::new();

fn palette_lock() -> &'static RwLock<ThemePalette> {
    ACTIVE_PALETTE.get_or_init(|| RwLock::new(ThemeConfig::default().to_palette()))
}

fn settings_lock() -> &'static RwLock<AppSettings> {
    ACTIVE_SETTINGS.get_or_init(|| RwLock::new(AppSettings::default()))
}

pub fn palette() -> ThemePalette {
    *palette_lock().read().unwrap_or_else(|e| e.into_inner())
}

pub fn app_settings() -> AppSettings {
    settings_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn quota_bar_color(rem_pct: f32, pal: &ThemePalette) -> Color32 {
    if rem_pct > 35.0 {
        pal.color_running
    } else if rem_pct > 15.0 {
        pal.color_warn
    } else {
        pal.color_error
    }
}

pub fn typography() -> TypographyConfig {
    app_settings().typography
}

pub fn apply_theme(ctx: &egui::Context, config: &ThemeConfig) {
    let settings = app_settings();
    apply_all(ctx, config, &settings);
}

pub fn apply_all(ctx: &egui::Context, config: &ThemeConfig, settings: &AppSettings) {
    let p = config.to_palette();
    if let Ok(mut guard) = palette_lock().write() {
        *guard = p;
    }
    if let Ok(mut guard) = settings_lock().write() {
        *guard = settings.clone();
    }

    let mut style = (*ctx.style()).clone();
    let (item_spacing, button_padding, window_margin) = match settings.density {
        UiDensity::Compact => (egui::vec2(5.0, 3.5), egui::vec2(6.0, 2.5), 7),
        UiDensity::Standard => (egui::vec2(7.0, 5.0), egui::vec2(8.0, 3.5), 10),
        UiDensity::Comfortable => (egui::vec2(9.0, 7.0), egui::vec2(11.0, 5.0), 13),
    };
    style.spacing.item_spacing = item_spacing;
    style.spacing.button_padding = button_padding;
    style.spacing.window_margin = egui::Margin::same(window_margin);

    let ui_sz = settings.typography.ui_font_size.clamp(10.0, 20.0);
    let mono_sz = settings.typography.mono_font_size.clamp(9.0, 18.0);
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new((ui_sz * 0.82).clamp(8.5, 16.0), FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(ui_sz, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(ui_sz, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new((ui_sz * 1.38).clamp(13.0, 28.0), FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(mono_sz, FontFamily::Monospace),
    );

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
        Provider::Hermes => pal.color_hermes,
        Provider::Unsupported => pal.text_muted,
    }
}

pub fn status_color(s: &AgentStatus) -> Color32 {
    let pal = palette();
    match s {
        AgentStatus::Idle | AgentStatus::Waiting { .. } => pal.color_idle,
        AgentStatus::Thinking | AgentStatus::Loading { .. } => pal.color_thinking,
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
    let size = typography().scaled_mono(10.5);
    egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, color.linear_multiply(0.68)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(size).strong());
        });
}
