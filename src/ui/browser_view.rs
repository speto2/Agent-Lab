use chrono::Local;
use eframe::egui::{
    self, Color32, CornerRadius, RichText, Stroke, TextureHandle, TextureOptions, Vec2,
};
use std::sync::Arc;
use uuid::Uuid;

use crate::model::{ActivityEntry, StationKind};
use crate::runtime::browser::{DEFAULT_CDP_HOST, DEFAULT_CDP_PORT};
use crate::runtime::cdp::{format_endpoint, BrowserConnectionStatus, BrowserTarget};
use crate::ui::agent_window::AgentWindowAction;
use crate::ui::theme;

#[derive(Clone)]
pub struct BrowserViewState {
    pub selected_target_id: Option<String>,
    pub follow_agent: bool,
    pub paused: bool,
    pub texture: Option<TextureHandle>,
    pub pending_image: Option<Arc<egui::ColorImage>>,
    pub last_url: String,
    pub last_title: String,
    pub last_error: Option<String>,
    pub status: BrowserConnectionStatus,
    pub targets: Vec<BrowserTarget>,
    pub endpoint_display: String,
    pub launch_command: Result<String, String>,
    pub active_watcher_owner: Option<String>,
}

impl Default for BrowserViewState {
    fn default() -> Self {
        Self {
            selected_target_id: None,
            follow_agent: true,
            paused: false,
            texture: None,
            pending_image: None,
            last_url: String::new(),
            last_title: String::new(),
            last_error: None,
            status: BrowserConnectionStatus::Disconnected {
                reason: "Not connected to Chrome".to_string(),
            },
            targets: Vec::new(),
            endpoint_display: format_endpoint(DEFAULT_CDP_HOST, DEFAULT_CDP_PORT),
            launch_command: Ok(String::new()),
            active_watcher_owner: None,
        }
    }
}

impl std::fmt::Debug for BrowserViewState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserViewState")
            .field("selected_target_id", &self.selected_target_id)
            .field("follow_agent", &self.follow_agent)
            .field("paused", &self.paused)
            .field("has_texture", &self.texture.is_some())
            .field("has_pending_image", &self.pending_image.is_some())
            .field("last_url", &self.last_url)
            .field("last_title", &self.last_title)
            .field("last_error", &self.last_error)
            .field("status", &self.status)
            .field("target_count", &self.targets.len())
            .field("endpoint_display", &self.endpoint_display)
            .field("active_watcher_owner", &self.active_watcher_owner)
            .finish()
    }
}

impl BrowserViewState {
    pub fn drop_texture(&mut self) {
        self.texture = None;
        self.pending_image = None;
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.status, BrowserConnectionStatus::Connected { .. })
    }
}

pub fn filter_browser_action_log(activities: &[ActivityEntry]) -> Vec<&ActivityEntry> {
    activities
        .iter()
        .filter(|entry| entry.station == Some(StationKind::ToolBrowser))
        .collect()
}

pub fn format_target_label(target: &BrowserTarget) -> String {
    let raw = if !target.title.trim().is_empty() {
        target.title.trim()
    } else if !target.url.trim().is_empty() {
        target.url.trim()
    } else {
        target.target_id.as_str()
    };
    let mut out = String::new();
    for (idx, ch) in raw.chars().enumerate() {
        if idx >= 44 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub fn show_browser_tab(
    ui: &mut egui::Ui,
    agent_id: Uuid,
    view: &mut BrowserViewState,
    activities: &[ActivityEntry],
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();

    if let Some(img) = view.pending_image.take() {
        if let Some(tex) = view.texture.as_mut() {
            tex.set(img, TextureOptions::LINEAR);
        } else {
            view.texture = Some(ui.ctx().load_texture(
                format!("browser_frame_{agent_id}"),
                img,
                TextureOptions::LINEAR,
            ));
        }
    }

    let (status_color, status_text) = match &view.status {
        BrowserConnectionStatus::Connected { endpoint } => {
            (pal.color_running, format!("Connected · {endpoint}"))
        }
        BrowserConnectionStatus::Connecting { endpoint } => {
            (pal.color_warn, format!("Connecting · {endpoint}"))
        }
        BrowserConnectionStatus::Disconnected { .. } => (
            pal.color_error,
            format!("Disconnected · {}", view.endpoint_display),
        ),
    };

    egui::Frame::NONE
        .fill(pal.bg_lab_header)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let (dot_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 3.5, status_color);

                ui.label(
                    RichText::new(&status_text)
                        .monospace()
                        .size(typo.scaled_mono(10.0))
                        .color(status_color),
                );

                theme::pill(ui, "VIEW-ONLY", pal.text_muted);

                if view.paused {
                    theme::pill(ui, "PAUSED", pal.color_warn);
                }
            });

            ui.add_space(4.0);

            ui.horizontal_wrapped(|ui| {
                let current_label = view
                    .selected_target_id
                    .as_deref()
                    .and_then(|id| view.targets.iter().find(|t| t.target_id == id))
                    .map(format_target_label)
                    .unwrap_or_else(|| {
                        if view.targets.is_empty() {
                            "No open tabs".to_string()
                        } else {
                            "Auto (active tab)".to_string()
                        }
                    });

                egui::ComboBox::from_id_salt(("browser_target_picker", agent_id))
                    .selected_text(
                        RichText::new(current_label)
                            .monospace()
                            .size(typo.scaled_mono(10.0)),
                    )
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        let is_auto = view.selected_target_id.is_none();
                        if ui.selectable_label(is_auto, "Auto (active tab)").clicked() {
                            view.selected_target_id = None;
                            view.last_error = None;
                            actions.push(AgentWindowAction::BrowserSelectTarget {
                                agent_id,
                                target_id: None,
                            });
                        }
                        for target in &view.targets {
                            let selected =
                                view.selected_target_id.as_deref() == Some(target.target_id.as_str());
                            let label = format_target_label(target);
                            if ui.selectable_label(selected, label).clicked() {
                                view.selected_target_id = Some(target.target_id.clone());
                                view.last_error = None;
                                actions.push(AgentWindowAction::BrowserSelectTarget {
                                    agent_id,
                                    target_id: Some(target.target_id.clone()),
                                });
                            }
                        }
                    });

                let mut follow = view.follow_agent;
                if ui
                    .checkbox(
                        &mut follow,
                        RichText::new("Follow agent")
                            .monospace()
                            .size(typo.scaled_mono(10.0))
                            .color(pal.text_secondary),
                    )
                    .on_hover_text(
                        "Automatically follows a tab whose URL or title changes when this agent is the only agent running a browser tool call. When multiple agents use Chrome concurrently, the last tab assignment is kept.",
                    )
                    .changed()
                {
                    view.follow_agent = follow;
                    actions.push(AgentWindowAction::BrowserSetFollow { agent_id, follow });
                }

                let pause_label = if view.paused { "Resume" } else { "Pause" };
                if ui
                    .button(
                        RichText::new(pause_label)
                            .monospace()
                            .size(typo.scaled_mono(10.0)),
                    )
                    .on_hover_text("Pause or resume live screencast frames")
                    .clicked()
                {
                    view.paused = !view.paused;
                    actions.push(AgentWindowAction::BrowserSetPaused {
                        agent_id,
                        paused: view.paused,
                    });
                }
            });
        });

    let active_target = view
        .selected_target_id
        .as_deref()
        .and_then(|id| view.targets.iter().find(|t| t.target_id == id))
        .or_else(|| view.targets.first());
    let display_title = active_target
        .map(|t| t.title.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(view.last_title.as_str());
    let display_url = active_target
        .map(|t| t.url.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(view.last_url.as_str());

    if !display_title.is_empty() || !display_url.is_empty() {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(pal.bg_panel)
            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if !display_title.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(display_title)
                                .size(typo.scaled_ui(11.0))
                                .strong()
                                .color(pal.text_primary),
                        )
                        .truncate(),
                    );
                }
                if !display_url.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(display_url)
                                .monospace()
                                .size(typo.scaled_mono(9.5))
                                .color(pal.text_muted),
                        )
                        .truncate(),
                    );
                }
            });
    }

    if let Some(err_msg) = view.last_error.clone() {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(
                pal.color_warn.r(),
                pal.color_warn.g(),
                pal.color_warn.b(),
                22,
            ))
            .stroke(Stroke::new(1.0_f32, pal.color_warn.linear_multiply(0.7)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(err_msg)
                            .size(typo.scaled_ui(10.5))
                            .color(pal.color_warn),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Dismiss").clicked() {
                            view.last_error = None;
                        }
                    });
                });
            });
    }

    ui.add_space(6.0);

    let browser_actions = filter_browser_action_log(activities);
    egui::TopBottomPanel::bottom(ui.id().with(("browser_log_panel", agent_id)))
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show_inside(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("BROWSER ACTION LOG")
                        .monospace()
                        .size(typo.scaled_mono(9.5))
                        .strong()
                        .color(pal.text_muted),
                );
                ui.label(
                    RichText::new(format!("({})", browser_actions.len()))
                        .monospace()
                        .size(typo.scaled_mono(9.5))
                        .color(pal.text_muted),
                );
            });
            ui.add_space(3.0);

            egui::Frame::NONE
                .fill(pal.bg_panel)
                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt(("browser_action_log", agent_id))
                        .max_height(115.0)
                        .show(ui, |ui| {
                            if browser_actions.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "No browser tool calls recorded for this agent yet.",
                                    )
                                    .monospace()
                                    .size(typo.scaled_mono(10.0))
                                    .color(pal.text_muted),
                                );
                            } else {
                                for entry in browser_actions.iter().rev() {
                                    let ts =
                                        entry.timestamp.with_timezone(&Local).format("%H:%M:%S");
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{ts}"))
                                                .monospace()
                                                .size(typo.scaled_mono(9.5))
                                                .color(pal.text_muted),
                                        );
                                        ui.label(
                                            RichText::new(&entry.kind)
                                                .monospace()
                                                .size(typo.scaled_mono(9.5))
                                                .strong()
                                                .color(pal.color_agy),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.detail)
                                                    .monospace()
                                                    .size(typo.scaled_mono(9.5))
                                                    .color(pal.text_secondary),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            }
                        });
                });
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show_inside(ui, |ui| {
            let viewport_height = ui.available_height().max(80.0);
            egui::Frame::NONE
                .fill(pal.bg_canvas)
                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.set_min_height((viewport_height - 12.0).max(60.0));

            if let Some(ref owner_name) = view.active_watcher_owner {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Live watch is active in {owner_name}'s Browser tab"
                        ))
                        .size(typo.scaled_ui(12.5))
                        .strong()
                        .color(pal.color_warn),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Only one Browser tab streams live Chrome frames at a time to avoid competing CDP screencasts.",
                        )
                        .size(typo.scaled_ui(10.5))
                        .color(pal.text_secondary),
                    );
                    ui.add_space(8.0);
                    if ui
                        .button(
                            RichText::new("Switch live watch here")
                                .monospace()
                                .size(typo.scaled_mono(10.5)),
                        )
                        .clicked()
                    {
                        actions.push(AgentWindowAction::BrowserTakeWatch(agent_id));
                    }
                });
            } else if let Some(ref tex) = view.texture {
                if let BrowserConnectionStatus::Disconnected { ref reason } = view.status {
                    ui.label(
                        RichText::new(format!("Connection lost (showing last frame): {reason}"))
                            .monospace()
                            .size(typo.scaled_mono(9.5))
                            .color(pal.color_error),
                    );
                    ui.add_space(4.0);
                }
                let tex_size = tex.size_vec2();
                let avail_w = ui.available_width().max(1.0);
                let avail_h = (viewport_height - 16.0).max(80.0);
                let scale = if tex_size.x > 0.0 && tex_size.y > 0.0 {
                    (avail_w / tex_size.x).min(avail_h / tex_size.y).min(1.0)
                } else {
                    1.0
                };
                let draw_size = Vec2::new(
                    (tex_size.x * scale).max(1.0),
                    (tex_size.y * scale).max(1.0),
                );
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Image::from_texture(tex).fit_to_exact_size(draw_size));
                });
            } else {
                match &view.status {
                    BrowserConnectionStatus::Disconnected { reason } => {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("Chrome CDP not connected")
                                    .size(typo.scaled_ui(12.5))
                                    .strong()
                                    .color(pal.color_error),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(reason)
                                    .monospace()
                                    .size(typo.scaled_mono(10.0))
                                    .color(pal.text_secondary),
                            );
                            ui.add_space(8.0);
                            match &view.launch_command {
                                Ok(cmd) if !cmd.is_empty() => {
                                    ui.label(
                                        RichText::new(
                                            "Launch Chrome with a dedicated remote-debugging profile:",
                                        )
                                        .size(typo.scaled_ui(10.5))
                                        .color(pal.text_muted),
                                    );
                                    ui.add_space(4.0);
                                    let mut cmd_copy = cmd.clone();
                                    ui.add(
                                        egui::TextEdit::multiline(&mut cmd_copy)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(2)
                                            .interactive(false),
                                    );
                                    ui.add_space(4.0);
                                    if ui
                                        .button(
                                            RichText::new("Copy Chrome launch command")
                                                .monospace()
                                                .size(typo.scaled_mono(10.0)),
                                        )
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(cmd.clone());
                                    }
                                }
                                Err(err) => {
                                    ui.label(
                                        RichText::new(format!("Invalid browser endpoint: {err}"))
                                            .monospace()
                                            .size(typo.scaled_mono(10.0))
                                            .color(pal.color_error),
                                    );
                                }
                                _ => {}
                            }
                        });
                    }
                    BrowserConnectionStatus::Connecting { endpoint } => {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(format!("Connecting to Chrome CDP at {endpoint}…"))
                                    .monospace()
                                    .size(typo.scaled_mono(10.5))
                                    .color(pal.color_warn),
                            );
                        });
                    }
                    BrowserConnectionStatus::Connected { .. } => {
                        let msg = if view.targets.is_empty() {
                            "Connected to Chrome — no open page tabs yet."
                        } else {
                            "Connected to Chrome — waiting for first screencast frame…"
                        };
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(msg)
                                    .monospace()
                                    .size(typo.scaled_mono(10.5))
                                    .color(pal.text_muted),
                            );
                        });
                    }
                }
            }
                });
        });
}
