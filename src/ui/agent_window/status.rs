use chrono::Local;
use eframe::egui::{self, CornerRadius, Pos2, RichText, Stroke};

use super::widgets::paint_hairline;
use super::{resolve_role_name, AgentWindowAction};
use crate::model::{find_preset_by_id, ActivityEntry, AgentConfig, AgentStatus, BehaviorPreset};
use crate::ui::theme;

pub(super) fn show_status_tab(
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
