use chrono::{Local, Utc};
use eframe::egui::{self, Color32, CornerRadius, Pos2, RichText, Stroke};
use uuid::Uuid;

use super::composer::show_command_dock;
use super::hermes::show_wait_note;
use super::widgets::{paint_agent_avatar, paint_chevron, paint_hairline, paint_status_dot};
use super::{AgentWindowAction, AgentWindowState};
use crate::model::{
    AgentConfig, AgentStatus, ChatMessage, MessageRole, PermissionMode, ToolCallRecord,
    ToolCallStatus,
};
use crate::runtime::slash::SlashCommandInfo;
use crate::ui::{markdown, theme};

#[allow(clippy::too_many_arguments)]
pub(super) fn show_chat_tab(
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
                        actions.push(AgentWindowAction::ApproveOnce(agent.id));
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
    show_wait_note(ui, status, actions);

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
    let jumping = win_state.transcript.follow_jump(ui, jump_requested);

    let spacing_y = ui.spacing().item_spacing.y;
    let show_jump_bar = is_scrolled_up && !messages.is_empty();
    let jump_bar_h = if show_jump_bar { 28.0 + spacing_y } else { 0.0 };
    let reserve_h = measured_dock_h + jump_bar_h + spacing_y * 2.0 + 6.0;
    let scroll_h = (ui.available_height() - reserve_h).max(100.0);
    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);

    let scroll_out = egui::ScrollArea::vertical()
        .id_salt(("chat_scroll", agent.id))
        .max_height(scroll_h)
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show_viewport(ui, |ui, viewport| {
            ui.set_max_width(scroll_inner_w);
            if messages.is_empty() {
                show_chat_empty_state(ui, agent, role_name);
            } else {
                win_state.transcript.show(
                    ui,
                    viewport.top(),
                    messages,
                    |ui| {
                        ui.add_space(4.0);
                        paint_hairline(ui, pal.border_subtle);
                        ui.add_space(6.0);
                    },
                    |ui, msg| show_chat_message(ui, agent, msg),
                );
            }

            let anchor_w = ui.available_width().clamp(0.0, scroll_inner_w);
            let (_, anchor_resp) =
                ui.allocate_exact_size(egui::vec2(anchor_w, 1.0), egui::Sense::hover());
            if jumping {
                anchor_resp.scroll_to_me(Some(egui::Align::BOTTOM));
            }
        });
    win_state.transcript.finish(ui.ctx(), &scroll_out);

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
                    let (note, color) = match agent.provider.run_blocker() {
                        Some(reason) => (reason.to_string(), pal.color_warn),
                        None if agent.provider == crate::model::Provider::Hermes => (
                            "Ready on your own model server through Hermes. The first message can take a minute while the model loads.".to_string(),
                            pal.text_secondary,
                        ),
                        None => (
                            format!(
                                "Ready on local {} subscription — no API keys required.",
                                agent.provider.label()
                            ),
                            pal.text_secondary,
                        ),
                    };
                    ui.label(RichText::new(note).size(typo.scaled_ui(11.5)).color(color));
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
                    markdown::show_markdown(
                        ui,
                        ("msg_md", msg.id),
                        &msg.content,
                        chat_size,
                        msg.streaming,
                    );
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
                        markdown::show_markdown(
                            ui,
                            ("msg_md", msg.id),
                            &msg.content,
                            chat_size,
                            msg.streaming,
                        );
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
