use eframe::egui::{self, RichText};
use std::collections::HashMap;
use uuid::Uuid;

use crate::model::{AgentConfig, AgentStatus, Lab, Workflow, WorkflowRun};
use crate::ui::theme;

#[derive(Debug, Clone)]
pub enum SidebarAction {
    FocusLab(Uuid),
    OpenAgent(Uuid),
    OpenAddAgent(Uuid),
    RunWorkflow(Uuid),
    /// Open the Workflows window with this workflow selected in the editor.
    EditWorkflow(Uuid),
    OpenWorkflowPanel,
}

#[allow(clippy::too_many_arguments)]
pub fn show_sidebar(
    ctx: &egui::Context,
    labs: &[Lab],
    agents: &[AgentConfig],
    statuses: &HashMap<Uuid, AgentStatus>,
    workflows: &[Workflow],
    runs: &[WorkflowRun],
) -> Vec<SidebarAction> {
    let mut actions = Vec::new();
    let pal = theme::palette();
    let typo = theme::typography();

    egui::SidePanel::left("agent_lab_sidebar")
        .resizable(true)
        .default_width(235.0)
        .min_width(190.0)
        .max_width(340.0)
        .frame(
            egui::Frame::NONE
                .fill(pal.bg_panel)
                .inner_margin(egui::Margin::same(10))
                .stroke(egui::Stroke::new(1.0_f32, pal.border_subtle)),
        )
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.label(
                    RichText::new("LABS & AGENTS")
                        .monospace()
                        .size(typo.scaled_mono(10.5))
                        .strong()
                        .color(pal.text_muted),
                );
                ui.add_space(6.0);

                if labs.is_empty() {
                    ui.label(
                        RichText::new("No labs yet. Click '+ New Lab' in the top bar.")
                            .color(pal.text_muted)
                            .italics(),
                    );
                }

                for lab in labs {
                    let accent = theme::rgb(lab.accent_color);
                    egui::Frame::NONE
                        .fill(pal.bg_lab)
                        .stroke(egui::Stroke::new(1.0_f32, pal.border_subtle))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::same(7))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (dot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(8.0, 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(dot_rect.center(), 4.0, accent);

                                if ui
                                    .button(RichText::new(&lab.name).strong())
                                    .on_hover_text(format!(
                                        "Focus Lab\n{}",
                                        lab.root_path.display()
                                    ))
                                    .clicked()
                                {
                                    actions.push(SidebarAction::FocusLab(lab.id));
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !lab.is_command()
                                            && ui
                                                .small_button("+")
                                                .on_hover_text("Add Agent to this Lab")
                                                .clicked()
                                        {
                                            actions.push(SidebarAction::OpenAddAgent(lab.id));
                                        }
                                    },
                                );
                            });

                            let lab_agents: Vec<&AgentConfig> =
                                agents.iter().filter(|a| a.lab_id == lab.id).collect();
                            if lab_agents.is_empty() {
                                ui.label(
                                    RichText::new("  (no agents)")
                                        .size(11.0)
                                        .color(pal.text_muted),
                                );
                            } else {
                                ui.add_space(3.0);
                                for agent in lab_agents {
                                    let st = statuses
                                        .get(&agent.id)
                                        .cloned()
                                        .unwrap_or(AgentStatus::Idle);
                                    let st_col = theme::status_color(&st);
                                    ui.horizontal(|ui| {
                                        ui.add_space(6.0);
                                        let (d, _) = ui.allocate_exact_size(
                                            egui::vec2(8.0, 8.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().circle_filled(d.center(), 3.6, st_col);

                                        let resp = ui.selectable_label(
                                            false,
                                            RichText::new(&agent.name).size(typo.scaled_ui(12.5)),
                                        );
                                        if resp.clicked() {
                                            actions.push(SidebarAction::OpenAgent(agent.id));
                                        }
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(agent.provider.short_badge())
                                                        .size(typo.scaled_mono(9.5))
                                                        .color(theme::provider_color(
                                                            agent.provider,
                                                        ))
                                                        .strong(),
                                                );
                                            },
                                        );
                                    });
                                }
                            }

                            let lab_workflows: Vec<&Workflow> = workflows
                                .iter()
                                .filter(|w| w.lab_id == Some(lab.id))
                                .collect();
                            if !lab_workflows.is_empty() {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("  WORKFLOWS")
                                        .monospace()
                                        .size(9.5)
                                        .color(pal.text_muted),
                                );
                                for wf in lab_workflows {
                                    ui.horizontal(|ui| {
                                        ui.add_space(6.0);
                                        workflow_row(ui, wf, &mut actions);
                                    });
                                }
                            }
                        });
                    ui.add_space(6.0);
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("WORKFLOWS")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.text_muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Manage").clicked() {
                            actions.push(SidebarAction::OpenWorkflowPanel);
                        }
                    });
                });
                ui.add_space(4.0);

                let unassigned: Vec<&Workflow> =
                    workflows.iter().filter(|w| w.lab_id.is_none()).collect();
                if workflows.is_empty() {
                    ui.label(
                        RichText::new("Create automated tasks or cross-Lab handoffs in Workflows.")
                            .size(11.0)
                            .color(pal.text_muted),
                    );
                } else if unassigned.is_empty() {
                    ui.label(
                        RichText::new("All workflows are attached to a Lab.")
                            .size(11.0)
                            .color(pal.text_muted),
                    );
                } else {
                    for wf in unassigned {
                        workflow_row(ui, wf, &mut actions);
                        ui.add_space(3.0);
                    }
                }

                if !runs.is_empty() {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("RECENT RUNS")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.text_muted),
                    );
                    ui.add_space(4.0);
                    for run in runs.iter().take(5) {
                        ui.horizontal(|ui| {
                            let col = theme::run_status_color(run.status);
                            ui.label(
                                RichText::new(run.status.label())
                                    .size(10.5)
                                    .color(col)
                                    .strong(),
                            );
                            ui.label(
                                RichText::new(crate::runtime::protocol::truncate_str(
                                    &run.workflow_name,
                                    18,
                                ))
                                .size(11.0),
                            );
                        });
                    }
                }
            });
        });

    actions
}

/// One workflow entry: Run button, clickable name (opens the editor), trigger summary.
fn workflow_row(ui: &mut egui::Ui, wf: &Workflow, actions: &mut Vec<SidebarAction>) {
    let pal = theme::palette();
    let typo = theme::typography();
    ui.horizontal(|ui| {
        if ui.small_button("Run").clicked() {
            actions.push(SidebarAction::RunWorkflow(wf.id));
        }
        ui.vertical(|ui| {
            if ui
                .selectable_label(
                    false,
                    RichText::new(&wf.name).size(typo.scaled_ui(12.0)).strong(),
                )
                .on_hover_text("Edit workflow")
                .clicked()
            {
                actions.push(SidebarAction::EditWorkflow(wf.id));
            }
            ui.label(
                RichText::new(format!("{} · {} steps", wf.trigger.label(), wf.steps.len()))
                    .size(typo.scaled_ui(10.0))
                    .color(pal.text_muted),
            );
        });
    });
}
