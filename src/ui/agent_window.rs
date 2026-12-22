use chrono::{Local, Utc};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Stroke, Vec2};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    find_preset_by_id, ActivityEntry, AgentConfig, AgentKind, AgentStatus, AgentUsageStats,
    AgyQuotaSnapshot, AvatarShape, BehaviorPreset, BrowserAccess, ChatMessage, ClaudeUsageSnapshot,
    EffortLevel, Lab, MemoryEntry, MessageRole, ModelOption, PermissionMode, PresetKind, Provider,
    ToolCallRecord, ToolCallStatus,
};
use crate::overseer::log::{pending_count, ActionLogEntry, ActionStatus, LogTarget};
use crate::overseer::memory::{
    HARD_NOTES, LOCKED_WARN_BYTES, MAX_USER_NOTE_CHARS, MEMORY_TTL_DAYS, SOFT_NOTES,
    UNLOCKED_BUDGET_BYTES,
};
use crate::runtime::slash::SlashCommandInfo;
use crate::runtime::terminal::TerminalSession;
use crate::ui::browser_view::BrowserViewState;
use crate::ui::image_picker::{self, ImagePickerState};
use crate::ui::slash_popup::{self, SlashPopupState};
use crate::ui::{avatar_editor, browser_view, markdown, persona_dialog, terminal_view, theme};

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
        }
    }
}

#[derive(Debug, Clone)]
pub enum AgentWindowAction {
    SendPrompt {
        agent_id: Uuid,
        prompt: String,
        permission_override: Option<PermissionMode>,
    },
    CancelTurn(Uuid),
    ResetSession(Uuid),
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

    egui::Window::new(title)
        .id(egui::Id::new(("agent_win", agent.id)))
        .open(&mut is_open)
        .default_size([560.0, 620.0])
        .min_width(420.0)
        .min_height(400.0)
        .resizable(true)
        .show(ctx, |ui| {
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

#[allow(clippy::too_many_arguments)]
fn show_chat_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    role_name: &str,
    status: &AgentStatus,
    messages: &[ChatMessage],
    terminal_live: bool,
    win_state: &mut AgentWindowState,
    slash_commands: &[SlashCommandInfo],
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();

    // Terminal active notice banner
    if terminal_live {
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(
                pal.color_warn.r(),
                pal.color_warn.g(),
                pal.color_warn.b(),
                18,
            ))
            .stroke(Stroke::new(1.0_f32, pal.color_warn.linear_multiply(0.75)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(9, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "Terminal session active. Chat is paused so two processes do not write \
                         the same session. Stop the terminal to chat here again.",
                    )
                    .size(typo.scaled_ui(11.5))
                    .color(pal.color_warn),
                );
            });
        ui.add_space(5.0);
    }

    // Inline permission approval banner if blocked
    if let AgentStatus::NeedsApproval {
        reason,
        pending_prompt,
    } = status
    {
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(
                pal.color_warn.r(),
                pal.color_warn.g(),
                pal.color_warn.b(),
                22,
            ))
            .stroke(Stroke::new(1.0_f32, pal.color_warn))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::same(9))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    paint_status_dot(ui, pal.color_warn, true, 3.5);
                    ui.label(
                        RichText::new("PERMISSION APPROVAL NEEDED")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.color_warn),
                    );
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new(reason)
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_primary),
                );
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    if !pending_prompt.is_empty() && ui.button("Approve Once (Auto)").clicked() {
                        actions.push(AgentWindowAction::SendPrompt {
                            agent_id: agent.id,
                            prompt: pending_prompt.clone(),
                            permission_override: Some(PermissionMode::Auto),
                        });
                    }
                    if ui.button("Switch Agent to Auto").clicked() {
                        actions.push(AgentWindowAction::SwitchPermissionMode {
                            agent_id: agent.id,
                            mode: PermissionMode::Auto,
                        });
                    }
                    if ui.button("Dismiss").clicked() {
                        actions.push(AgentWindowAction::DismissApproval(agent.id));
                    }
                });
            });
        ui.add_space(5.0);
    }

    // Transient scroll-to-bottom & dock height tracking per agent window
    let scrolled_up_id = ui.id().with(("chat_scrolled_up", agent.id));
    let jump_req_id = ui.id().with(("chat_jump_bottom", agent.id));
    let dock_h_id = ui.id().with(("chat_dock_h", agent.id));
    let default_dock_h = (typo.ui_font_size * 2.8 + 88.0).max(120.0);
    let is_scrolled_up: bool = ui
        .ctx()
        .data(|d| d.get_temp(scrolled_up_id))
        .unwrap_or(false);
    let jump_requested: bool = ui.ctx().data(|d| d.get_temp(jump_req_id)).unwrap_or(false);
    let measured_dock_h: f32 = ui
        .ctx()
        .data(|d| d.get_temp(dock_h_id))
        .unwrap_or(default_dock_h);
    if jump_requested {
        ui.ctx().data_mut(|d| d.insert_temp(jump_req_id, false));
    }

    let spacing_y = ui.spacing().item_spacing.y;
    let show_jump_bar = is_scrolled_up && !messages.is_empty();
    let jump_bar_h = if show_jump_bar { 28.0 + spacing_y } else { 0.0 };
    let reserve_h = measured_dock_h + jump_bar_h + spacing_y * 2.0 + 12.0;
    let scroll_h = (ui.available_height() - reserve_h).max(100.0);
    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);

    let scroll_out = egui::ScrollArea::vertical()
        .id_salt(("chat_scroll", agent.id))
        .max_height(scroll_h)
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.set_max_width(scroll_inner_w);
            if messages.is_empty() {
                show_chat_empty_state(ui, agent, role_name);
            } else {
                for (idx, msg) in messages.iter().enumerate() {
                    if idx > 0 {
                        ui.add_space(4.0);
                        paint_hairline(ui, pal.border_subtle);
                        ui.add_space(6.0);
                    }
                    show_chat_message(ui, agent, msg);
                }
            }

            // Invisible bottom anchor for one-click Jump to Latest
            let anchor_w = ui.available_width().clamp(0.0, scroll_inner_w);
            let (_, anchor_resp) =
                ui.allocate_exact_size(egui::vec2(anchor_w, 1.0), egui::Sense::hover());
            if jump_requested {
                anchor_resp.scroll_to_me(Some(egui::Align::BOTTOM));
            }
        });

    // Detect if user scrolled meaningfully away from bottom
    let max_scroll = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
    let dist_from_bottom = (max_scroll - scroll_out.state.offset.y).max(0.0);
    let now_scrolled_up = max_scroll > 40.0 && dist_from_bottom > 48.0;
    if now_scrolled_up != is_scrolled_up {
        ui.ctx()
            .data_mut(|d| d.insert_temp(scrolled_up_id, now_scrolled_up));
        ui.ctx().request_repaint();
    }

    // Gate on `show_jump_bar` (matching `jump_bar_h` reserved above) so appearing
    // never overflows `available_height()` on its first frame.
    if show_jump_bar {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let jump_btn = egui::Button::new(
                    RichText::new("Jump to latest")
                        .monospace()
                        .size(typo.scaled_mono(10.0))
                        .color(pal.accent_brand),
                )
                .fill(pal.bg_lab_header)
                .stroke(Stroke::new(1.0_f32, pal.border_strong))
                .corner_radius(CornerRadius::same(4));
                if ui.add(jump_btn).clicked() {
                    ui.ctx().data_mut(|d| d.insert_temp(jump_req_id, true));
                }
            });
        });
    }

    ui.add_space(4.0);

    // Framed Command Dock (Composer)
    let dock_h = show_command_dock(
        ui,
        agent,
        status,
        terminal_live,
        win_state,
        slash_commands,
        actions,
    );
    if dock_h.is_finite() && dock_h > 40.0 {
        ui.ctx().data_mut(|d| d.insert_temp(dock_h_id, dock_h));
    }
}

fn show_chat_empty_state(ui: &mut egui::Ui, agent: &AgentConfig, role_name: &str) {
    let pal = theme::palette();
    let typo = theme::typography();

    ui.add_space(24.0);
    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                paint_agent_avatar(ui, agent, pal.border_strong, agent.is_overseer(), 32.0);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("{} · {}", agent.name, role_name))
                            .size(typo.scaled_ui(13.5))
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Ready on local {} subscription — no API keys required.",
                            agent.provider.label()
                        ))
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_secondary),
                    );
                });
            });
            ui.add_space(10.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Enter")
                        .monospace()
                        .size(typo.scaled_mono(10.0))
                        .color(pal.accent_brand),
                );
                ui.label(
                    RichText::new("send prompt")
                        .size(typo.scaled_ui(11.0))
                        .color(pal.text_muted),
                );
                ui.label(RichText::new("·").color(pal.border_strong));
                ui.label(
                    RichText::new("Shift+Enter")
                        .monospace()
                        .size(typo.scaled_mono(10.0))
                        .color(pal.accent_brand),
                );
                ui.label(
                    RichText::new("new line")
                        .size(typo.scaled_ui(11.0))
                        .color(pal.text_muted),
                );
                ui.label(RichText::new("·").color(pal.border_strong));
                ui.label(
                    RichText::new("Markdown & tool traces enabled")
                        .size(typo.scaled_ui(11.0))
                        .color(pal.text_muted),
                );
            });
        });
}

fn show_chat_message(ui: &mut egui::Ui, agent: &AgentConfig, msg: &ChatMessage) {
    let pal = theme::palette();
    let typo = theme::typography();
    let chat_size = typo.chat_font_size.clamp(10.0, 22.0);
    let mono_meta = typo.scaled_mono(10.0);

    match msg.role {
        MessageRole::User => {
            egui::Frame::NONE
                .fill(pal.msg_user_bg)
                .stroke(Stroke::new(1.0_f32, pal.color_agy.linear_multiply(0.42)))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    show_msg_header_row(ui, msg, "YOU", pal.color_agy, None, false, mono_meta);
                    if !msg.content.is_empty() {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&msg.content)
                                    .color(pal.text_primary)
                                    .size(chat_size),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
        }
        MessageRole::Assistant => {
            // Open hairline-separated editorial trace block
            ui.vertical(|ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    paint_agent_avatar(
                        ui,
                        agent,
                        if msg.streaming {
                            pal.color_thinking
                        } else {
                            pal.border_strong
                        },
                        false,
                        14.0,
                    );
                    ui.label(
                        RichText::new(&agent.name)
                            .size(typo.scaled_ui(12.0))
                            .strong()
                            .color(pal.color_running),
                    );
                    if let Some(ref m) = agent.model {
                        if !m.trim().is_empty() {
                            ui.label(
                                RichText::new(m)
                                    .monospace()
                                    .size(mono_meta)
                                    .color(pal.text_muted),
                            );
                        }
                    }
                    if msg.streaming {
                        paint_status_dot(ui, pal.color_thinking, true, 2.8);
                        ui.label(
                            RichText::new("LIVE")
                                .monospace()
                                .size((mono_meta * 0.92).clamp(8.5, 13.0))
                                .color(pal.color_thinking),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        show_msg_copy_and_time(ui, msg, mono_meta);
                    });
                });

                // Vertical tool-call execution timeline
                if !msg.tool_calls.is_empty() {
                    ui.add_space(5.0);
                    show_tool_timeline(ui, msg.id, &msg.tool_calls, msg.streaming);
                }

                // Assistant Markdown body or streaming indicator
                if !msg.content.is_empty() {
                    ui.add_space(5.0);
                    markdown::show_markdown(ui, ("msg_md", msg.id), &msg.content, chat_size);
                } else if msg.streaming {
                    ui.add_space(6.0);
                    show_thinking_indicator(ui, typo.scaled_mono(10.5));
                }
            });
        }
        MessageRole::WorkflowHandoff => {
            egui::Frame::NONE
                .fill(pal.msg_handoff_bg)
                .stroke(Stroke::new(1.0_f32, pal.color_handoff.linear_multiply(0.6)))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    show_msg_header_row(
                        ui,
                        msg,
                        "WORKFLOW HANDOFF",
                        pal.color_handoff,
                        None,
                        false,
                        mono_meta,
                    );
                    if !msg.content.is_empty() {
                        ui.add_space(4.0);
                        markdown::show_markdown(ui, ("msg_md", msg.id), &msg.content, chat_size);
                    }
                });
        }
        MessageRole::System => {
            egui::Frame::NONE
                .fill(pal.msg_system_bg)
                .stroke(Stroke::new(1.0_f32, pal.color_error.linear_multiply(0.6)))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    show_msg_header_row(ui, msg, "SYSTEM", pal.color_error, None, false, mono_meta);
                    if !msg.content.is_empty() {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&msg.content)
                                    .monospace()
                                    .color(pal.text_primary)
                                    .size((chat_size * 0.92).clamp(10.0, 20.0)),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
        }
    }
}

fn show_msg_header_row(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    role_label: &str,
    role_color: Color32,
    subtitle: Option<&str>,
    pulse: bool,
    mono_meta: f32,
) {
    let pal = theme::palette();
    ui.horizontal(|ui| {
        paint_status_dot(ui, role_color, pulse, 2.8);
        ui.label(
            RichText::new(role_label)
                .monospace()
                .size(mono_meta)
                .strong()
                .color(role_color),
        );
        if let Some(sub) = subtitle {
            ui.label(
                RichText::new(sub)
                    .monospace()
                    .size(mono_meta)
                    .color(pal.text_muted),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            show_msg_copy_and_time(ui, msg, mono_meta);
        });
    });
}

fn show_msg_copy_and_time(ui: &mut egui::Ui, msg: &ChatMessage, mono_meta: f32) {
    let pal = theme::palette();

    if !msg.content.is_empty() {
        let copy_id = ui.id().with(("msg_copy_ts", msg.id));
        let now = ui.input(|i| i.time);
        let copied_at: Option<f64> = ui.ctx().data(|d| d.get_temp(copy_id));
        let just_copied = copied_at.is_some_and(|t| now - t < 1.5);
        if just_copied {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }

        let btn_txt = if just_copied { "Copied" } else { "Copy" };
        let btn_col = if just_copied {
            pal.color_running
        } else {
            pal.text_muted
        };
        if ui
            .add(
                egui::Button::new(
                    RichText::new(btn_txt)
                        .monospace()
                        .size((mono_meta * 0.92).clamp(8.5, 13.0))
                        .color(btn_col),
                )
                .frame(false),
            )
            .on_hover_text("Copy message text")
            .clicked()
        {
            ui.ctx().copy_text(msg.content.clone());
            ui.ctx().data_mut(|d| d.insert_temp(copy_id, now));
        }
    }

    ui.label(
        RichText::new(
            msg.timestamp
                .with_timezone(&Local)
                .format("%H:%M:%S")
                .to_string(),
        )
        .monospace()
        .size((mono_meta * 0.92).clamp(8.5, 13.0))
        .color(pal.text_muted),
    );
}

fn show_tool_timeline(
    ui: &mut egui::Ui,
    msg_id: Uuid,
    tool_calls: &[ToolCallRecord],
    streaming: bool,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let sz = typo.scaled_mono(10.0);

    // Determine aggregate status and duration
    let any_running = tool_calls
        .iter()
        .any(|t| t.status == ToolCallStatus::Running);
    let any_failed = tool_calls
        .iter()
        .any(|t| t.status == ToolCallStatus::Failed);
    let any_blocked = tool_calls
        .iter()
        .any(|t| t.status == ToolCallStatus::Blocked);

    let agg_col = if any_running {
        pal.color_thinking
    } else if any_failed {
        pal.color_error
    } else if any_blocked {
        pal.color_warn
    } else {
        pal.color_running
    };

    let now = Utc::now();
    let total_secs: f64 = tool_calls
        .iter()
        .map(|tc| {
            let end = tc.finished_at.unwrap_or(now);
            (end - tc.started_at).num_milliseconds().max(0) as f64 / 1000.0
        })
        .sum();

    let open_id = ui.id().with(("tool_trace_open", msg_id));
    let mut is_open: bool = ui
        .ctx()
        .data(|d| d.get_temp(open_id))
        .unwrap_or(streaming || any_running);

    if any_running {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(160));
    }

    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            // Clickable summary header
            let header_resp = ui
                .horizontal(|ui| {
                    paint_chevron(ui, is_open, pal.text_muted);
                    paint_status_dot(ui, agg_col, any_running, 2.8);
                    let plural = if tool_calls.len() == 1 {
                        "tool"
                    } else {
                        "tools"
                    };
                    ui.label(
                        RichText::new(format!(
                            "TRACE · {} {plural} · {:.1}s",
                            tool_calls.len(),
                            total_secs
                        ))
                        .monospace()
                        .size(sz)
                        .color(pal.text_secondary),
                    );

                    // Preview unique stations when collapsed
                    if !is_open {
                        let mut seen = Vec::new();
                        for tc in tool_calls {
                            let lbl = tc.station.short_label();
                            if !seen.contains(&lbl) && seen.len() < 4 {
                                seen.push(lbl);
                            }
                        }
                        for st in seen {
                            ui.label(
                                RichText::new(format!("[{st}]"))
                                    .monospace()
                                    .size((sz * 0.92).clamp(8.5, 13.0))
                                    .color(pal.text_muted),
                            );
                        }
                    }
                })
                .response;

            let click = ui.interact(
                header_resp.rect,
                ui.id().with(("tool_trace_toggle", msg_id)),
                egui::Sense::click(),
            );
            if click.clicked() {
                is_open = !is_open;
                ui.ctx().data_mut(|d| d.insert_temp(open_id, is_open));
            }

            if is_open {
                ui.add_space(4.0);
                paint_hairline(ui, pal.border_subtle);
                ui.add_space(4.0);

                for (i, tc) in tool_calls.iter().enumerate() {
                    let is_last = i + 1 == tool_calls.len();
                    let tc_col = match tc.status {
                        ToolCallStatus::Running => pal.color_thinking,
                        ToolCallStatus::Completed => pal.color_running,
                        ToolCallStatus::Failed => pal.color_error,
                        ToolCallStatus::Blocked => pal.color_warn,
                    };
                    let dur_s = (tc.finished_at.unwrap_or(now) - tc.started_at)
                        .num_milliseconds()
                        .max(0) as f64
                        / 1000.0;

                    ui.horizontal_top(|ui| {
                        // Painted vertical timeline rail + branch tick
                        let (rail_rect, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 16.0), egui::Sense::hover());
                        let p = ui.painter();
                        let cx = rail_rect.center().x;
                        let cy = rail_rect.center().y;
                        let bottom_y = if is_last {
                            cy
                        } else {
                            rail_rect.bottom() + 4.0
                        };
                        p.line_segment(
                            [
                                Pos2::new(cx, rail_rect.top() - 2.0),
                                Pos2::new(cx, bottom_y),
                            ],
                            Stroke::new(1.0_f32, pal.border_strong),
                        );
                        p.line_segment(
                            [Pos2::new(cx, cy), Pos2::new(rail_rect.right(), cy)],
                            Stroke::new(1.0_f32, pal.border_strong),
                        );
                        p.circle_filled(Pos2::new(cx, cy), 2.5, tc_col);

                        // Station tag
                        let st_fill =
                            Color32::from_rgba_unmultiplied(tc_col.r(), tc_col.g(), tc_col.b(), 22);
                        egui::Frame::NONE
                            .fill(st_fill)
                            .corner_radius(CornerRadius::same(2))
                            .inner_margin(egui::Margin::symmetric(4, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(tc.station.short_label())
                                        .monospace()
                                        .size((sz * 0.92).clamp(8.5, 13.0))
                                        .color(tc_col),
                                );
                            });

                        // Summary + duration
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}  ({dur_s:.1}s)", tc.summary))
                                    .monospace()
                                    .size(sz)
                                    .color(pal.text_primary),
                            )
                            .wrap(),
                        );
                    });
                }
            }
        });
}

fn show_thinking_indicator(ui: &mut egui::Ui, font_size: f32) {
    let pal = theme::palette();
    let t = ui.input(|i| i.time);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(120));

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 12.0), egui::Sense::hover());
        let p = ui.painter();
        for i in 0..3 {
            let phase = (t * 4.2 - i as f64 * 0.8).sin() * 0.5 + 0.5;
            let alpha = (70.0 + phase * 185.0).clamp(40.0, 255.0) as u8;
            let col = Color32::from_rgba_unmultiplied(
                pal.color_thinking.r(),
                pal.color_thinking.g(),
                pal.color_thinking.b(),
                alpha,
            );
            p.circle_filled(
                Pos2::new(rect.left() + 4.0 + i as f32 * 8.0, rect.center().y),
                2.2,
                col,
            );
        }
        ui.label(
            RichText::new("Thinking...")
                .monospace()
                .size(font_size)
                .color(pal.color_thinking),
        );
    });
}

fn show_command_dock(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    status: &AgentStatus,
    terminal_live: bool,
    win_state: &mut AgentWindowState,
    slash_commands: &[SlashCommandInfo],
    actions: &mut Vec<AgentWindowAction>,
) -> f32 {
    let pal = theme::palette();
    let typo = theme::typography();
    let focus_id = ui.id().with(("composer_focused", agent.id));
    let was_focused: bool = ui.ctx().data(|d| d.get_temp(focus_id)).unwrap_or(false);

    let dock_stroke = if was_focused {
        Stroke::new(1.0_f32, pal.accent_brand.linear_multiply(0.85))
    } else {
        Stroke::new(1.0_f32, pal.border_strong)
    };

    let mut enter_send = false;

    let dock_w = (ui.available_width() - 2.0).clamp(160.0, 2000.0);
    let frame_resp = egui::Frame::NONE
        .fill(pal.bg_input)
        .stroke(dock_stroke)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(egui::Margin::symmetric(9, 6))
        .show(ui, |ui| {
            let inner_w = (dock_w - 20.0).max(120.0);
            ui.set_max_width(inner_w);
            ui.set_min_width(inner_w);

            // Explicit id: banners above come and go, which would shift an auto id
            // and drop focus/cursor mid-typing. Bounded vertical ScrollArea prevents
            // multi-line pastes from stretching the floating window.
            // Slash command suggestions: keys are handled before the text
            // field so Enter/Tab/arrows/Escape act on the list.
            if slash_commands.is_empty() && win_state.prompt_draft.starts_with('/') {
                actions.push(AgentWindowAction::RequestSlashCommands(agent.id));
            }
            let popup_open = was_focused
                && !slash_popup::visible_matches(
                    slash_commands,
                    &win_state.prompt_draft,
                    &win_state.slash_popup,
                )
                .is_empty();
            let mut accepted = None;
            if popup_open {
                let matches = slash_popup::visible_matches(
                    slash_commands,
                    &win_state.prompt_draft,
                    &win_state.slash_popup,
                );
                accepted = slash_popup::handle_keys(
                    ui,
                    &matches,
                    &win_state.prompt_draft,
                    &mut win_state.slash_popup,
                );
            }
            if let Some(name) = &accepted {
                win_state.prompt_draft = format!("/{name} ");
            }
            let hint = format!(
                "Message {}... (Enter to send, Shift+Enter for newline, / for skills)",
                agent.name
            );

            let resp = egui::ScrollArea::vertical()
                .id_salt(("composer_scroll", agent.id))
                .max_height(104.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let text_edit = egui::TextEdit::multiline(&mut win_state.prompt_draft)
                        .id(composer_id(agent.id))
                        .frame(false)
                        .desired_rows(2)
                        .desired_width((inner_w - 8.0).max(100.0))
                        .hint_text(hint)
                        .return_key(egui::KeyboardShortcut::new(
                            egui::Modifiers::SHIFT,
                            egui::Key::Enter,
                        ));
                    ui.add(text_edit)
                })
                .inner;
            if accepted.is_some() {
                slash_popup::move_cursor_to_end(ui.ctx(), resp.id, &win_state.prompt_draft);
            }
            let visible = slash_popup::visible_matches(
                slash_commands,
                &win_state.prompt_draft,
                &win_state.slash_popup,
            );
            if (resp.has_focus() || was_focused) && !visible.is_empty() {
                slash_popup::keep_keys_in_field(ui.ctx(), resp.id);
                let anchor = resp.rect.left_top() - egui::vec2(9.0, 8.0);
                if let Some(name) = slash_popup::show(
                    ui.ctx(),
                    egui::Id::new(("slash_popup", agent.id)),
                    anchor,
                    inner_w,
                    &visible,
                    &win_state.slash_popup,
                ) {
                    win_state.prompt_draft = format!("/{name} ");
                    slash_popup::move_cursor_to_end(ui.ctx(), resp.id, &win_state.prompt_draft);
                }
            }
            let focused = resp.has_focus();
            ui.ctx().data_mut(|d| d.insert_temp(focus_id, focused));
            enter_send = accepted.is_none()
                && focused
                && ui.input(|i| !i.modifiers.shift && i.key_pressed(egui::Key::Enter));

            ui.add_space(4.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                // Left: quick permission pill + New Session
                theme::pill(
                    ui,
                    agent.permission_mode.short_label(),
                    theme::permission_color(agent.permission_mode),
                );
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("New Session")
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.text_secondary),
                        )
                        .fill(pal.bg_lab)
                        .stroke(Stroke::new(1.0_f32, pal.border_subtle)),
                    )
                    .on_hover_text("Clear session ID and start a fresh conversation thread")
                    .clicked()
                {
                    actions.push(AgentWindowAction::ResetSession(agent.id));
                }

                // Right: Send / Stop primary action + Enter hint
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_send = !win_state.prompt_draft.trim().is_empty()
                        && !status.is_busy()
                        && !terminal_live;

                    if status.is_busy() {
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
                            24,
                        ))
                        .stroke(Stroke::new(1.0_f32, pal.color_error));
                        if ui.add(stop_btn).clicked() {
                            actions.push(AgentWindowAction::CancelTurn(agent.id));
                        }
                    } else {
                        let send_fill = if can_send {
                            Color32::from_rgba_unmultiplied(
                                pal.accent_brand.r(),
                                pal.accent_brand.g(),
                                pal.accent_brand.b(),
                                36,
                            )
                        } else {
                            pal.bg_lab
                        };
                        let send_stroke = if can_send {
                            Stroke::new(1.0_f32, pal.accent_brand)
                        } else {
                            Stroke::new(1.0_f32, pal.border_subtle)
                        };
                        let send_fg = if can_send {
                            pal.accent_brand
                        } else {
                            pal.text_muted
                        };
                        let send_btn = egui::Button::new(
                            RichText::new("Send")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .strong()
                                .color(send_fg),
                        )
                        .fill(send_fill)
                        .stroke(send_stroke);

                        if ui.add_enabled(can_send, send_btn).clicked() || (enter_send && can_send)
                        {
                            let prompt = win_state.prompt_draft.trim().to_string();
                            win_state.prompt_draft.clear();
                            actions.push(AgentWindowAction::SendPrompt {
                                agent_id: agent.id,
                                prompt,
                                permission_override: None,
                            });
                        }
                    }

                    if !status.is_busy() && !terminal_live {
                        ui.label(
                            RichText::new("Enter")
                                .monospace()
                                .size(typo.scaled_mono(9.5))
                                .color(pal.text_muted),
                        );
                    }
                });
            });
        });

    frame_resp.response.rect.height()
}

fn show_terminal_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    labs: &[Lab],
    status: &AgentStatus,
    terminal: Option<&mut TerminalSession>,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let session_txt = agent
        .session_id
        .as_deref()
        .map(|s| format!("Session: {}", crate::runtime::protocol::truncate_str(s, 14)))
        .unwrap_or_else(|| "New session".to_string());

    let Some(term) = terminal else {
        let program = match agent.provider {
            Provider::Claude => "claude",
            Provider::Agy => "agy",
        };
        let folder = labs
            .iter()
            .find(|l| l.id == agent.lab_id)
            .map(|l| l.root_path.display().to_string())
            .unwrap_or_default();

        ui.add_space(6.0);
        egui::Frame::NONE
            .fill(pal.bg_lab)
            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("INTERACTIVE CLI TERMINAL")
                        .monospace()
                        .size(typo.scaled_mono(10.5))
                        .strong()
                        .color(pal.accent_brand),
                );
                ui.add_space(5.0);
                ui.label(
                    RichText::new(format!(
                        "Run the interactive `{program}` CLI for {}.",
                        agent.name
                    ))
                    .color(pal.text_primary),
                );
                let resume_note = match (agent.provider, agent.session_id.is_some()) {
                    (_, true) => {
                        "It resumes this agent's current session, so chat and terminal share one conversation."
                    }
                    (Provider::Claude, false) => {
                        "It starts a new session and binds it to this agent."
                    }
                    (Provider::Agy, false) => {
                        "It starts a new conversation. agy cannot report its ID up front, so it is not bound to this agent."
                    }
                };
                ui.label(
                    RichText::new(resume_note)
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_muted),
                );
                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(pal.bg_input)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("DIR  {folder}"))
                                .size(typo.scaled_mono(10.5))
                                .monospace()
                                .color(pal.text_secondary),
                        );
                        ui.label(
                            RichText::new(&session_txt)
                                .size(typo.scaled_mono(10.0))
                                .monospace()
                                .color(pal.text_muted),
                        );
                    });
                ui.add_space(10.0);
                let busy = status.is_busy();
                let start_btn = egui::Button::new(
                    RichText::new("Start Terminal")
                        .monospace()
                        .size(typo.scaled_mono(11.0))
                        .strong()
                        .color(if busy { pal.text_muted } else { pal.accent_brand }),
                )
                .fill(if busy {
                    pal.bg_lab
                } else {
                    Color32::from_rgba_unmultiplied(
                        pal.accent_brand.r(),
                        pal.accent_brand.g(),
                        pal.accent_brand.b(),
                        32,
                    )
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if busy {
                        pal.border_subtle
                    } else {
                        pal.accent_brand
                    },
                ));
                let resp = ui.add_enabled(!busy, start_btn);
                if busy {
                    resp.on_disabled_hover_text("Wait for the running turn to finish");
                } else if resp.clicked() {
                    actions.push(AgentWindowAction::StartTerminal(agent.id));
                }
            });
        return;
    };

    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                if term.has_exited() {
                    let code = term
                        .exit_code()
                        .map(|c| format!("exit code {c}"))
                        .unwrap_or_else(|| "no exit code".to_string());
                    paint_status_dot(ui, pal.color_warn, false, 3.0);
                    ui.label(
                        RichText::new(format!("CLI exited ({code})"))
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .color(pal.color_warn),
                    );
                    if ui.button("Restart").clicked() {
                        actions.push(AgentWindowAction::CloseTerminal(agent.id));
                        actions.push(AgentWindowAction::StartTerminal(agent.id));
                    }
                    if ui.button("Close").clicked() {
                        actions.push(AgentWindowAction::CloseTerminal(agent.id));
                    }
                } else {
                    paint_status_dot(ui, pal.color_running, true, 3.0);
                    if ui
                        .button(
                            RichText::new("Stop Terminal")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.color_error),
                        )
                        .on_hover_text("Kill the CLI process (SIGHUP)")
                        .clicked()
                    {
                        actions.push(AgentWindowAction::StopTerminal(agent.id));
                    }
                }
                if let Some(title) = term.title() {
                    ui.label(
                        RichText::new(title)
                            .monospace()
                            .size(typo.scaled_mono(10.0))
                            .color(pal.text_secondary),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(&session_txt)
                            .monospace()
                            .size(typo.scaled_mono(10.0))
                            .color(pal.text_muted),
                    );
                });
            });
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&term.command_line)
                        .size(typo.scaled_mono(9.8))
                        .monospace()
                        .color(pal.text_muted),
                )
                .truncate(),
            )
            .on_hover_text(&term.command_line);
        });
    ui.add_space(4.0);
    terminal_view::show_terminal(ui, term, ("agent_term", agent.id));
}

fn show_actions_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    action_log: &[ActionLogEntry],
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let mine: Vec<&ActionLogEntry> = action_log.iter().filter(|e| e.actor == agent.id).collect();
    if mine.is_empty() {
        egui::Frame::NONE
            .fill(pal.bg_lab)
            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("NO OVERSEER ACTIONS YET")
                        .monospace()
                        .size(typo.scaled_mono(10.5))
                        .strong()
                        .color(pal.text_secondary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Actions this overseer asks for in agentlab-actions blocks appear here. \
                         Deletes, unlinks, and bypass changes wait for your approval.",
                    )
                    .size(typo.scaled_ui(11.5))
                    .color(pal.text_muted),
                );
            });
        return;
    }

    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);
    egui::ScrollArea::vertical()
        .id_salt(("actions_scroll", agent.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(scroll_inner_w);
            // Pending first, then newest first.
            let mut ordered = mine;
            ordered.sort_by_key(|e| (!e.is_pending(), std::cmp::Reverse(e.at)));
            for entry in ordered {
                let (label, color, detail) = match &entry.status {
                    ActionStatus::Applied(m) => ("APPLIED", pal.color_running, m),
                    ActionStatus::Pending(m) => ("PENDING", pal.color_warn, m),
                    ActionStatus::Rejected(m) => ("REJECTED", pal.color_error, m),
                };
                let card_stroke = if entry.is_pending() {
                    Stroke::new(1.0_f32, pal.color_warn.linear_multiply(0.75))
                } else {
                    Stroke::new(1.0_f32, pal.border_subtle)
                };
                egui::Frame::NONE
                    .fill(pal.bg_lab)
                    .stroke(card_stroke)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(9, 7))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::pill(ui, label, color);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(
                                            entry
                                                .at
                                                .with_timezone(&Local)
                                                .format("%H:%M:%S")
                                                .to_string(),
                                        )
                                        .monospace()
                                        .size(typo.scaled_mono(10.0))
                                        .color(pal.text_muted),
                                    );
                                },
                            );
                        });
                        ui.add_space(3.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(entry.action.describe())
                                    .strong()
                                    .color(pal.text_primary),
                            )
                            .wrap(),
                        );
                        if !detail.is_empty() {
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(detail.as_str())
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                        }
                        if entry.is_pending()
                            || matches!(
                                (&entry.status, entry.target),
                                (ActionStatus::Applied(_), Some(_))
                            )
                        {
                            ui.add_space(5.0);
                            ui.horizontal(|ui| {
                                if entry.is_pending() {
                                    if ui
                                        .button(
                                            RichText::new("Approve")
                                                .monospace()
                                                .size(typo.scaled_mono(10.5))
                                                .color(pal.color_running)
                                                .strong(),
                                        )
                                        .clicked()
                                    {
                                        actions.push(AgentWindowAction::ApproveAction(entry.id));
                                    }
                                    if ui
                                        .button(
                                            RichText::new("Reject")
                                                .monospace()
                                                .size(typo.scaled_mono(10.5))
                                                .color(pal.color_error),
                                        )
                                        .clicked()
                                    {
                                        actions.push(AgentWindowAction::RejectAction(entry.id));
                                    }
                                } else if let (ActionStatus::Applied(_), Some(target)) =
                                    (&entry.status, entry.target)
                                {
                                    if ui.small_button("Go to target").clicked() {
                                        actions.push(AgentWindowAction::JumpToTarget(target));
                                    }
                                }
                            });
                        }
                    });
                ui.add_space(5.0);
            }
        });
}

fn show_status_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    status: &AgentStatus,
    activities: &[ActivityEntry],
    custom_presets: &[BehaviorPreset],
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let status_col = theme::status_color(status);

    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("CURRENT STATE")
                        .monospace()
                        .size(typo.scaled_mono(10.0))
                        .strong()
                        .color(pal.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::pill(ui, &status.short_text(), status_col);
                });
            });

            ui.add_space(6.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(6.0);

            let role_txt = resolve_role_name(agent, custom_presets);
            let personality_txt = agent
                .personality_id
                .as_deref()
                .and_then(|id| find_preset_by_id(id, custom_presets))
                .map(|p| p.name)
                .unwrap_or_else(|| "None".to_string());

            egui::Grid::new(("status_meta_grid", agent.id))
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("STATION")
                            .monospace()
                            .size(typo.scaled_mono(10.0))
                            .color(pal.text_muted),
                    );
                    ui.label(
                        RichText::new(status.target_station().short_label())
                            .monospace()
                            .size(typo.scaled_mono(11.0))
                            .color(pal.text_primary),
                    );
                    ui.end_row();

                    ui.label(
                        RichText::new("ROLE")
                            .monospace()
                            .size(typo.scaled_mono(10.0))
                            .color(pal.text_muted),
                    );
                    ui.label(
                        RichText::new(format!("{role_txt}  ·  Personality: {personality_txt}"))
                            .size(typo.scaled_ui(11.5))
                            .color(pal.text_secondary),
                    );
                    ui.end_row();
                });

            if let AgentStatus::Error(ref err) = status {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(pal.msg_system_bg)
                    .stroke(Stroke::new(1.0_f32, pal.color_error.linear_multiply(0.65)))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            RichText::new(err)
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.color_error),
                        );
                    });
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if status.is_busy()
                    && ui
                        .button(
                            RichText::new("Cancel Active Turn")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.color_error),
                        )
                        .clicked()
                {
                    actions.push(AgentWindowAction::CancelTurn(agent.id));
                }
                if ui
                    .button(
                        RichText::new("Reset Session")
                            .monospace()
                            .size(typo.scaled_mono(10.5)),
                    )
                    .clicked()
                {
                    actions.push(AgentWindowAction::ResetSession(agent.id));
                }
            });
        });

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("LIVE ACTIVITY FEED")
                .monospace()
                .size(typo.scaled_mono(10.5))
                .strong()
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{} events", activities.len()))
                    .monospace()
                    .size(typo.scaled_mono(10.0))
                    .color(pal.text_muted),
            );
        });
    });
    ui.add_space(4.0);

    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);
    egui::ScrollArea::vertical()
        .id_salt(("activity_scroll", agent.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(scroll_inner_w);
            if activities.is_empty() {
                ui.label(
                    RichText::new("No activity recorded yet in this session.")
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_muted),
                );
                return;
            }
            let total = activities.len();
            for (idx, entry) in activities.iter().rev().enumerate() {
                let is_last = idx + 1 == total;
                ui.horizontal_top(|ui| {
                    let (rail_rect, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::hover());
                    let p = ui.painter();
                    let cx = rail_rect.center().x;
                    let cy = rail_rect.center().y;
                    let end_y = if is_last {
                        cy
                    } else {
                        rail_rect.bottom() + 4.0
                    };
                    p.line_segment(
                        [Pos2::new(cx, rail_rect.top() - 2.0), Pos2::new(cx, end_y)],
                        Stroke::new(1.0_f32, pal.border_subtle),
                    );
                    p.circle_filled(Pos2::new(cx, cy), 2.3, pal.color_thinking);

                    ui.label(
                        RichText::new(
                            entry
                                .timestamp
                                .with_timezone(&Local)
                                .format("%H:%M:%S")
                                .to_string(),
                        )
                        .monospace()
                        .size(typo.scaled_mono(10.0))
                        .color(pal.text_muted),
                    );
                    ui.label(
                        RichText::new(&entry.kind)
                            .monospace()
                            .strong()
                            .size(typo.scaled_mono(10.5))
                            .color(pal.color_thinking),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&entry.detail)
                                .size(typo.scaled_ui(11.5))
                                .color(pal.text_primary),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(2.0);
            }
        });
}

fn show_usage_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    stats: &AgentUsageStats,
    agy_quota: Option<&AgyQuotaSnapshot>,
    claude_stats: Option<&ClaudeUsageSnapshot>,
) {
    let pal = theme::palette();
    let typo = theme::typography();

    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);
    egui::ScrollArea::vertical()
        .id_salt(("usage_scroll", agent.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(scroll_inner_w);
            ui.label(
                RichText::new("AGENT TRACKED USAGE")
                    .monospace()
                    .size(typo.scaled_mono(10.5))
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(6.0);

            // Responsive KPI strip: 4-up on standard widths, 2x2 on narrow or large-font views
            let total_tok = stats.input_tokens + stats.output_tokens;
            let kpis = [
                ("TURNS", stats.total_turns.to_string(), pal.text_primary),
                (
                    "TOOLS",
                    stats.total_tool_calls.to_string(),
                    pal.color_thinking,
                ),
                ("TOKENS", format_num(total_tok), pal.accent_brand),
                (
                    "ACTIVE",
                    format!("{:.1}s", stats.total_duration_secs),
                    pal.text_primary,
                ),
            ];
            let cols = if scroll_inner_w < 380.0 || typo.mono_font_size > 13.5 {
                2usize
            } else {
                4usize
            };
            let gap = 6.0;
            let tile_w = ((scroll_inner_w - gap * (cols as f32 - 1.0) - 4.0) / cols as f32).max(72.0);
            for row in kpis.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (label, val, val_col) in row {
                        egui::Frame::NONE
                            .fill(pal.bg_lab)
                            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                let inner_tile_w = (tile_w - 18.0).max(40.0);
                                ui.set_min_width(inner_tile_w);
                                ui.set_max_width(inner_tile_w);
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(*label)
                                                .monospace()
                                                .size(typo.scaled_mono(9.2))
                                                .color(pal.text_muted),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(val)
                                                .monospace()
                                                .size(typo.scaled_mono(13.0))
                                                .strong()
                                                .color(*val_col),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                    }
                });
                if cols == 2 {
                    ui.add_space(4.0);
                }
            }

            ui.add_space(8.0);

            // Detailed token breakdown table
            egui::Frame::NONE
                .fill(pal.bg_lab)
                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::Grid::new(("agent_stats_grid", agent.id))
                        .num_columns(2)
                        .spacing([20.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Input Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.input_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Output Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.output_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Thinking Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.thinking_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Cache Read Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.cache_read_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Last Active")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            let last = stats
                                .last_active
                                .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
                                .unwrap_or_else(|| "Never".to_string());
                            ui.label(
                                RichText::new(last)
                                    .monospace()
                                    .size(typo.scaled_mono(10.5))
                                    .color(pal.text_muted),
                            );
                            ui.end_row();
                        });
                });

            ui.add_space(12.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(10.0);

            match agent.provider {
                Provider::Agy => {
                    ui.label(
                        RichText::new("GOOGLE AI / ANTIGRAVITY SUBSCRIPTION QUOTA")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.color_agy),
                    );
                    ui.add_space(6.0);
                    if let Some(q) = agy_quota {
                        for g in &q.groups {
                            egui::Frame::NONE
                                .fill(pal.bg_lab)
                                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(
                                        RichText::new(&g.name)
                                            .strong()
                                            .size(typo.scaled_ui(12.0))
                                            .color(pal.text_primary),
                                    );
                                    ui.add_space(5.0);
                                    for b in &g.buckets {
                                        let rem_pct = b.remaining_percent();
                                        let used_pct = b.used_percent();
                                        let frac = (used_pct / 100.0).clamp(0.0, 1.0);
                                        let bar_col = quota_bar_color(rem_pct, &pal);
                                        ui.label(
                                            RichText::new(format!(
                                                "{} — {:.0}% used ({:.0}% remaining)",
                                                b.name, used_pct, rem_pct
                                            ))
                                            .size(typo.scaled_ui(11.5))
                                            .color(pal.text_secondary),
                                        );
                                        paint_quota_bar(ui, frac, bar_col);
                                        if let Some(ref desc) = b.description {
                                            ui.label(
                                                RichText::new(desc)
                                                    .size(typo.scaled_ui(10.5))
                                                    .color(pal.text_muted),
                                            );
                                        }
                                        ui.add_space(5.0);
                                    }
                                });
                            ui.add_space(6.0);
                        }
                        let updated = q
                            .fetched_at
                            .with_timezone(&Local)
                            .format("%H:%M:%S")
                            .to_string();
                        ui.label(
                            RichText::new(format!("Updated {updated} via `agy usage --json`"))
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new("Fetching `agy usage --json`...")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.text_muted),
                        );
                    }
                }
                Provider::Claude => {
                    ui.label(
                        RichText::new("CLAUDE CODE SUBSCRIPTION ACTIVITY")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.color_claude),
                    );
                    ui.add_space(6.0);
                    if let Some(cs) = claude_stats {
                        let now = Utc::now();
                        let active_rls = cs.active_rate_limits(now);
                        if !active_rls.is_empty() {
                            egui::Frame::NONE
                                .fill(pal.bg_lab)
                                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(
                                        RichText::new("LIVE RATE-LIMIT WINDOWS")
                                            .monospace()
                                            .size(typo.scaled_mono(10.0))
                                            .strong()
                                            .color(pal.text_secondary),
                                    );
                                    ui.add_space(5.0);
                                    for rl in &active_rls {
                                        let rem = rl.remaining_percent();
                                        let used = rl.used_percent();
                                        let frac = (used / 100.0).clamp(0.0, 1.0);
                                        let bar_col = quota_bar_color(rem, &pal);
                                        ui.label(
                                            RichText::new(format!(
                                                "{} — {:.0}% used ({:.0}% remaining)",
                                                rl.window, used, rem
                                            ))
                                            .size(typo.scaled_ui(11.5))
                                            .color(pal.text_primary),
                                        );
                                        paint_quota_bar(ui, frac, bar_col);
                                        if let Some(resets) = rl.resets_at {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Resets at {}",
                                                    resets
                                                        .with_timezone(&Local)
                                                        .format("%Y-%m-%d %H:%M")
                                                ))
                                                .monospace()
                                                .size(typo.scaled_mono(9.8))
                                                .color(pal.text_muted),
                                            );
                                        }
                                        ui.add_space(5.0);
                                    }
                                });
                            ui.add_space(6.0);
                        } else {
                            ui.label(
                                RichText::new(
                                    "Live 5h/7d rate-limit bars appear automatically after running a Claude turn.",
                                )
                                .size(typo.scaled_ui(11.0))
                                .color(pal.text_muted),
                            );
                            ui.add_space(6.0);
                        }

                        egui::Frame::NONE
                            .fill(pal.bg_lab)
                            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Today: {} prompts · {} sessions",
                                            format_num(cs.prompts_today),
                                            cs.sessions_today
                                        ))
                                        .size(typo.scaled_ui(11.5))
                                        .color(pal.text_primary),
                                    );
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "Last 7 Days: {} prompts · {} sessions",
                                        format_num(cs.prompts_7d),
                                        cs.sessions_7d
                                    ))
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                                );
                                if !cs.recent_days.is_empty() {
                                    ui.add_space(6.0);
                                    paint_hairline(ui, pal.border_subtle);
                                    ui.add_space(5.0);
                                    let max_msgs = cs
                                        .recent_days
                                        .iter()
                                        .map(|d| d.message_count)
                                        .max()
                                        .unwrap_or(1)
                                        .max(1) as f32;
                                    for day in cs.recent_days.iter().rev() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&day.date)
                                                    .monospace()
                                                    .size(typo.scaled_mono(10.5))
                                                    .color(pal.text_muted),
                                            );
                                            let bar_frac = (day.message_count as f32 / max_msgs)
                                                .clamp(0.05, 1.0);
                                            let (bar_r, _) = ui.allocate_exact_size(
                                                egui::vec2(48.0, 8.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                bar_r,
                                                CornerRadius::same(2),
                                                pal.bg_input,
                                            );
                                            let fill_r = Rect::from_min_size(
                                                bar_r.min,
                                                Vec2::new(bar_r.width() * bar_frac, bar_r.height()),
                                            );
                                            ui.painter().rect_filled(
                                                fill_r,
                                                CornerRadius::same(2),
                                                pal.color_claude.linear_multiply(0.8),
                                            );
                                            let tools_str = if day.tool_call_count > 0 {
                                                format!(" · {} tools", day.tool_call_count)
                                            } else {
                                                String::new()
                                            };
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} prompts · {} sess{}",
                                                    day.message_count, day.session_count, tools_str
                                                ))
                                                .size(typo.scaled_ui(11.0))
                                                .color(pal.text_secondary),
                                            );
                                        });
                                    }
                                }
                            });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("Source: ~/.claude/{}", cs.source))
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(
                                "No ~/.claude/history.jsonl or stats-cache.json found yet.",
                            )
                            .color(pal.text_muted),
                        );
                    }
                }
            }
        });
}

fn show_config_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    labs: &[Lab],
    agy_models: &[ModelOption],
    custom_presets: &[BehaviorPreset],
    win_state: &mut AgentWindowState,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    if win_state.config_draft.is_none() {
        win_state.config_baseline = Some(agent.clone());
        win_state.custom_model_input = agent.model.clone().unwrap_or_default();
    }
    let mut open_avatar_picker = false;
    let draft = win_state.config_draft.get_or_insert_with(|| agent.clone());

    let spacing_y = ui.spacing().item_spacing.y;
    let footer_h = 44.0 + spacing_y * 2.0 + 10.0;
    let scroll_h = (ui.available_height() - footer_h).max(120.0);
    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);

    egui::ScrollArea::vertical()
        .id_salt(("config_scroll", agent.id))
        .max_height(scroll_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(scroll_inner_w);
            // Section 1: Identity
            config_section(ui, "IDENTITY", |ui| {
                egui::Grid::new(("agent_cfg_identity", agent.id))
                    .num_columns(2)
                    .spacing([12.0, 7.0])
                    .show(ui, |ui| {
                        ui.label("Name:");
                        ui.text_edit_singleline(&mut draft.name);
                        ui.end_row();

                        ui.label("Role:");
                        if persona_dialog::show_role_picker(
                            ui,
                            ("cfg_role", agent.id),
                            &mut draft.role_id,
                            &mut draft.role,
                            custom_presets,
                        ) {
                            actions.push(AgentWindowAction::OpenPersonaManager(PresetKind::Role));
                        }
                        ui.end_row();

                        ui.label("Personality:");
                        if persona_dialog::show_personality_picker(
                            ui,
                            ("cfg_personality", agent.id),
                            &mut draft.personality_id,
                            custom_presets,
                        ) {
                            actions.push(AgentWindowAction::OpenPersonaManager(
                                PresetKind::Personality,
                            ));
                        }
                        ui.end_row();

                        ui.label("Assigned Lab:");
                        let cur_lab_name = labs
                            .iter()
                            .find(|l| l.id == draft.lab_id)
                            .map(|l| l.name.clone())
                            .unwrap_or_else(|| "Select Lab".to_string());
                        if agent.is_overseer() {
                            ui.label(format!("{cur_lab_name} ({})", agent.kind.label()));
                        } else {
                            egui::ComboBox::from_id_salt(("cfg_lab", agent.id))
                                .selected_text(cur_lab_name)
                                .show_ui(ui, |ui| {
                                    for lab in labs.iter().filter(|l| !l.is_command()) {
                                        ui.selectable_value(&mut draft.lab_id, lab.id, &lab.name);
                                    }
                                });
                        }
                        ui.end_row();

                        ui.label("Avatar Image:");
                        avatar_editor::show_avatar_image_row(
                            ui,
                            &mut draft.avatar_image,
                            &mut open_avatar_picker,
                        );
                        ui.end_row();

                        let has_image = draft.avatar_image.is_some();

                        ui.label("Avatar Shape:");
                        ui.add_enabled_ui(!has_image, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for shape in AvatarShape::ALL {
                                    ui.selectable_value(
                                        &mut draft.avatar_shape,
                                        shape,
                                        shape.label(),
                                    );
                                }
                            });
                        });
                        ui.end_row();

                        ui.label("Avatar Color:");
                        ui.add_enabled_ui(!has_image, |ui| {
                            avatar_editor::show_avatar_color_row(
                                ui,
                                ("cfg_avatar_color", agent.id),
                                &mut draft.avatar_color,
                            );
                        });
                        ui.end_row();
                    });
            });

            ui.add_space(8.0);

            // Section 2: Runtime & Model
            config_section(ui, "RUNTIME & MODEL", |ui| {
                egui::Grid::new(("agent_cfg_runtime", agent.id))
                    .num_columns(2)
                    .spacing([12.0, 7.0])
                    .show(ui, |ui| {
                        ui.label("Backend CLI:");
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(
                                &mut draft.provider,
                                Provider::Agy,
                                "Antigravity (agy)",
                            );
                            ui.selectable_value(
                                &mut draft.provider,
                                Provider::Claude,
                                "Claude Code",
                            );
                        });
                        ui.end_row();

                        ui.label("Model:");
                        let selected_model_txt = draft
                            .model
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("CLI Default")
                            .to_string();
                        egui::ComboBox::from_id_salt(("cfg_model", agent.id))
                            .selected_text(selected_model_txt)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(draft.model.is_none(), "CLI Default")
                                    .clicked()
                                {
                                    draft.model = None;
                                    win_state.custom_model_input.clear();
                                }
                                match draft.provider {
                                    Provider::Agy => {
                                        for m in agy_models {
                                            let is_sel =
                                                draft.model.as_deref() == Some(m.id.as_str());
                                            if ui
                                                .selectable_label(
                                                    is_sel,
                                                    format!("{} ({})", m.label, m.id),
                                                )
                                                .clicked()
                                            {
                                                draft.model = Some(m.id.clone());
                                                win_state.custom_model_input = m.id.clone();
                                            }
                                        }
                                    }
                                    Provider::Claude => {
                                        for (id, label) in [
                                            ("sonnet", "Claude Sonnet (latest)"),
                                            ("opus", "Claude Opus (latest)"),
                                            ("haiku", "Claude Haiku (latest)"),
                                        ] {
                                            let is_sel = draft.model.as_deref() == Some(id);
                                            if ui.selectable_label(is_sel, label).clicked() {
                                                draft.model = Some(id.to_string());
                                                win_state.custom_model_input = id.to_string();
                                            }
                                        }
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("Custom Model ID:");
                        if ui
                            .text_edit_singleline(&mut win_state.custom_model_input)
                            .changed()
                        {
                            let trimmed = win_state.custom_model_input.trim();
                            draft.model = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            };
                        }
                        ui.end_row();

                        ui.label("Reasoning Effort:");
                        let effort_txt = draft.effort.map(|e| e.label()).unwrap_or("Default");
                        egui::ComboBox::from_id_salt(("cfg_effort", agent.id))
                            .selected_text(effort_txt)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut draft.effort, None, "Default");
                                for e in EffortLevel::ALL {
                                    ui.selectable_value(&mut draft.effort, Some(e), e.label());
                                }
                            });
                        ui.end_row();
                    });
            });

            ui.add_space(8.0);

            // Section 3: Permissions
            config_section(ui, "PERMISSIONS & GUARDRAILS", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Permission Mode:");
                    egui::ComboBox::from_id_salt(("cfg_perm", agent.id))
                        .selected_text(draft.permission_mode.label())
                        .show_ui(ui, |ui| {
                            for m in PermissionMode::ALL {
                                ui.selectable_value(&mut draft.permission_mode, m, m.label())
                                    .on_hover_text(m.description());
                            }
                        });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(draft.permission_mode.description())
                        .size(typo.scaled_ui(11.0))
                        .color(theme::permission_color(draft.permission_mode)),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Browser Access:");
                    egui::ComboBox::from_id_salt(("cfg_browser", agent.id))
                        .selected_text(draft.browser_access.label())
                        .show_ui(ui, |ui| {
                            for mode in BrowserAccess::ALL {
                                ui.selectable_value(&mut draft.browser_access, mode, mode.label())
                                    .on_hover_text(mode.description());
                            }
                        });
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new(draft.browser_access.description())
                        .size(typo.scaled_ui(11.0))
                        .color(pal.text_secondary),
                );
                if draft.browser_access == BrowserAccess::Attach {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("This agent can act in your logged-in Chrome profile.")
                            .size(typo.scaled_ui(11.0))
                            .strong()
                            .color(pal.color_error),
                    );
                }
                if agent.is_overseer() {
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut draft.memory_auto_prune,
                        format!("Automatically remove old memories ({MEMORY_TTL_DAYS} days)"),
                    )
                    .on_hover_text(
                        "Locked notes are never removed automatically. The hard cap still applies when off.",
                    );
                }
            });

            ui.add_space(8.0);

            // Section 4: Instructions & Extra Folders
            config_section(ui, "INSTRUCTIONS & EXTRA FOLDERS", |ui| {
                ui.label(
                    RichText::new("System Persona / Instructions:")
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_secondary),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut draft.system_prompt)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("Optional custom instructions for this agent..."),
                );

                ui.add_space(8.0);
                ui.label(
                    RichText::new("Agent Extra Folders (--add-dir):")
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_secondary),
                );
                let mut remove_idx = None;
                for (i, d) in draft.extra_dirs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(d.display().to_string())
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.text_primary),
                        );
                        if ui.small_button("x").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(idx) = remove_idx {
                    draft.extra_dirs.remove(idx);
                }
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut win_state.new_extra_dir);
                    if ui.button("Add Dir").clicked() {
                        let p = PathBuf::from(win_state.new_extra_dir.trim());
                        if !win_state.new_extra_dir.trim().is_empty()
                            && !draft.extra_dirs.contains(&p)
                        {
                            draft.extra_dirs.push(p);
                            win_state.new_extra_dir.clear();
                        }
                    }
                });
            });
        });

    // Sticky bottom action bar with dirty-state indicator
    ui.add_space(4.0);
    paint_hairline(ui, pal.border_subtle);
    ui.add_space(6.0);

    let baseline = win_state.config_baseline.as_ref().unwrap_or(agent);
    let is_dirty = is_config_dirty(baseline, draft);
    let draft_for_save = draft.clone();
    if open_avatar_picker {
        win_state.avatar_picker = Some(ImagePickerState::new());
    }
    ui.horizontal(|ui| {
        let save_btn = egui::Button::new(
            RichText::new("Save Changes")
                .monospace()
                .size(typo.scaled_mono(10.5))
                .strong()
                .color(if is_dirty {
                    pal.accent_brand
                } else {
                    pal.text_primary
                }),
        )
        .fill(if is_dirty {
            Color32::from_rgba_unmultiplied(
                pal.accent_brand.r(),
                pal.accent_brand.g(),
                pal.accent_brand.b(),
                32,
            )
        } else {
            pal.bg_widget_inactive
        })
        .stroke(Stroke::new(
            1.0_f32,
            if is_dirty {
                pal.accent_brand
            } else {
                pal.border_subtle
            },
        ));
        if ui.add(save_btn).clicked() {
            actions.push(AgentWindowAction::SaveConfig(Box::new(
                draft_for_save.clone(),
            )));
        }

        if is_dirty {
            paint_status_dot(ui, pal.color_warn, false, 2.8);
            ui.label(
                RichText::new("Unsaved changes")
                    .monospace()
                    .size(typo.scaled_mono(10.0))
                    .color(pal.color_warn),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            match agent.kind {
                // The Environment Overseer cannot be deleted.
                AgentKind::EnvOverseer => {}
                AgentKind::LabOverseer => {
                    if ui
                        .button(
                            RichText::new("Delete Overseer")
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.color_error),
                        )
                        .on_hover_text(
                            "This Lab will have no overseer. It is not re-created on restart.",
                        )
                        .clicked()
                    {
                        actions.push(AgentWindowAction::DeleteAgent(agent.id));
                    }
                }
                AgentKind::Worker => {
                    if ui
                        .button(
                            RichText::new("Delete Agent")
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.color_error),
                        )
                        .clicked()
                    {
                        actions.push(AgentWindowAction::DeleteAgent(agent.id));
                    }
                }
            }
        });
    });
}

fn show_memory_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    memories: &[MemoryEntry],
    win_state: &mut AgentWindowState,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();

    // Clear stale editor/delete state if the note disappeared (e.g. auto-pruned).
    if let Some((edit_id, _)) = win_state.memory_edit.as_ref() {
        if !memories.iter().any(|m| m.id == *edit_id) {
            win_state.memory_edit = None;
        }
    }
    if let Some(arm_id) = win_state.memory_delete_armed {
        if !memories.iter().any(|m| m.id == arm_id) {
            win_state.memory_delete_armed = None;
        }
    }

    let total_bytes: usize = memories.iter().map(|m| m.note.len()).sum();
    let unlocked_count = memories.iter().filter(|m| !m.locked).count();
    let unlocked_bytes: usize = memories
        .iter()
        .filter(|m| !m.locked)
        .map(|m| m.note.len())
        .sum();
    let locked_bytes = total_bytes.saturating_sub(unlocked_bytes);
    let est_tokens = total_bytes.div_ceil(4);
    let warn = locked_bytes > LOCKED_WARN_BYTES
        || (agent.is_overseer()
            && (unlocked_count >= SOFT_NOTES || unlocked_bytes * 5 >= UNLOCKED_BUDGET_BYTES * 4));

    let meter = if agent.is_overseer() {
        let ttl = if agent.memory_auto_prune {
            format!("auto-remove {MEMORY_TTL_DAYS}d")
        } else {
            "auto-remove off".to_string()
        };
        format!(
            "{} notes, {:.1} KB (~{} tokens) · {unlocked_count}/{HARD_NOTES} unlocked ({:.1}/{:.1} KB) · {ttl}",
            memories.len(),
            total_bytes as f64 / 1024.0,
            est_tokens,
            unlocked_bytes as f64 / 1024.0,
            UNLOCKED_BUDGET_BYTES as f64 / 1024.0,
        )
    } else {
        format!(
            "{} notes, {:.1} KB (~{} tokens)",
            memories.len(),
            total_bytes as f64 / 1024.0,
            est_tokens,
        )
    };

    ui.label(
        RichText::new(meter)
            .monospace()
            .size(typo.scaled_mono(10.0))
            .color(if warn {
                pal.color_warn
            } else {
                pal.text_secondary
            }),
    );
    if locked_bytes > LOCKED_WARN_BYTES {
        ui.label(
            RichText::new(format!(
                "Locked notes total {:.1} KB (> {:.1} KB) and are included on every turn.",
                locked_bytes as f64 / 1024.0,
                LOCKED_WARN_BYTES as f64 / 1024.0
            ))
            .size(typo.scaled_ui(10.5))
            .color(pal.color_warn),
        );
    }
    if !agent.is_overseer() && agent.provider == Provider::Agy {
        ui.label(
            RichText::new(
                "Note: agy reads the system prompt on a conversation's first turn. Reset the session after changing notes.",
            )
            .size(typo.scaled_ui(10.5))
            .color(pal.text_muted),
        );
    }

    ui.add_space(6.0);
    // Add note form (user adds are automatically locked).
    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Add note (locked automatically)")
                    .monospace()
                    .size(typo.scaled_mono(10.0))
                    .color(pal.text_muted),
            );
            ui.add_space(3.0);
            ui.add(
                egui::TextEdit::multiline(&mut win_state.memory_new)
                    .id(egui::Id::new(("memory_new", agent.id)))
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text("Save a preference, decision, or convention..."),
            );
            ui.horizontal(|ui| {
                let chars = win_state.memory_new.trim().chars().count();
                let over_cap = chars > MAX_USER_NOTE_CHARS;
                let can_add = chars > 0 && !over_cap;
                if ui.add_enabled(can_add, egui::Button::new("Add")).clicked() {
                    let note = win_state.memory_new.trim().to_string();
                    win_state.memory_new.clear();
                    actions.push(AgentWindowAction::MemoryAdd {
                        agent_id: agent.id,
                        note,
                    });
                }
                ui.label(
                    RichText::new(format!("{chars}/{MAX_USER_NOTE_CHARS}"))
                        .monospace()
                        .size(typo.scaled_mono(9.5))
                        .color(if over_cap {
                            pal.color_error
                        } else {
                            pal.text_muted
                        }),
                );
            });
        });

    ui.add_space(6.0);

    if memories.is_empty() {
        let msg = if agent.is_overseer() {
            "No notes yet. This overseer saves durable facts here."
        } else {
            "Workers do not write memories yet. Notes you add here are sent to this agent with each task."
        };
        ui.add_space(12.0);
        ui.label(RichText::new(msg).color(pal.text_muted));
        return;
    }

    let now = Utc::now();
    egui::ScrollArea::vertical()
        .id_salt(("memory_scroll", agent.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for entry in memories {
                let age = format_memory_age(now, entry.updated_at);
                let is_editing = win_state
                    .memory_edit
                    .as_ref()
                    .is_some_and(|(id, _)| *id == entry.id);
                let delete_armed = win_state.memory_delete_armed == Some(entry.id);

                egui::Frame::NONE
                    .fill(pal.bg_lab)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if entry.locked {
                            pal.color_warn.linear_multiply(0.55)
                        } else {
                            pal.border_subtle
                        },
                    ))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(
                                RichText::new(format!("#{}", entry.id))
                                    .monospace()
                                    .size(typo.scaled_mono(9.8))
                                    .color(pal.text_muted),
                            );
                            if entry.locked {
                                ui.label(
                                    RichText::new("LOCKED")
                                        .monospace()
                                        .size(typo.scaled_mono(9.5))
                                        .strong()
                                        .color(pal.color_warn),
                                );
                            }
                            ui.label(
                                RichText::new(entry.source.ui_label())
                                    .monospace()
                                    .size(typo.scaled_mono(9.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(age)
                                    .monospace()
                                    .size(typo.scaled_mono(9.5))
                                    .color(pal.text_muted),
                            );
                        });

                        ui.add_space(3.0);
                        if is_editing {
                            let mut clear_edit = false;
                            if let Some((_, ref mut draft)) = win_state.memory_edit {
                                ui.add(
                                    egui::TextEdit::multiline(draft)
                                        .id(egui::Id::new(("memory_edit", entry.id)))
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.horizontal(|ui| {
                                    let chars = draft.trim().chars().count();
                                    let can_save = chars > 0 && chars <= MAX_USER_NOTE_CHARS;
                                    if ui
                                        .add_enabled(can_save, egui::Button::new("Save"))
                                        .clicked()
                                    {
                                        let note = draft.trim().to_string();
                                        clear_edit = true;
                                        actions.push(AgentWindowAction::MemoryEdit {
                                            id: entry.id,
                                            note,
                                        });
                                    }
                                    if ui.button("Cancel").clicked() {
                                        clear_edit = true;
                                    }
                                    ui.label(
                                        RichText::new(format!("{chars}/{MAX_USER_NOTE_CHARS}"))
                                            .monospace()
                                            .size(typo.scaled_mono(9.5))
                                            .color(if chars > MAX_USER_NOTE_CHARS {
                                                pal.color_error
                                            } else {
                                                pal.text_muted
                                            }),
                                    );
                                });
                            }
                            if clear_edit {
                                win_state.memory_edit = None;
                            }
                        } else {
                            ui.label(
                                RichText::new(&entry.note)
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_primary),
                            );
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let lock_label = if entry.locked { "Unlock" } else { "Lock" };
                                if ui.small_button(lock_label).clicked() {
                                    win_state.memory_delete_armed = None;
                                    actions.push(AgentWindowAction::MemorySetLocked {
                                        id: entry.id,
                                        locked: !entry.locked,
                                    });
                                }
                                if ui.small_button("Edit").clicked() {
                                    win_state.memory_delete_armed = None;
                                    win_state.memory_edit = Some((entry.id, entry.note.clone()));
                                }
                                if delete_armed {
                                    if ui
                                        .small_button(
                                            RichText::new("Confirm").color(pal.color_error),
                                        )
                                        .clicked()
                                    {
                                        win_state.memory_delete_armed = None;
                                        actions.push(AgentWindowAction::MemoryDelete(entry.id));
                                    }
                                    if ui.small_button("Cancel").clicked() {
                                        win_state.memory_delete_armed = None;
                                    }
                                } else if ui.small_button("Delete").clicked() {
                                    win_state.memory_delete_armed = Some(entry.id);
                                }
                            });
                        }
                    });
                ui.add_space(4.0);
            }
        });
}

fn format_memory_age(now: chrono::DateTime<Utc>, ts: chrono::DateTime<Utc>) -> String {
    let secs = (now - ts).num_seconds().max(0);
    let days = secs / 86_400;
    if days == 0 {
        "today".to_string()
    } else if days == 1 {
        "1d ago".to_string()
    } else if days < 14 {
        format!("{days}d ago")
    } else {
        format!("{}w ago", days / 7)
    }
}

fn config_section(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let pal = theme::palette();
    let typo = theme::typography();
    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .monospace()
                    .size(typo.scaled_mono(10.0))
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(5.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(6.0);
            add_contents(ui);
        });
}

pub fn is_config_dirty(live: &AgentConfig, draft: &AgentConfig) -> bool {
    live.name != draft.name
        || live.role != draft.role
        || live.role_id != draft.role_id
        || live.personality_id != draft.personality_id
        || live.lab_id != draft.lab_id
        || live.provider != draft.provider
        || live.model != draft.model
        || live.permission_mode != draft.permission_mode
        || live.effort != draft.effort
        || live.avatar_shape != draft.avatar_shape
        || live.avatar_color != draft.avatar_color
        || live.avatar_image != draft.avatar_image
        || live.system_prompt != draft.system_prompt
        || live.extra_dirs != draft.extra_dirs
        || live.memory_auto_prune != draft.memory_auto_prune
        || live.browser_access != draft.browser_access
}

// ---------------------------------------------------------------------------
// Painted Observatory Primitives (consistent 1.25px vector geometry)
// ---------------------------------------------------------------------------

fn paint_hairline(ui: &mut egui::Ui, color: Color32) {
    let w = ui.available_width().clamp(0.0, 2000.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, color),
    );
}

fn paint_status_dot(ui: &mut egui::Ui, color: Color32, pulse: bool, radius: f32) {
    let side = (radius * 2.0 + 4.0).max(8.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    if pulse {
        let t = ui.input(|i| i.time);
        let wave = ((t * 3.2).sin() * 0.5 + 0.5) as f32;
        let ring_col = Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            (40.0 + wave * 85.0) as u8,
        );
        p.circle_stroke(c, radius + 1.4 + wave * 0.9, Stroke::new(1.0_f32, ring_col));
    }
    p.circle_filled(c, radius, color);
}

fn paint_chevron(ui: &mut egui::Ui, open: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    let stroke = Stroke::new(1.25_f32, color);
    if open {
        p.line_segment(
            [Pos2::new(c.x - 3.0, c.y - 1.5), Pos2::new(c.x, c.y + 2.0)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(c.x, c.y + 2.0), Pos2::new(c.x + 3.0, c.y - 1.5)],
            stroke,
        );
    } else {
        p.line_segment(
            [Pos2::new(c.x - 1.5, c.y - 3.0), Pos2::new(c.x + 2.0, c.y)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(c.x + 2.0, c.y), Pos2::new(c.x - 1.5, c.y + 3.0)],
            stroke,
        );
    }
}

fn paint_agent_avatar(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    ring_col: Color32,
    is_overseer: bool,
    size: f32,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let center = rect.center();
    let radius = (size * 0.36).max(4.0);
    let image_tex = agent
        .avatar_image
        .as_ref()
        .and_then(|img| avatar_editor::avatar_texture(ui.ctx(), img));
    let p = ui.painter();
    let stroke = Stroke::new(1.4_f32, ring_col);

    if let Some(tex) = image_tex {
        avatar_editor::paint_circular_avatar_image(p, center, radius, &tex);
        p.circle_stroke(center, radius, stroke);
    } else {
        let body_col = theme::rgb(agent.avatar_color);
        let fill = Color32::from_rgba_unmultiplied(body_col.r(), body_col.g(), body_col.b(), 210);

        match agent.avatar_shape {
            AvatarShape::Circle => {
                p.circle_filled(center, radius, fill);
                p.circle_stroke(center, radius, stroke);
            }
            AvatarShape::RoundedSquare => {
                let r = Rect::from_center_size(center, Vec2::splat(radius * 1.8));
                let cr = CornerRadius::same((radius * 0.4).clamp(2.0, 6.0) as u8);
                p.rect_filled(r, cr, fill);
                p.rect_stroke(r, cr, stroke, egui::StrokeKind::Inside);
            }
            AvatarShape::Hexagon => {
                let pts: Vec<Pos2> = (0..6)
                    .map(|i| {
                        let a =
                            (i as f32) * std::f32::consts::TAU / 6.0 - std::f32::consts::FRAC_PI_6;
                        Pos2::new(
                            center.x + a.cos() * radius * 1.08,
                            center.y + a.sin() * radius * 1.08,
                        )
                    })
                    .collect();
                p.add(egui::Shape::convex_polygon(pts, fill, stroke));
            }
            AvatarShape::Diamond => {
                let r = radius * 1.15;
                let pts = vec![
                    Pos2::new(center.x, center.y - r),
                    Pos2::new(center.x + r, center.y),
                    Pos2::new(center.x, center.y + r),
                    Pos2::new(center.x - r, center.y),
                ];
                p.add(egui::Shape::convex_polygon(pts, fill, stroke));
            }
        }
    }

    if is_overseer {
        let ov_col = theme::rgb(crate::model::COMMAND_LAB_ACCENT);
        p.circle_stroke(center, radius + 2.8, Stroke::new(1.2_f32, ov_col));
    }
}

fn quota_bar_color(rem_pct: f32, pal: &theme::ThemePalette) -> Color32 {
    if rem_pct > 35.0 {
        pal.color_running
    } else if rem_pct > 15.0 {
        pal.color_warn
    } else {
        pal.color_error
    }
}

fn paint_quota_bar(ui: &mut egui::Ui, used_frac: f32, fill_col: Color32) {
    let pal = theme::palette();
    let w = (ui.available_width() - 2.0).clamp(80.0, 1200.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::hover());
    let p = ui.painter();

    p.rect_filled(rect, CornerRadius::same(2), pal.bg_input);
    let frac = used_frac.clamp(0.0, 1.0);
    if frac > 0.001 {
        let fill_rect =
            Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, rect.height()));
        p.rect_filled(fill_rect, CornerRadius::same(2), fill_col);
    }

    // Calibrated quarter tick marks (25%, 50%, 75%)
    for tick in [0.25_f32, 0.50, 0.75] {
        let x = rect.left() + rect.width() * tick;
        p.line_segment(
            [
                Pos2::new(x, rect.top() + 1.0),
                Pos2::new(x, rect.bottom() - 1.0),
            ],
            Stroke::new(1.0_f32, pal.bg_panel.linear_multiply(0.85)),
        );
    }

    p.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0_f32, pal.border_subtle),
        egui::StrokeKind::Inside,
    );
}

fn format_num(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}
