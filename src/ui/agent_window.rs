use chrono::{Local, Utc};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    find_preset_by_id, ActivityEntry, AgentConfig, AgentKind, AgentStatus, AgentUsageStats,
    AgyQuotaSnapshot, AvatarShape, BehaviorPreset, ChatMessage, ClaudeUsageSnapshot, EffortLevel,
    Lab, MessageRole, ModelOption, PermissionMode, PresetKind, Provider, ToolCallStatus,
};
use crate::overseer::log::{pending_count, ActionLogEntry, ActionStatus, LogTarget};
use crate::runtime::terminal::TerminalSession;
use crate::ui::{persona_dialog, terminal_view, theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentTab {
    #[default]
    Chat,
    Terminal,
    Status,
    Usage,
    Config,
    /// Overseers only: applied, pending and rejected actions.
    Actions,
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
) -> Vec<AgentWindowAction> {
    let mut actions = Vec::new();
    let mut is_open = true;
    let pal = theme::palette();

    let lab_name = labs
        .iter()
        .find(|l| l.id == agent.lab_id)
        .map(|l| l.name.as_str())
        .unwrap_or("Unknown Lab");

    let title = format!(
        "{} ({}) — {}",
        agent.name,
        agent.provider.short_badge(),
        lab_name
    );

    egui::Window::new(title)
        .id(egui::Id::new(("agent_win", agent.id)))
        .open(&mut is_open)
        .default_size([520.0, 560.0])
        .min_width(400.0)
        .min_height(380.0)
        .resizable(true)
        .show(ctx, |ui| {
            // Top summary header inside window
            ui.horizontal_wrapped(|ui| {
                theme::pill(
                    ui,
                    agent.provider.short_badge(),
                    theme::provider_color(agent.provider),
                );
                theme::pill(
                    ui,
                    agent.permission_mode.short_label(),
                    theme::permission_color(agent.permission_mode),
                );
                theme::pill(ui, &status.short_text(), theme::status_color(status));
                if let Some(ref m) = agent.model {
                    ui.label(RichText::new(m).size(11.0).color(pal.text_muted));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if status.is_busy()
                        && ui
                            .button(RichText::new("Stop").color(pal.color_error).strong())
                            .clicked()
                    {
                        actions.push(AgentWindowAction::CancelTurn(agent.id));
                    }
                });
            });

            ui.add_space(4.0);

            // Tab bar
            ui.horizontal(|ui| {
                ui.selectable_value(&mut win_state.active_tab, AgentTab::Chat, "Chat");
                let term_label = match terminal.as_deref() {
                    Some(t) if !t.has_exited() => "Terminal \u{25cf}",
                    _ => "Terminal",
                };
                ui.selectable_value(&mut win_state.active_tab, AgentTab::Terminal, term_label)
                    .on_hover_text("Interactive CLI for this agent, resuming the same session");
                ui.selectable_value(
                    &mut win_state.active_tab,
                    AgentTab::Status,
                    "Status & Activity",
                );
                ui.selectable_value(&mut win_state.active_tab, AgentTab::Usage, "Usage & Stats");
                if agent.is_overseer() {
                    let pending = pending_count(action_log, Some(agent.id));
                    let label = if pending > 0 {
                        format!("Actions ({pending})")
                    } else {
                        "Actions".to_string()
                    };
                    ui.selectable_value(&mut win_state.active_tab, AgentTab::Actions, label)
                        .on_hover_text("Actions this overseer asked for, and approvals");
                }
                // `changed`, not `clicked`: re-clicking the active tab must not
                // discard the unsaved draft.
                if ui
                    .selectable_value(&mut win_state.active_tab, AgentTab::Config, "Config")
                    .changed()
                {
                    win_state.config_draft = Some(agent.clone());
                    win_state.config_baseline = Some(agent.clone());
                    win_state.custom_model_input = agent.model.clone().unwrap_or_default();
                }
            });
            ui.separator();

            match win_state.active_tab {
                AgentTab::Chat => {
                    let terminal_live = terminal.as_deref().is_some_and(|t| !t.has_exited());
                    show_chat_tab(
                        ui,
                        agent,
                        status,
                        messages,
                        terminal_live,
                        win_state,
                        &mut actions,
                    );
                }
                AgentTab::Terminal => {
                    show_terminal_tab(ui, agent, labs, status, terminal, &mut actions);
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
            }
        });

    if !is_open {
        actions.push(AgentWindowAction::CloseWindow(agent.id));
    }

    actions
}

fn show_chat_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    status: &AgentStatus,
    messages: &[ChatMessage],
    terminal_live: bool,
    win_state: &mut AgentWindowState,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    if terminal_live {
        ui.label(
            RichText::new(
                "Terminal session active. Chat is paused so two processes do not write \
                 the same session. Stop the terminal to chat here again.",
            )
            .size(11.5)
            .color(pal.color_warn),
        );
        ui.add_space(4.0);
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
                24,
            ))
            .stroke(Stroke::new(1.0_f32, pal.color_warn))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Permission Approval Needed")
                        .color(pal.color_warn)
                        .strong(),
                );
                ui.label(RichText::new(reason).size(11.5));
                ui.horizontal(|ui| {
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
        ui.add_space(4.0);
    }

    let composer_h = 88.0;
    let scroll_h = (ui.available_height() - composer_h).max(120.0);

    egui::ScrollArea::vertical()
        .id_salt(("chat_scroll", agent.id))
        .max_height(scroll_h)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            if messages.is_empty() {
                ui.add_space(20.0);
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Start chatting with {} ({}) using your local subscription.\nNo API keys needed.",
                            agent.name,
                            agent.provider.label()
                        ))
                        .color(pal.text_muted),
                    );
                });
            }

            for msg in messages {
                let (bg, border, title_col) = match msg.role {
                    MessageRole::User => (
                        pal.msg_user_bg,
                        pal.color_agy.linear_multiply(0.55),
                        pal.color_agy,
                    ),
                    MessageRole::Assistant => (
                        pal.msg_assistant_bg,
                        pal.border_subtle,
                        pal.color_running,
                    ),
                    MessageRole::WorkflowHandoff => (
                        pal.msg_handoff_bg,
                        pal.color_handoff.linear_multiply(0.65),
                        pal.color_handoff,
                    ),
                    MessageRole::System => (
                        pal.msg_system_bg,
                        pal.color_error.linear_multiply(0.55),
                        pal.color_error,
                    ),
                };

                egui::Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let label = match msg.role {
                                MessageRole::Assistant => agent.name.as_str(),
                                other => other.label(),
                            };
                            ui.label(RichText::new(label).color(title_col).strong().size(11.5));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(msg.timestamp.format("%H:%M:%S").to_string())
                                            .size(10.0)
                                            .color(pal.text_muted),
                                    );
                                },
                            );
                        });

                        // Tool calls invoked during this message
                        if !msg.tool_calls.is_empty() {
                            ui.add_space(3.0);
                            egui::CollapsingHeader::new(
                                RichText::new(format!("Tools used ({})", msg.tool_calls.len()))
                                    .size(11.0)
                                    .color(pal.text_muted),
                            )
                            .id_salt(("msg_tools", msg.id))
                            .default_open(msg.streaming)
                            .show(ui, |ui| {
                                for tc in &msg.tool_calls {
                                    let tc_col = match tc.status {
                                        ToolCallStatus::Running => pal.color_thinking,
                                        ToolCallStatus::Completed => pal.color_running,
                                        ToolCallStatus::Failed => pal.color_error,
                                        ToolCallStatus::Blocked => pal.color_warn,
                                    };
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "[{}]",
                                                tc.station.short_label()
                                            ))
                                            .size(10.5)
                                            .color(tc_col)
                                            .monospace(),
                                        );
                                        ui.label(
                                            RichText::new(&tc.summary).size(11.0).monospace(),
                                        );
                                    });
                                }
                            });
                        }

                        if !msg.content.is_empty() {
                            let chat_size = theme::typography().chat_font_size.clamp(10.0, 22.0);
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
                        } else if msg.streaming {
                            ui.label(
                                RichText::new("Thinking...")
                                    .italics()
                                    .color(pal.color_thinking),
                            );
                        }
                    });
                ui.add_space(6.0);
            }
        });

    ui.separator();

    // Prompt composer
    // Explicit id: the banners above come and go, which would shift an auto id
    // and drop focus/cursor mid-typing.
    let text_edit = egui::TextEdit::multiline(&mut win_state.prompt_draft)
        .id_salt(("prompt_draft", agent.id))
        .desired_rows(2)
        .desired_width(f32::INFINITY)
        .hint_text("Message this agent... (Enter to send, Shift+Enter for new line)")
        // Only Shift+Enter inserts a newline; plain Enter is left for sending.
        .return_key(egui::KeyboardShortcut::new(
            egui::Modifiers::SHIFT,
            egui::Key::Enter,
        ));
    let resp = ui.add(text_edit);
    let enter_send =
        resp.has_focus() && ui.input(|i| !i.modifiers.shift && i.key_pressed(egui::Key::Enter));

    ui.horizontal(|ui| {
        let can_send =
            !win_state.prompt_draft.trim().is_empty() && !status.is_busy() && !terminal_live;
        if ui
            .add_enabled(can_send, egui::Button::new("Send"))
            .clicked()
            || (enter_send && can_send)
        {
            let prompt = win_state.prompt_draft.trim().to_string();
            win_state.prompt_draft.clear();
            actions.push(AgentWindowAction::SendPrompt {
                agent_id: agent.id,
                prompt,
                permission_override: None,
            });
        }

        if ui
            .button("New Session")
            .on_hover_text("Clear session ID and start a fresh conversation thread")
            .clicked()
        {
            actions.push(AgentWindowAction::ResetSession(agent.id));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let session_txt = agent
                .session_id
                .as_deref()
                .map(|s| format!("Session: {}", crate::runtime::protocol::truncate_str(s, 14)))
                .unwrap_or_else(|| "New session".to_string());
            ui.label(RichText::new(session_txt).size(10.5).color(pal.text_muted));
        });
    });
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
        ui.add_space(12.0);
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
            (Provider::Claude, false) => "It starts a new session and binds it to this agent.",
            (Provider::Agy, false) => {
                "It starts a new conversation. agy cannot report its ID up front, so it is not bound to this agent."
            }
        };
        ui.label(RichText::new(resume_note).size(11.5).color(pal.text_muted));
        ui.label(
            RichText::new(format!("Folder: {folder}"))
                .size(11.0)
                .monospace()
                .color(pal.text_muted),
        );
        ui.label(RichText::new(&session_txt).size(10.5).color(pal.text_muted));
        ui.add_space(8.0);
        let busy = status.is_busy();
        let resp = ui.add_enabled(!busy, egui::Button::new("Start terminal"));
        if busy {
            resp.on_disabled_hover_text("Wait for the running turn to finish");
        } else if resp.clicked() {
            actions.push(AgentWindowAction::StartTerminal(agent.id));
        }
        return;
    };

    ui.horizontal(|ui| {
        if term.has_exited() {
            let code = term
                .exit_code()
                .map(|c| format!("exit code {c}"))
                .unwrap_or_else(|| "no exit code".to_string());
            ui.label(RichText::new(format!("CLI exited ({code})")).color(pal.color_warn));
            if ui.button("Restart").clicked() {
                actions.push(AgentWindowAction::CloseTerminal(agent.id));
                actions.push(AgentWindowAction::StartTerminal(agent.id));
            }
            if ui.button("Close").clicked() {
                actions.push(AgentWindowAction::CloseTerminal(agent.id));
            }
        } else if ui
            .button(RichText::new("Stop terminal").color(pal.color_error))
            .on_hover_text("Kill the CLI process (SIGHUP)")
            .clicked()
        {
            actions.push(AgentWindowAction::StopTerminal(agent.id));
        }
        if let Some(title) = term.title() {
            ui.label(RichText::new(title).size(10.5).color(pal.text_secondary));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(&session_txt).size(10.5).color(pal.text_muted));
        });
    });
    ui.label(
        RichText::new(&term.command_line)
            .size(10.0)
            .monospace()
            .color(pal.text_muted),
    )
    .on_hover_text(&term.command_line);
    ui.add_space(2.0);
    terminal_view::show_terminal(ui, term, ("agent_term", agent.id));
}

fn show_actions_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    action_log: &[ActionLogEntry],
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let mine: Vec<&ActionLogEntry> = action_log.iter().filter(|e| e.actor == agent.id).collect();
    if mine.is_empty() {
        ui.label(
            RichText::new(
                "No actions yet. Actions this overseer asks for in agentlab-actions \
                 blocks appear here. Deletes, unlinks and bypass changes wait for your approval.",
            )
            .color(pal.text_muted),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt(("actions_scroll", agent.id))
        .show(ui, |ui| {
            // Pending first, then newest first.
            let mut ordered = mine;
            ordered.sort_by_key(|e| (!e.is_pending(), std::cmp::Reverse(e.at)));
            for entry in ordered {
                let (label, color, detail) = match &entry.status {
                    ActionStatus::Applied(m) => ("APPLIED", pal.color_running, m),
                    ActionStatus::Pending(m) => ("PENDING", pal.color_warn, m),
                    ActionStatus::Rejected(m) => ("REJECTED", pal.color_error, m),
                };
                egui::Frame::NONE
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            theme::pill(ui, label, color);
                            ui.label(
                                RichText::new(entry.at.with_timezone(&Local).format("%H:%M:%S").to_string())
                                    .size(10.5)
                                    .color(pal.text_muted),
                            );
                            ui.label(RichText::new(entry.action.describe()).strong());
                        });
                        ui.label(RichText::new(detail.as_str()).size(11.0));
                        ui.horizontal(|ui| {
                            if entry.is_pending() {
                                if ui
                                    .button(RichText::new("Approve").color(pal.color_running).strong())
                                    .clicked()
                                {
                                    actions.push(AgentWindowAction::ApproveAction(entry.id));
                                }
                                if ui
                                    .button(RichText::new("Reject").color(pal.color_error))
                                    .clicked()
                                {
                                    actions.push(AgentWindowAction::RejectAction(entry.id));
                                }
                            } else if let (ActionStatus::Applied(_), Some(target)) =
                                (&entry.status, entry.target)
                            {
                                if ui.small_button("Go to").clicked() {
                                    actions.push(AgentWindowAction::JumpToTarget(target));
                                }
                            }
                        });
                    });
                ui.add_space(4.0);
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
    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("CURRENT STATE")
                    .size(10.5)
                    .color(pal.text_muted),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                theme::pill(ui, &status.short_text(), theme::status_color(status));
                ui.label(
                    RichText::new(format!(
                        "Station: {}",
                        status.target_station().short_label()
                    ))
                    .color(pal.text_primary),
                );
            });
            ui.add_space(4.0);
            let role_txt = agent
                .role_id
                .as_deref()
                .and_then(|id| find_preset_by_id(id, custom_presets))
                .map(|p| p.name)
                .unwrap_or_else(|| {
                    if agent.role.trim().is_empty() {
                        "None".to_string()
                    } else {
                        agent.role.clone()
                    }
                });
            let personality_txt = agent
                .personality_id
                .as_deref()
                .and_then(|id| find_preset_by_id(id, custom_presets))
                .map(|p| p.name)
                .unwrap_or_else(|| "None".to_string());
            ui.label(
                RichText::new(format!("Role: {role_txt}  ·  Personality: {personality_txt}"))
                    .color(pal.text_muted),
            );
            if let AgentStatus::Error(ref err) = status {
                ui.add_space(4.0);
                ui.label(RichText::new(err).color(pal.color_error));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if status.is_busy() && ui.button("Cancel Active Turn").clicked() {
                    actions.push(AgentWindowAction::CancelTurn(agent.id));
                }
                if ui.button("Reset Session").clicked() {
                    actions.push(AgentWindowAction::ResetSession(agent.id));
                }
            });
        });

    ui.add_space(8.0);
    ui.label(
        RichText::new("LIVE ACTIVITY FEED")
            .size(10.5)
            .strong()
            .color(pal.text_muted),
    );
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .id_salt(("activity_scroll", agent.id))
        .show(ui, |ui| {
            if activities.is_empty() {
                ui.label(
                    RichText::new("No activity recorded yet in this session.")
                        .color(pal.text_muted),
                );
            }
            for entry in activities.iter().rev() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(entry.timestamp.format("%H:%M:%S").to_string())
                            .monospace()
                            .size(10.5)
                            .color(pal.text_muted),
                    );
                    ui.label(
                        RichText::new(&entry.kind)
                            .strong()
                            .size(11.0)
                            .color(pal.color_thinking),
                    );
                    ui.label(RichText::new(&entry.detail).size(11.5));
                });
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
    egui::ScrollArea::vertical()
        .id_salt(("usage_scroll", agent.id))
        .show(ui, |ui| {
        ui.label(
            RichText::new("AGENT TRACKED USAGE")
                .size(11.0)
                .strong()
                .color(pal.text_muted),
        );
        ui.add_space(6.0);

        egui::Grid::new(("agent_stats_grid", agent.id))
            .num_columns(2)
            .spacing([18.0, 6.0])
            .show(ui, |ui| {
                ui.label("Total Turns:");
                ui.strong(stats.total_turns.to_string());
                ui.end_row();

                ui.label("Total Tool Calls:");
                ui.strong(stats.total_tool_calls.to_string());
                ui.end_row();

                ui.label("Input Tokens:");
                ui.strong(format_num(stats.input_tokens));
                ui.end_row();

                ui.label("Output Tokens:");
                ui.strong(format_num(stats.output_tokens));
                ui.end_row();

                ui.label("Thinking Tokens:");
                ui.strong(format_num(stats.thinking_tokens));
                ui.end_row();

                ui.label("Cache Read Tokens:");
                ui.strong(format_num(stats.cache_read_tokens));
                ui.end_row();

                ui.label("Total Active Time:");
                ui.strong(format!("{:.1}s", stats.total_duration_secs));
                ui.end_row();

                ui.label("Last Active:");
                let last = stats
                    .last_active
                    .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
                    .unwrap_or_else(|| "Never".to_string());
                ui.label(last);
                ui.end_row();
            });

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        match agent.provider {
            Provider::Agy => {
                ui.label(
                    RichText::new("GOOGLE AI / ANTIGRAVITY SUBSCRIPTION QUOTA")
                        .size(11.0)
                        .strong()
                        .color(pal.color_agy),
                );
                ui.add_space(6.0);
                if let Some(q) = agy_quota {
                    let bar_w = ui.available_width().clamp(120.0, 1200.0);
                    for g in &q.groups {
                        ui.strong(&g.name);
                        for b in &g.buckets {
                            let frac = if b.remaining_fraction.is_finite() {
                                b.remaining_fraction.clamp(0.0, 1.0) as f32
                            } else {
                                0.0
                            };
                            let rem_pct = b.remaining_percent();
                            let used_pct = b.used_percent();
                            let bar_col = if rem_pct > 35.0 {
                                pal.color_running
                            } else if rem_pct > 15.0 {
                                pal.color_warn
                            } else {
                                pal.color_error
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} — {:.0}% remaining ({:.0}% used)",
                                    b.name, rem_pct, used_pct
                                ))
                                .size(11.5),
                            );
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(bar_w)
                                    .desired_height(14.0)
                                    .fill(bar_col),
                            );
                            if let Some(ref desc) = b.description {
                                ui.label(RichText::new(desc).size(10.5).color(pal.text_muted));
                            }
                            ui.add_space(4.0);
                        }
                        ui.add_space(6.0);
                    }
                    let updated = q
                        .fetched_at
                        .with_timezone(&Local)
                        .format("%H:%M:%S")
                        .to_string();
                    ui.label(
                        RichText::new(format!("Updated {} via `agy usage --json`", updated))
                            .size(10.5)
                            .color(pal.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new("Fetching `agy usage --json`...").color(pal.text_muted),
                    );
                }
            }
            Provider::Claude => {
                ui.label(
                    RichText::new("CLAUDE CODE SUBSCRIPTION ACTIVITY")
                        .size(11.0)
                        .strong()
                        .color(pal.color_claude),
                );
                ui.add_space(6.0);
                if let Some(cs) = claude_stats {
                    let now = Utc::now();
                    let active_rls = cs.active_rate_limits(now);
                    if !active_rls.is_empty() {
                        let bar_w = ui.available_width().clamp(120.0, 1200.0);
                        ui.strong("Live Rate-Limit Windows");
                        for rl in &active_rls {
                            let rem = rl.remaining_percent();
                            let used = rl.used_percent();
                            let frac = (rem / 100.0).clamp(0.0, 1.0);
                            let bar_col = if rem > 35.0 {
                                pal.color_running
                            } else if rem > 15.0 {
                                pal.color_warn
                            } else {
                                pal.color_error
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} — {:.0}% remaining ({:.0}% used)",
                                    rl.window, rem, used
                                ))
                                .size(11.5),
                            );
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(bar_w)
                                    .desired_height(14.0)
                                    .fill(bar_col),
                            );
                            if let Some(resets) = rl.resets_at {
                                ui.label(
                                    RichText::new(format!(
                                        "Resets at {}",
                                        resets.with_timezone(&Local).format("%Y-%m-%d %H:%M")
                                    ))
                                    .size(10.5)
                                    .color(pal.text_muted),
                                );
                            }
                            ui.add_space(4.0);
                        }
                        ui.add_space(6.0);
                    } else {
                        ui.label(
                            RichText::new(
                                "Live 5h/7d rate-limit bars appear automatically after running a Claude turn.",
                            )
                            .size(10.5)
                            .color(pal.text_muted),
                        );
                        ui.add_space(6.0);
                    }

                    ui.label(format!(
                        "Today: {} prompts · {} sessions",
                        format_num(cs.prompts_today),
                        cs.sessions_today
                    ));
                    ui.label(format!(
                        "Last 7 Days: {} prompts · {} sessions",
                        format_num(cs.prompts_7d),
                        cs.sessions_7d
                    ));
                    ui.add_space(6.0);
                    for day in cs.recent_days.iter().rev() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&day.date).monospace().size(11.0));
                            let tools_str = if day.tool_call_count > 0 {
                                format!(" · {} tools", day.tool_call_count)
                            } else {
                                String::new()
                            };
                            ui.label(format!(
                                "{} prompts · {} sessions{}",
                                day.message_count, day.session_count, tools_str
                            ));
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Source: ~/.claude/{}", cs.source))
                            .size(10.5)
                            .color(pal.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new("No ~/.claude/history.jsonl or stats-cache.json found yet.")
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
    if win_state.config_draft.is_none() {
        win_state.config_baseline = Some(agent.clone());
    }
    let draft = win_state.config_draft.get_or_insert_with(|| agent.clone());

    egui::ScrollArea::vertical()
        .id_salt(("config_scroll", agent.id))
        .show(ui, |ui| {
            egui::Grid::new(("agent_cfg_grid", agent.id))
                .num_columns(2)
                .spacing([12.0, 8.0])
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
                        // Overseers belong to their Lab for good.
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

                    ui.label("Backend CLI:");
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut draft.provider,
                            Provider::Agy,
                            "Antigravity (agy)",
                        );
                        ui.selectable_value(&mut draft.provider, Provider::Claude, "Claude Code");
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
                                        let is_sel = draft.model.as_deref() == Some(m.id.as_str());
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

                    ui.label("Permission Mode:");
                    egui::ComboBox::from_id_salt(("cfg_perm", agent.id))
                        .selected_text(draft.permission_mode.label())
                        .show_ui(ui, |ui| {
                            for m in PermissionMode::ALL {
                                ui.selectable_value(&mut draft.permission_mode, m, m.label())
                                    .on_hover_text(m.description());
                            }
                        });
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

                    ui.label("Avatar Shape:");
                    ui.horizontal(|ui| {
                        for shape in AvatarShape::ALL {
                            ui.selectable_value(&mut draft.avatar_shape, shape, shape.label());
                        }
                    });
                    ui.end_row();

                    ui.label("Avatar Color:");
                    ui.horizontal(|ui| {
                        for c in theme::AVATAR_COLOR_PALETTE {
                            let col = theme::rgb(c);
                            let selected = draft.avatar_color == c;
                            let (r, resp) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            ui.painter().circle_filled(r.center(), 7.5, col);
                            if selected {
                                ui.painter().circle_stroke(
                                    r.center(),
                                    8.5,
                                    Stroke::new(1.5_f32, pal.text_primary),
                                );
                            }
                            if resp.clicked() {
                                draft.avatar_color = c;
                            }
                        }
                    });
                    ui.end_row();
                });

            ui.add_space(6.0);
            ui.label(
                RichText::new(draft.permission_mode.description())
                    .size(11.0)
                    .color(theme::permission_color(draft.permission_mode)),
            );

            ui.add_space(8.0);
            ui.label("System Persona / Instructions:");
            ui.add(
                egui::TextEdit::multiline(&mut draft.system_prompt)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("Optional custom instructions for this agent..."),
            );

            ui.add_space(8.0);
            ui.label("Agent Extra Folders (--add-dir):");
            let mut remove_idx = None;
            for (i, d) in draft.extra_dirs.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(d.display().to_string())
                            .monospace()
                            .size(11.0),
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
                    if !win_state.new_extra_dir.trim().is_empty() && !draft.extra_dirs.contains(&p)
                    {
                        draft.extra_dirs.push(p);
                        win_state.new_extra_dir.clear();
                    }
                }
            });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Save Changes").strong()).clicked() {
                    actions.push(AgentWindowAction::SaveConfig(Box::new(draft.clone())));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match agent.kind {
                        // The Environment Overseer cannot be deleted.
                        AgentKind::EnvOverseer => {}
                        AgentKind::LabOverseer => {
                            if ui
                                .button(RichText::new("Delete Overseer").color(pal.color_error))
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
                                .button(RichText::new("Delete Agent").color(pal.color_error))
                                .clicked()
                            {
                                actions.push(AgentWindowAction::DeleteAgent(agent.id));
                            }
                        }
                    }
                });
            });
        });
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
