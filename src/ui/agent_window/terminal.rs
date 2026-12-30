use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};

use super::widgets::paint_status_dot;
use super::AgentWindowAction;
use crate::model::{AgentConfig, AgentStatus, Lab, Provider};
use crate::runtime::terminal::TerminalSession;
use crate::ui::{terminal_view, theme};

pub(super) fn show_terminal_tab(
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
        let (program, new_session_note) = match agent.provider {
            Provider::Claude => (
                "claude",
                "It starts a new session and binds it to this agent.",
            ),
            Provider::Agy => (
                "agy",
                "It starts a new conversation. agy cannot report its ID up front, so it is not bound to this agent.",
            ),
            Provider::Hermes | Provider::Unsupported => {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(agent.provider.terminal_blocker().unwrap_or_default())
                        .color(pal.text_primary),
                );
                return;
            }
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
                let resume_note = if agent.session_id.is_some() {
                    "It resumes this agent's current session, so chat and terminal share one conversation."
                } else {
                    new_session_note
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
