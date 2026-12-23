use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};

use super::widgets::paint_hairline;
use super::{composer_id, AgentWindowAction, AgentWindowState};
use crate::model::{AgentConfig, AgentStatus};
use crate::runtime::slash::SlashCommandInfo;
use crate::ui::slash_popup;
use crate::ui::theme;

pub(super) fn show_command_dock(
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
