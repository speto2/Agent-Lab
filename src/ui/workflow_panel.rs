use chrono::Local;
use eframe::egui::{self, CornerRadius, RichText, Stroke};
use uuid::Uuid;

use crate::model::{
    AgentConfig, Lab, PermissionMode, Workflow, WorkflowRun, WorkflowStep, WorkflowTrigger,
};
use crate::runtime::scheduler::{compute_next_run, preview_cron_runs};
use crate::ui::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowPanelTab {
    #[default]
    Editor,
    History,
}

#[derive(Debug, Clone, Default)]
pub struct WorkflowPanelState {
    pub tab: WorkflowPanelTab,
    pub selected_id: Option<Uuid>,
    pub draft: Option<Workflow>,
    pub manual_input_draft: String,
    pub interval_minutes_input: u32,
    pub cron_expr_input: String,
    pub status_notice: Option<String>,
}

impl WorkflowPanelState {
    pub fn select_workflow(&mut self, wf: &Workflow) {
        self.selected_id = Some(wf.id);
        self.draft = Some(wf.clone());
        match &wf.trigger {
            WorkflowTrigger::Manual => {
                self.interval_minutes_input = 60;
                self.cron_expr_input = "0 2 * * *".to_string();
            }
            WorkflowTrigger::Interval { minutes } => {
                self.interval_minutes_input = *minutes;
                self.cron_expr_input = "0 2 * * *".to_string();
            }
            WorkflowTrigger::Cron { expression } => {
                self.interval_minutes_input = 60;
                self.cron_expr_input = expression.clone();
            }
        }
        self.status_notice = None;
    }
}

#[derive(Debug, Clone)]
pub enum WorkflowPanelAction {
    SaveWorkflow(Workflow),
    DeleteWorkflow(Uuid),
    RunWorkflow {
        workflow_id: Uuid,
        initial_input: String,
    },
    ToggleWorkflowEnabled {
        workflow_id: Uuid,
        enabled: bool,
    },
    OpenAgent(Uuid),
    Close,
}

#[allow(clippy::too_many_arguments)]
pub fn show_workflow_panel(
    ctx: &egui::Context,
    state: &mut WorkflowPanelState,
    workflows: &[Workflow],
    runs: &[WorkflowRun],
    labs: &[Lab],
    agents: &[AgentConfig],
) -> Vec<WorkflowPanelAction> {
    let mut actions = Vec::new();
    let mut open = true;

    let win_id = egui::Id::new("workflow_panel_win");
    crate::ui::window_resize::show_resizable_window(
        ctx,
        win_id,
        "Workflows & Automation",
        &mut open,
        true,
        [740.0, 440.0],
        [560.0, 340.0],
        |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut state.tab, WorkflowPanelTab::Editor, "Workflow Builder");
                ui.selectable_value(
                    &mut state.tab,
                    WorkflowPanelTab::History,
                    format!("Run History ({})", runs.len()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("+ New Workflow").clicked() {
                        let mut wf = Workflow::new("New Workflow");
                        if let Some(first_agent) = agents.first() {
                            wf.steps.push(WorkflowStep::new(
                                1,
                                first_agent.id,
                                "Inspect the current workspace and summarize key findings.",
                            ));
                        }
                        state.select_workflow(&wf);
                        state.tab = WorkflowPanelTab::Editor;
                    }
                });
            });
            ui.separator();

            match state.tab {
                WorkflowPanelTab::Editor => {
                    show_editor_view(ui, state, workflows, labs, agents, &mut actions);
                }
                WorkflowPanelTab::History => {
                    show_history_view(ui, runs, agents, labs, &mut actions);
                }
            }
        },
    );

    if !open {
        actions.push(WorkflowPanelAction::Close);
    }

    actions
}

fn show_editor_view(
    ui: &mut egui::Ui,
    state: &mut WorkflowPanelState,
    workflows: &[Workflow],
    labs: &[Lab],
    agents: &[AgentConfig],
    actions: &mut Vec<WorkflowPanelAction>,
) {
    let pal = theme::palette();
    let left_w = ((ui.available_width() - 16.0) * 0.44).clamp(220.0, 380.0);
    egui::SidePanel::left("wf_list_side")
        .resizable(false)
        .exact_width(left_w)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            right: 8,
            ..Default::default()
        }))
        .show_inside(ui, |ui| {
            ui.label(
                RichText::new("SAVED WORKFLOWS")
                    .size(11.0)
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("wf_list_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                if workflows.is_empty() {
                    ui.label(
                        RichText::new("No workflows saved yet. Click '+ New Workflow' to build a task, schedule, or cross-Lab handoff.")
                            .color(pal.text_muted),
                    );
                }
                for wf in workflows {
                    let is_sel = state.selected_id == Some(wf.id);
                    egui::Frame::NONE
                        .fill(if is_sel {
                            pal.bg_widget_hover
                        } else {
                            pal.bg_lab
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if is_sel {
                                pal.accent_brand
                            } else {
                                pal.border_subtle
                            },
                        ))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(is_sel, RichText::new(&wf.name).strong())
                                    .clicked()
                                {
                                    state.select_workflow(wf);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Run Now").clicked() {
                                            actions.push(WorkflowPanelAction::RunWorkflow {
                                                workflow_id: wf.id,
                                                initial_input: state.manual_input_draft.clone(),
                                            });
                                        }
                                    },
                                );
                            });
                            ui.horizontal(|ui| {
                                let mut en = wf.enabled;
                                if !matches!(wf.trigger, WorkflowTrigger::Manual)
                                    && ui.checkbox(&mut en, "Scheduled").changed()
                                {
                                    actions.push(WorkflowPanelAction::ToggleWorkflowEnabled {
                                        workflow_id: wf.id,
                                        enabled: en,
                                    });
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {} · {} step(s)",
                                        lab_name(wf.lab_id, labs),
                                        wf.trigger.label(),
                                        wf.steps.len()
                                    ))
                                    .size(10.5)
                                    .color(pal.text_muted),
                                );
                            });
                            if let Some(next_at) = wf.next_run_at {
                                if wf.enabled {
                                    ui.label(
                                        RichText::new(format!(
                                            "Next: {}",
                                            next_at.with_timezone(&Local).format("%Y-%m-%d %H:%M")
                                        ))
                                        .size(10.0)
                                        .color(pal.color_running),
                                    );
                                }
                            }
                        });
                    ui.add_space(5.0);
                }
            });
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            ..Default::default()
        }))
        .show_inside(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("wf_editor_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                let Some(draft) = state.draft.as_mut() else {
                    ui.label(
                        RichText::new("Select a workflow on the left or click '+ New Workflow'.")
                            .color(pal.text_muted),
                    );
                    return;
                };

                ui.label(
                    RichText::new("WORKFLOW CONFIGURATION")
                        .size(11.0)
                        .strong()
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut draft.name);
                });
                ui.horizontal(|ui| {
                    ui.label("Notes:");
                    ui.text_edit_singleline(&mut draft.description);
                });
                ui.horizontal(|ui| {
                    ui.label("Lab:");
                    egui::ComboBox::from_id_salt(("wf_lab", draft.id))
                        .selected_text(lab_name(draft.lab_id, labs))
                        .width(210.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut draft.lab_id, None, "Unassigned");
                            for l in labs.iter().filter(|l| !l.is_command()) {
                                ui.selectable_value(&mut draft.lab_id, Some(l.id), &l.name);
                            }
                        });
                })
                .response
                .on_hover_text("Attached workflows are listed under their Lab in the sidebar.");

                ui.add_space(6.0);
                ui.label(RichText::new("Trigger").strong());
                let cur_kind = match draft.trigger {
                    WorkflowTrigger::Manual => 0,
                    WorkflowTrigger::Interval { .. } => 1,
                    WorkflowTrigger::Cron { .. } => 2,
                };
                let mut chosen_kind = cur_kind;
                ui.horizontal(|ui| {
                    ui.radio_value(&mut chosen_kind, 0, "Manual");
                    ui.radio_value(&mut chosen_kind, 1, "Interval");
                    ui.radio_value(&mut chosen_kind, 2, "Cron");
                });
                if chosen_kind != cur_kind {
                    draft.trigger = match chosen_kind {
                        1 => WorkflowTrigger::Interval {
                            minutes: state.interval_minutes_input.max(5),
                        },
                        2 => WorkflowTrigger::Cron {
                            expression: state.cron_expr_input.clone(),
                        },
                        _ => WorkflowTrigger::Manual,
                    };
                }

                match &mut draft.trigger {
                    WorkflowTrigger::Manual => {
                        draft.enabled = false;
                    }
                    WorkflowTrigger::Interval { minutes } => {
                        ui.horizontal(|ui| {
                            ui.label("Run every");
                            ui.add(egui::DragValue::new(minutes).range(1..=10080));
                            ui.label("minutes");
                            ui.checkbox(&mut draft.enabled, "Enable Schedule");
                        });
                    }
                    WorkflowTrigger::Cron { expression } => {
                        ui.horizontal(|ui| {
                            ui.label("Cron (local time):");
                            ui.add(
                                egui::TextEdit::singleline(expression)
                                    .desired_width(150.0)
                                    .hint_text("0 2 * * *"),
                            );
                            ui.checkbox(&mut draft.enabled, "Enable Schedule");
                        });
                        match preview_cron_runs(expression, 2) {
                            Ok(times) => {
                                let txt = times
                                    .iter()
                                    .map(|t| t.with_timezone(&Local).format("%m-%d %H:%M").to_string())
                                    .collect::<Vec<_>>()
                                    .join("  |  ");
                                ui.label(
                                    RichText::new(format!("Upcoming: {}", txt))
                                        .size(10.5)
                                        .color(pal.color_running),
                                );
                            }
                            Err(e) => {
                                ui.label(RichText::new(e).size(10.5).color(pal.color_error));
                            }
                        }
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("MULTI-AGENT STEP CHAIN (HANDOFFS)")
                            .size(11.0)
                            .strong()
                            .color(pal.color_handoff),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+ Add Step").clicked() {
                            if let Some(default_agent) = agents.first() {
                                let order = draft.steps.len() + 1;
                                let tmpl = if order == 1 {
                                    "{{input}}"
                                } else {
                                    "Continue from the previous agent's handoff:\n\n{{prev.output}}"
                                };
                                draft
                                    .steps
                                    .push(WorkflowStep::new(order, default_agent.id, tmpl));
                            }
                        }
                    });
                });
                ui.label(
                    RichText::new("Variables: {{input}}, {{prev.output}}, {{step.1.output}}. Picking agents in different Labs automatically draws a Cross-Lab Handoff Conduit!")
                        .size(10.5)
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);

                let mut remove_idx: Option<usize> = None;
                let mut swap_indices: Option<(usize, usize)> = None;
                let step_len = draft.steps.len();

                for (idx, step) in draft.steps.iter_mut().enumerate() {
                    step.order = idx + 1;
                    egui::Frame::NONE
                        .fill(pal.bg_lab)
                        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                theme::pill(ui, &format!("Step {}", idx + 1), pal.color_handoff);
                                let selected_agent_label = agent_label(step.agent_id, agents, labs);
                                egui::ComboBox::from_id_salt(("wf_step_agent", step.id))
                                    .selected_text(selected_agent_label)
                                    .width(210.0)
                                    .show_ui(ui, |ui| {
                                        // Overseers act on chat turns only, not as workflow steps.
                                        for a in agents.iter().filter(|a| !a.is_overseer()) {
                                            ui.selectable_value(
                                                &mut step.agent_id,
                                                a.id,
                                                agent_label(a.id, agents, labs),
                                            );
                                        }
                                    });

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("x").clicked() {
                                            remove_idx = Some(idx);
                                        }
                                        if idx + 1 < step_len && ui.small_button("v").clicked() {
                                            swap_indices = Some((idx, idx + 1));
                                        }
                                        if idx > 0 && ui.small_button("^").clicked() {
                                            swap_indices = Some((idx - 1, idx));
                                        }
                                    },
                                );
                            });

                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::multiline(&mut step.prompt_template)
                                    .id_salt(("wf_step_prompt", step.id))
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY),
                            );

                            let step_agent = agents.iter().find(|a| a.id == step.agent_id);
                            ui.horizontal_wrapped(|ui| {
                                if ui.small_button("+ {{input}}").clicked() {
                                    step.prompt_template.push_str(" {{input}}");
                                }
                                if idx > 0 && ui.small_button("+ {{prev.output}}").clicked() {
                                    step.prompt_template.push_str("\n\n{{prev.output}}");
                                }
                                ui.separator();
                                ui.label("Perm:");
                                let perm_txt = step
                                    .permission_override
                                    .map(|p| p.short_label())
                                    .unwrap_or("Agent Default");
                                egui::ComboBox::from_id_salt(("wf_step_perm", step.id))
                                    .selected_text(perm_txt)
                                    .width(95.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut step.permission_override,
                                            None,
                                            "Agent Default",
                                        );
                                        for p in PermissionMode::ALL {
                                            if step_agent.is_some_and(|a| !p.can_run_on(a.provider))
                                            {
                                                continue;
                                            }
                                            ui.selectable_value(
                                                &mut step.permission_override,
                                                Some(p),
                                                p.label(),
                                            );
                                        }
                                    });
                                ui.label("Timeout(s):");
                                ui.add(egui::DragValue::new(&mut step.timeout_secs).range(15..=3600));
                            });
                            let effective_perm = step
                                .permission_override
                                .or_else(|| step_agent.map(|a| a.permission_mode));
                            if let (Some(agent), Some(perm)) = (step_agent, effective_perm) {
                                let refused = (!perm.can_run_on(agent.provider))
                                    .then(|| perm.description_for(agent.provider));
                                if let Some(warn) =
                                    perm.agy_write_warning(agent.provider).or(refused)
                                {
                                    ui.add_space(3.0);
                                    ui.label(
                                        RichText::new(warn)
                                            .size(theme::typography().scaled_ui(11.0))
                                            .color(pal.color_warn),
                                    );
                                }
                            }
                        });
                    ui.add_space(5.0);
                }

                if let Some(i) = remove_idx {
                    draft.steps.remove(i);
                }
                if let Some((a, b)) = swap_indices {
                    draft.steps.swap(a, b);
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Manual Run Input ({{input}}):");
                    ui.add(
                        egui::TextEdit::singleline(&mut state.manual_input_draft)
                            .desired_width(200.0)
                            .hint_text("Optional input text..."),
                    );
                });

                if let Some(ref msg) = state.status_notice {
                    let col = if msg.starts_with("Not saved") {
                        pal.color_error
                    } else {
                        pal.color_running
                    };
                    ui.label(RichText::new(msg).size(11.0).color(col));
                }

                let mut deleted_draft = false;
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Save Workflow").strong()).clicked() {
                        match prepare_for_save(draft) {
                            Ok(to_save) => {
                                state.status_notice = Some("Saved workflow!".to_string());
                                actions.push(WorkflowPanelAction::SaveWorkflow(to_save));
                            }
                            Err(e) => state.status_notice = Some(e),
                        }
                    }
                    if ui.button("Save & Run Now").clicked() {
                        match prepare_for_save(draft) {
                            Ok(to_save) => {
                                let wf_id = to_save.id;
                                actions.push(WorkflowPanelAction::SaveWorkflow(to_save));
                                actions.push(WorkflowPanelAction::RunWorkflow {
                                    workflow_id: wf_id,
                                    initial_input: state.manual_input_draft.clone(),
                                });
                                state.tab = WorkflowPanelTab::History;
                            }
                            Err(e) => state.status_notice = Some(e),
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let wf_id = draft.id;
                        if ui
                            .button(RichText::new("Delete").color(pal.color_error))
                            .clicked()
                        {
                            actions.push(WorkflowPanelAction::DeleteWorkflow(wf_id));
                            deleted_draft = true;
                        }
                    });
                });
                if deleted_draft {
                    state.draft = None;
                    state.selected_id = None;
                }
            });
        });
}

fn show_history_view(
    ui: &mut egui::Ui,
    runs: &[WorkflowRun],
    agents: &[AgentConfig],
    labs: &[Lab],
    actions: &mut Vec<WorkflowPanelAction>,
) {
    let pal = theme::palette();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if runs.is_empty() {
                ui.label(
                    RichText::new(
                        "No workflow runs yet. Trigger a workflow from the Builder or Sidebar.",
                    )
                    .color(pal.text_muted),
                );
                return;
            }
            for run in runs {
                egui::Frame::NONE
                    .fill(pal.bg_lab)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::pill(
                                ui,
                                run.status.label(),
                                theme::run_status_color(run.status),
                            );
                            ui.strong(&run.workflow_name);
                            ui.label(
                                RichText::new(format!(
                                    "({}) · {}",
                                    run.trigger_source,
                                    run.started_at
                                        .with_timezone(&Local)
                                        .format("%Y-%m-%d %H:%M:%S")
                                ))
                                .size(11.0)
                                .color(pal.text_muted),
                            );
                        });
                        ui.add_space(4.0);
                        for sr in &run.step_runs {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(10.0);
                                theme::pill(
                                    ui,
                                    &format!("Step {} · {}", sr.order, sr.status.label()),
                                    theme::run_status_color(sr.status),
                                );
                                if ui.link(agent_label(sr.agent_id, agents, labs)).clicked() {
                                    actions.push(WorkflowPanelAction::OpenAgent(sr.agent_id));
                                }
                                if sr.tokens_used > 0 {
                                    ui.label(
                                        RichText::new(format!("{} tok", sr.tokens_used))
                                            .size(10.5)
                                            .color(pal.text_muted),
                                    );
                                }
                            });
                            if let Some(ref err) = sr.error {
                                ui.label(
                                    RichText::new(format!("    Error: {}", err))
                                        .size(11.0)
                                        .color(pal.color_error),
                                );
                            } else if !sr.output.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "    {}",
                                        crate::runtime::protocol::truncate_str(&sr.output, 140)
                                    ))
                                    .size(11.0)
                                    .color(pal.text_muted),
                                );
                            }
                        }
                    });
                ui.add_space(6.0);
            }
        });
}

/// Clones the draft for saving with its schedule recomputed. An enabled
/// schedule that cannot compute a next run (e.g. an invalid cron expression)
/// would be saved and then silently never fire, so it is rejected instead.
pub fn prepare_for_save(draft: &Workflow) -> Result<Workflow, String> {
    let mut to_save = draft.clone();
    if to_save.enabled {
        match compute_next_run(&to_save.trigger, chrono::Utc::now()) {
            Ok(next) => to_save.next_run_at = next,
            Err(e) => return Err(format!("Not saved: schedule is invalid ({e})")),
        }
    } else {
        to_save.next_run_at = None;
    }
    Ok(to_save)
}

fn agent_label(agent_id: Uuid, agents: &[AgentConfig], labs: &[Lab]) -> String {
    let Some(a) = agents.iter().find(|x| x.id == agent_id) else {
        return "Deleted Agent".to_string();
    };
    let lab_name = labs
        .iter()
        .find(|l| l.id == a.lab_id)
        .map(|l| l.name.as_str())
        .unwrap_or("?");
    format!("[{}] {} ({})", lab_name, a.name, a.provider.short_badge())
}

fn lab_name(lab_id: Option<Uuid>, labs: &[Lab]) -> String {
    match lab_id {
        None => "Unassigned".to_string(),
        Some(id) => labs
            .iter()
            .find(|l| l.id == id)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "Unassigned".to_string()),
    }
}
