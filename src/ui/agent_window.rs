mod actions;
mod chat;
mod composer;
mod config;
mod memory;
mod status;
mod terminal;
mod transcript;
mod usage;
mod widgets;

use eframe::egui::{self, Color32, CornerRadius, Pos2, RichText, Stroke};
use std::sync::Arc;
use uuid::Uuid;

use crate::model::{
    find_preset_by_id, ActivityEntry, AgentConfig, AgentKind, AgentStatus, AgentUsageStats,
    AgyQuotaSnapshot, BehaviorPreset, BrowserAccess, CapabilityState, ChatMessage,
    ClaudeUsageSnapshot, Lab, MemoryEntry, ModelOption, PermissionMode, PresetKind,
};
use crate::overseer::log::{pending_count, ActionLogEntry, LogTarget};
use crate::runtime::slash::SlashCommandInfo;
use crate::runtime::terminal::TerminalSession;
use crate::ui::browser_view::BrowserViewState;
use crate::ui::image_picker::{self, ImagePickerState};
use crate::ui::slash_popup::SlashPopupState;
use crate::ui::{browser_view, theme};

use actions::show_actions_tab;
use chat::show_chat_tab;
pub use config::is_config_dirty;
use config::show_config_tab;
use memory::show_memory_tab;
use status::show_status_tab;
use terminal::show_terminal_tab;
pub use transcript::TranscriptLayout;
use usage::show_usage_tab;
use widgets::{format_num, paint_agent_avatar, paint_hairline, paint_status_dot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentTab {
    #[default]
    Chat,
    Terminal,
    Browser,
    Status,
    Usage,
    Config,
    /// Overseers only: applied, pending and rejected actions.
    Actions,
    /// All agents: view, add, edit, delete and lock memory notes.
    Memory,
}

#[derive(Debug, Clone)]
pub struct AgentWindowState {
    pub active_tab: AgentTab,
    pub prompt_draft: String,
    pub config_draft: Option<AgentConfig>,
    /// The agent as it was when `config_draft` was taken, to tell what the user
    /// edited from what changed live meanwhile.
    pub config_baseline: Option<AgentConfig>,
    pub new_extra_dir: String,
    pub custom_model_input: String,
    pub slash_popup: SlashPopupState,
    /// Inline memory editor: `(note_id, draft_text)`.
    pub memory_edit: Option<(i64, String)>,
    /// Draft text for the "Add note" input in the Memory tab.
    pub memory_new: String,
    /// Memory note id armed for second-click delete confirmation.
    pub memory_delete_armed: Option<i64>,
    pub browser: BrowserViewState,
    pub avatar_picker: Option<ImagePickerState>,
    pub transcript: TranscriptLayout,
    pub capabilities: Arc<CapabilityState>,
}

impl Default for AgentWindowState {
    fn default() -> Self {
        Self {
            active_tab: AgentTab::Chat,
            prompt_draft: String::new(),
            config_draft: None,
            config_baseline: None,
            new_extra_dir: String::new(),
            custom_model_input: String::new(),
            slash_popup: SlashPopupState::default(),
            memory_edit: None,
            memory_new: String::new(),
            memory_delete_armed: None,
            browser: BrowserViewState::default(),
            avatar_picker: None,
            transcript: TranscriptLayout::default(),
            capabilities: Arc::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum AgentWindowAction {
    SendPrompt {
        agent_id: Uuid,
        prompt: String,
    },
    ApproveOnce(Uuid),
    CancelTurn(Uuid),
    ResetSession(Uuid),
    StartFreshSession(Uuid),
    SaveConfig(Box<AgentConfig>),
    SwitchPermissionMode {
        agent_id: Uuid,
        mode: PermissionMode,
    },
    DismissApproval(Uuid),
    DeleteAgent(Uuid),
    CloseWindow(Uuid),
    /// Start the interactive CLI for this agent in the Terminal tab.
    StartTerminal(Uuid),
    /// Kill the running interactive CLI.
    StopTerminal(Uuid),
    /// Drop an exited terminal session (back to the start screen).
    CloseTerminal(Uuid),
    /// Approve a pending overseer action (action log entry id).
    ApproveAction(Uuid),
    /// Reject a pending overseer action (action log entry id).
    RejectAction(Uuid),
    /// Focus what an applied overseer action changed.
    JumpToTarget(LogTarget),
    /// Open the Roles & Personalities manager on the requested tab.
    OpenPersonaManager(PresetKind),
    OpenProfileManager,
    /// The composer needs this agent's slash commands (folder scan).
    RequestSlashCommands(Uuid),
    /// Add a user-authored (auto-locked) memory note to an agent.
    MemoryAdd {
        agent_id: Uuid,
        note: String,
    },
    /// Edit a memory note (auto-locks and sets source to `user`).
    MemoryEdit {
        id: i64,
        note: String,
    },
    /// Delete a memory note by id.
    MemoryDelete(i64),
    /// Lock or unlock a memory note by id.
    MemorySetLocked {
        id: i64,
        locked: bool,
    },
    BrowserSelectTarget {
        agent_id: Uuid,
        target_id: Option<String>,
    },
    BrowserSetPaused {
        agent_id: Uuid,
        paused: bool,
    },
    BrowserSetFollow {
        agent_id: Uuid,
        follow: bool,
    },
    BrowserTakeWatch(Uuid),
}

/// Widget id of an agent's chat composer text field (stable across frames
/// and layouts, so focus survives banners coming and going).
pub fn composer_id(agent_id: Uuid) -> egui::Id {
    egui::Id::new(("prompt_draft", agent_id))
}

#[allow(clippy::too_many_arguments)]
pub fn show_agent_window(
    ctx: &egui::Context,
    agent: &AgentConfig,
    labs: &[Lab],
    status: &AgentStatus,
    messages: &[ChatMessage],
    activities: &[ActivityEntry],
    stats: &AgentUsageStats,
    agy_quota: Option<&AgyQuotaSnapshot>,
    agy_models: &[ModelOption],
    claude_stats: Option<&ClaudeUsageSnapshot>,
    win_state: &mut AgentWindowState,
    terminal: Option<&mut TerminalSession>,
    action_log: &[ActionLogEntry],
    custom_presets: &[BehaviorPreset],
    slash_commands: &[SlashCommandInfo],
    memories: &[MemoryEntry],
) -> Vec<AgentWindowAction> {
    let mut actions = Vec::new();
    let mut is_open = true;

    if messages.is_empty() {
        win_state.transcript = TranscriptLayout::default();
    }

    let lab_name = labs
        .iter()
        .find(|l| l.id == agent.lab_id)
        .map(|l| l.name.as_str())
        .unwrap_or("Unknown Lab");

    let role_name = resolve_role_name(agent, custom_presets);

    let title = format!(
        "{} ({}) — {}",
        agent.name,
        agent.provider.short_badge(),
        lab_name
    );

    let win_id = egui::Id::new(("agent_win", agent.id));
    let win_resp = crate::ui::window_resize::anchor_window(
        ctx,
        win_id,
        egui::Window::new(title)
            .id(win_id)
            .open(&mut is_open)
            .default_size(crate::ui::window_resize::fit_default_size(
                ctx,
                [560.0, 620.0],
                [400.0, 340.0],
            ))
            .min_width(400.0)
            .min_height(340.0)
            .resizable(true),
    )
    .show(ctx, |ui| {
        ui.set_min_size(ui.available_size());
        // 1. Dossier Header Strip
        show_dossier_header(ui, agent, lab_name, &role_name, status, &mut actions);

        ui.add_space(6.0);

        // 2. Segmented Mono Tab Bar
        let terminal_live = terminal.as_deref().is_some_and(|t| !t.has_exited());
        let pending_actions = if agent.is_overseer() {
            pending_count(action_log, Some(agent.id))
        } else {
            0
        };
        show_tab_bar(
            ui,
            agent,
            win_state,
            messages.len(),
            terminal_live,
            pending_actions,
            memories.len(),
        );

        // 3. Compact Live Telemetry Ribbon
        show_telemetry_ribbon(ui, agent, status, stats);

        ui.add_space(6.0);

        // 4. Active Tab Body
        match win_state.active_tab {
            AgentTab::Chat => {
                show_chat_tab(
                    ui,
                    agent,
                    &role_name,
                    status,
                    messages,
                    terminal_live,
                    win_state,
                    slash_commands,
                    &mut actions,
                );
            }
            AgentTab::Terminal => {
                show_terminal_tab(ui, agent, labs, status, terminal, &mut actions);
            }
            AgentTab::Browser => {
                if agent.browser_access == BrowserAccess::Attach {
                    browser_view::show_browser_tab(
                        ui,
                        agent.id,
                        &mut win_state.browser,
                        activities,
                        &mut actions,
                    );
                } else {
                    win_state.active_tab = AgentTab::Chat;
                }
            }
            AgentTab::Status => {
                show_status_tab(ui, agent, status, activities, custom_presets, &mut actions);
            }
            AgentTab::Usage => {
                show_usage_tab(ui, agent, stats, agy_quota, claude_stats);
            }
            AgentTab::Config => {
                show_config_tab(
                    ui,
                    agent,
                    labs,
                    agy_models,
                    custom_presets,
                    status.is_busy()
                        || terminal_live
                        || matches!(status, AgentStatus::NeedsApproval { .. }),
                    win_state,
                    &mut actions,
                );
            }
            AgentTab::Actions => {
                if agent.is_overseer() {
                    show_actions_tab(ui, agent, action_log, &mut actions);
                } else {
                    win_state.active_tab = AgentTab::Chat;
                }
            }
            AgentTab::Memory => {
                show_memory_tab(ui, agent, memories, win_state, &mut actions);
            }
        }
    });
    crate::ui::window_resize::end_anchored_resize(
        ctx,
        win_id,
        win_resp.as_ref().map(|r| r.response.rect),
    );

    if let Some(imported) = image_picker::show_image_picker(
        ctx,
        egui::Id::new(("agent_avatar_picker", agent.id)),
        &mut win_state.avatar_picker,
    ) {
        if win_state.config_draft.is_none() {
            win_state.config_baseline = Some(agent.clone());
            win_state.custom_model_input = agent.model.clone().unwrap_or_default();
        }
        let draft = win_state.config_draft.get_or_insert_with(|| agent.clone());
        draft.avatar_image = Some(imported);
    }

    if !is_open {
        win_state.avatar_picker = None;
        actions.push(AgentWindowAction::CloseWindow(agent.id));
    }

    actions
}

fn resolve_role_name(agent: &AgentConfig, custom_presets: &[BehaviorPreset]) -> String {
    agent
        .role_id
        .as_deref()
        .and_then(|id| find_preset_by_id(id, custom_presets))
        .map(|p| p.name)
        .unwrap_or_else(|| {
            if agent.role.trim().is_empty() {
                "General".to_string()
            } else {
                agent.role.clone()
            }
        })
}

fn show_dossier_header(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    lab_name: &str,
    role_name: &str,
    status: &AgentStatus,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let status_col = theme::status_color(status);
    let busy = status.is_busy();

    if busy {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(120));
    }

    egui::Frame::NONE
        .fill(pal.bg_lab_header)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                // Painted geometric avatar matching the 2D canvas
                paint_agent_avatar(ui, agent, status_col, agent.is_overseer(), 28.0);
                ui.add_space(4.0);

                // Identity & breadcrumb stack
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&agent.name)
                                .size(typo.scaled_ui(13.5))
                                .strong()
                                .color(pal.text_primary),
                        );
                        theme::pill(
                            ui,
                            agent.provider.short_badge(),
                            theme::provider_color(agent.provider),
                        );
                        if agent.is_overseer() {
                            theme::pill(
                                ui,
                                match agent.kind {
                                    AgentKind::EnvOverseer => "ENV OVERSEER",
                                    AgentKind::LabOverseer => "OVERSEER",
                                    AgentKind::Worker => "WORKER",
                                },
                                theme::rgb(crate::model::COMMAND_LAB_ACCENT),
                            );
                        }
                    });

                    let mut meta_parts = vec![role_name.to_string(), lab_name.to_string()];
                    if let Some(ref m) = agent.model {
                        if !m.trim().is_empty() {
                            meta_parts.push(m.clone());
                        }
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(meta_parts.join(" · "))
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.text_muted),
                        )
                        .truncate(),
                    );
                });

                // Right-aligned live status beacon + Stop action
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if busy {
                        let stop_btn = egui::Button::new(
                            RichText::new("Stop")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .strong()
                                .color(pal.color_error),
                        )
                        .fill(Color32::from_rgba_unmultiplied(
                            pal.color_error.r(),
                            pal.color_error.g(),
                            pal.color_error.b(),
                            22,
                        ))
                        .stroke(Stroke::new(1.0_f32, pal.color_error.linear_multiply(0.7)));
                        if ui.add(stop_btn).clicked() {
                            actions.push(AgentWindowAction::CancelTurn(agent.id));
                        }
                    }

                    // Live status beacon pill
                    let fill = Color32::from_rgba_unmultiplied(
                        status_col.r(),
                        status_col.g(),
                        status_col.b(),
                        22,
                    );
                    egui::Frame::NONE
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, status_col.linear_multiply(0.65)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(7, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                paint_status_dot(ui, status_col, busy, 3.3);
                                ui.label(
                                    RichText::new(status.short_text().to_ascii_uppercase())
                                        .monospace()
                                        .size(typo.scaled_mono(10.0))
                                        .strong()
                                        .color(status_col),
                                );
                            });
                        });
                });
            });
        });
}

fn show_tab_bar(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    win_state: &mut AgentWindowState,
    msg_count: usize,
    terminal_live: bool,
    pending_actions: usize,
    memory_count: usize,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let tab_font = typo.scaled_mono(10.5);

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;

        let chat_badge = if msg_count > 0 {
            Some((msg_count.to_string(), pal.text_muted))
        } else {
            None
        };
        if draw_dossier_tab(
            ui,
            "Chat",
            win_state.active_tab == AgentTab::Chat,
            tab_font,
            chat_badge.as_ref().map(|(s, c)| (s.as_str(), *c)),
            None,
        )
        .clicked()
        {
            win_state.active_tab = AgentTab::Chat;
        }

        let term_dot = terminal_live.then_some(pal.color_running);
        if draw_dossier_tab(
            ui,
            "Terminal",
            win_state.active_tab == AgentTab::Terminal,
            tab_font,
            None,
            term_dot,
        )
        .on_hover_text("Interactive CLI for this agent, resuming the same session")
        .clicked()
        {
            win_state.active_tab = AgentTab::Terminal;
        }

        if agent.browser_access == BrowserAccess::Attach {
            let browser_dot = win_state
                .browser
                .is_connected()
                .then_some(pal.color_running);
            if draw_dossier_tab(
                ui,
                "Browser",
                win_state.active_tab == AgentTab::Browser,
                tab_font,
                None,
                browser_dot,
            )
            .on_hover_text("Live view-only watch of Chrome via CDP")
            .clicked()
            {
                win_state.active_tab = AgentTab::Browser;
            }
        }

        if draw_dossier_tab(
            ui,
            "Status",
            win_state.active_tab == AgentTab::Status,
            tab_font,
            None,
            None,
        )
        .clicked()
        {
            win_state.active_tab = AgentTab::Status;
        }

        if draw_dossier_tab(
            ui,
            "Usage",
            win_state.active_tab == AgentTab::Usage,
            tab_font,
            None,
            None,
        )
        .clicked()
        {
            win_state.active_tab = AgentTab::Usage;
        }

        if agent.is_overseer() {
            let act_badge = if pending_actions > 0 {
                Some((pending_actions.to_string(), pal.color_warn))
            } else {
                None
            };
            if draw_dossier_tab(
                ui,
                "Actions",
                win_state.active_tab == AgentTab::Actions,
                tab_font,
                act_badge.as_ref().map(|(s, c)| (s.as_str(), *c)),
                None,
            )
            .on_hover_text("Actions this overseer asked for, and approvals")
            .clicked()
            {
                win_state.active_tab = AgentTab::Actions;
            }
        }

        let config_was_active = win_state.active_tab == AgentTab::Config;
        if draw_dossier_tab(ui, "Config", config_was_active, tab_font, None, None).clicked()
            && !config_was_active
        {
            win_state.active_tab = AgentTab::Config;
            win_state.config_draft = Some(agent.clone());
            win_state.config_baseline = Some(agent.clone());
            win_state.custom_model_input = agent.model.clone().unwrap_or_default();
            win_state.avatar_picker = None;
        }

        let mem_badge = if memory_count > 0 {
            Some((memory_count.to_string(), pal.text_muted))
        } else {
            None
        };
        let mem_hover = if agent.is_overseer() {
            "Notes this overseer remembers across turns (locked notes cannot be changed by the overseer)"
        } else {
            "Notes for this agent. Note: resumed agy sessions pick up changes after a session reset."
        };
        if draw_dossier_tab(
            ui,
            "Memory",
            win_state.active_tab == AgentTab::Memory,
            tab_font,
            mem_badge.as_ref().map(|(s, c)| (s.as_str(), *c)),
            None,
        )
        .on_hover_text(mem_hover)
        .clicked()
        {
            win_state.active_tab = AgentTab::Memory;
        }
    });

    // Crisp hairline rule directly beneath the tab strip
    paint_hairline(ui, pal.border_subtle);
}

fn draw_dossier_tab(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    font_size: f32,
    badge: Option<(&str, Color32)>,
    live_dot: Option<Color32>,
) -> egui::Response {
    let pal = theme::palette();
    let tab_id = ui.id().with(("dossier_tab", label));
    let hover_id = tab_id.with("hovered");
    let was_hovered: bool = ui.ctx().data(|d| d.get_temp(hover_id)).unwrap_or(false);

    let fg = if active {
        pal.text_primary
    } else if was_hovered {
        pal.text_secondary
    } else {
        pal.text_muted
    };
    let bg = if active {
        pal.bg_lab
    } else if was_hovered {
        Color32::from_rgba_unmultiplied(
            pal.bg_widget_hover.r(),
            pal.bg_widget_hover.g(),
            pal.bg_widget_hover.b(),
            90,
        )
    } else {
        Color32::TRANSPARENT
    };

    let frame_resp = egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius {
            nw: 3,
            ne: 3,
            sw: 0,
            se: 0,
        })
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(
                    RichText::new(label)
                        .monospace()
                        .size(font_size)
                        .strong()
                        .color(fg),
                );
                if let Some(dot_col) = live_dot {
                    paint_status_dot(ui, dot_col, true, 3.0);
                }
                if let Some((b_txt, b_col)) = badge {
                    let b_fill =
                        Color32::from_rgba_unmultiplied(b_col.r(), b_col.g(), b_col.b(), 28);
                    egui::Frame::NONE
                        .fill(b_fill)
                        .corner_radius(CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(4, 0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(b_txt)
                                    .monospace()
                                    .size((font_size * 0.88).clamp(8.5, 13.0))
                                    .color(b_col),
                            );
                        });
                }
            });
        });

    let rect = frame_resp.response.rect;
    let resp = ui.interact(rect, tab_id, egui::Sense::click());
    let hovered = resp.hovered();
    if hovered != was_hovered {
        ui.ctx().data_mut(|d| d.insert_temp(hover_id, hovered));
    }
    if active {
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 2.0, rect.bottom() - 1.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 1.0),
            ],
            Stroke::new(2.0_f32, pal.accent_brand),
        );
    }
    resp
}

fn show_telemetry_ribbon(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    status: &AgentStatus,
    stats: &AgentUsageStats,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let sz = typo.scaled_mono(9.8);
    let total_tokens = stats.input_tokens + stats.output_tokens;

    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Station
                ui.label(
                    RichText::new("STN")
                        .monospace()
                        .size(sz)
                        .color(pal.text_muted),
                );
                ui.label(
                    RichText::new(status.target_station().short_label())
                        .monospace()
                        .size(sz)
                        .color(theme::status_color(status)),
                );

                ui.label(
                    RichText::new("·")
                        .monospace()
                        .size(sz)
                        .color(pal.border_strong),
                );

                // Turns
                ui.label(
                    RichText::new("TURNS")
                        .monospace()
                        .size(sz)
                        .color(pal.text_muted),
                );
                ui.label(
                    RichText::new(stats.total_turns.to_string())
                        .monospace()
                        .size(sz)
                        .color(pal.text_secondary),
                );

                ui.label(
                    RichText::new("·")
                        .monospace()
                        .size(sz)
                        .color(pal.border_strong),
                );

                // Tokens with hover breakdown
                let tok_hover = format!(
                    "Input: {} · Output: {} · Thinking: {} · Cache: {}",
                    format_num(stats.input_tokens),
                    format_num(stats.output_tokens),
                    format_num(stats.thinking_tokens),
                    format_num(stats.cache_read_tokens),
                );
                ui.label(
                    RichText::new("TOK")
                        .monospace()
                        .size(sz)
                        .color(pal.text_muted),
                )
                .on_hover_text(&tok_hover);
                ui.label(
                    RichText::new(format_num(total_tokens))
                        .monospace()
                        .size(sz)
                        .color(pal.text_secondary),
                )
                .on_hover_text(tok_hover);

                ui.label(
                    RichText::new("·")
                        .monospace()
                        .size(sz)
                        .color(pal.border_strong),
                );

                // Permission mode & session short ID
                ui.label(
                    RichText::new(agent.permission_mode.short_label().to_ascii_uppercase())
                        .monospace()
                        .size(sz)
                        .color(theme::permission_color(agent.permission_mode)),
                );
                ui.label(
                    RichText::new("·")
                        .monospace()
                        .size(sz)
                        .color(pal.border_strong),
                );
                let sess = agent
                    .session_id
                    .as_deref()
                    .map(|s| crate::runtime::protocol::truncate_str(s, 10))
                    .unwrap_or_else(|| "new".to_string());
                ui.label(
                    RichText::new(format!("SES:{sess}"))
                        .monospace()
                        .size(sz)
                        .color(pal.text_muted),
                );
            });
        });
}
