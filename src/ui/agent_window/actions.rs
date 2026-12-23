use chrono::Local;
use eframe::egui::{self, CornerRadius, RichText, Stroke};

use super::AgentWindowAction;
use crate::model::AgentConfig;
use crate::overseer::log::{ActionLogEntry, ActionStatus};
use crate::ui::theme;

pub(super) fn show_actions_tab(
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
