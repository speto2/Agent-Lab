use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::model::{AgentConfig, AgentStatus, Lab, Workflow, WorkflowRun};
use crate::ui::theme;

pub const SIDEBAR_STATE_KEY: &str = "sidebar_state_json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSection {
    RecentRuns,
    Workflows,
    LabsAndAgents,
}

impl SidebarSection {
    pub const DEFAULT_ORDER: [Self; 3] = [Self::RecentRuns, Self::Workflows, Self::LabsAndAgents];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarState {
    pub section_order: Vec<SidebarSection>,
    pub lab_order: Vec<Uuid>,
    pub folded_labs: HashSet<Uuid>,
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            section_order: SidebarSection::DEFAULT_ORDER.to_vec(),
            lab_order: Vec::new(),
            folded_labs: HashSet::new(),
        }
    }
}

impl SidebarState {
    pub fn from_stored_json(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::default();
        };
        let mut parsed: Self = serde_json::from_str(raw).unwrap_or_default();
        parsed.normalize_sections();
        parsed
    }

    pub fn to_stored_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn normalize_sections(&mut self) {
        let mut clean = Vec::with_capacity(SidebarSection::DEFAULT_ORDER.len());
        for &sec in &self.section_order {
            if !clean.contains(&sec) {
                clean.push(sec);
            }
        }
        for sec in SidebarSection::DEFAULT_ORDER {
            if !clean.contains(&sec) {
                clean.push(sec);
            }
        }
        self.section_order = clean;
    }

    pub fn ordered_labs<'a>(&self, labs: &'a [Lab]) -> Vec<&'a Lab> {
        let by_id: HashMap<Uuid, &Lab> = labs.iter().map(|l| (l.id, l)).collect();
        let mut seen = HashSet::with_capacity(labs.len());
        let mut out = Vec::with_capacity(labs.len());
        for id in &self.lab_order {
            if let Some(&lab) = by_id.get(id) {
                if seen.insert(lab.id) {
                    out.push(lab);
                }
            }
        }
        for lab in labs {
            if seen.insert(lab.id) {
                out.push(lab);
            }
        }
        out
    }

    pub fn reconcile_labs(&mut self, labs: &[Lab]) -> bool {
        let valid: HashSet<Uuid> = labs.iter().map(|l| l.id).collect();
        let old_order = self.lab_order.clone();
        let old_folded = self.folded_labs.clone();

        let mut seen = HashSet::with_capacity(labs.len());
        self.lab_order
            .retain(|id| valid.contains(id) && seen.insert(*id));
        for lab in labs {
            if seen.insert(lab.id) {
                self.lab_order.push(lab.id);
            }
        }
        self.folded_labs.retain(|id| valid.contains(id));

        self.lab_order != old_order || self.folded_labs != old_folded
    }

    pub fn forget_lab(&mut self, lab_id: Uuid) -> bool {
        let before_len = self.lab_order.len();
        self.lab_order.retain(|id| *id != lab_id);
        let removed_fold = self.folded_labs.remove(&lab_id);
        self.lab_order.len() != before_len || removed_fold
    }

    pub fn is_lab_folded(&self, lab_id: Uuid) -> bool {
        self.folded_labs.contains(&lab_id)
    }

    pub fn toggle_lab_folded(&mut self, lab_id: Uuid) {
        if !self.folded_labs.remove(&lab_id) {
            self.folded_labs.insert(lab_id);
        }
    }

    pub fn move_lab(&mut self, labs: &[Lab], lab_id: Uuid, delta: isize) -> bool {
        self.reconcile_labs(labs);
        let Some(pos) = self.lab_order.iter().position(|id| *id == lab_id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.lab_order.len() {
            return false;
        }
        self.lab_order.swap(pos, target as usize);
        true
    }

    pub fn visible_sections(&self, has_runs: bool) -> Vec<SidebarSection> {
        let mut sections = Vec::with_capacity(SidebarSection::DEFAULT_ORDER.len());
        for &sec in &self.section_order {
            if !sections.contains(&sec) {
                sections.push(sec);
            }
        }
        for sec in SidebarSection::DEFAULT_ORDER {
            if !sections.contains(&sec) {
                sections.push(sec);
            }
        }
        sections
            .into_iter()
            .filter(|s| has_runs || *s != SidebarSection::RecentRuns)
            .collect()
    }

    pub fn move_section(&mut self, section: SidebarSection, delta: isize, has_runs: bool) -> bool {
        self.normalize_sections();
        let visible = self.visible_sections(has_runs);
        let Some(vis_pos) = visible.iter().position(|&s| s == section) else {
            return false;
        };
        let target_vis = vis_pos as isize + delta;
        if target_vis < 0 || target_vis as usize >= visible.len() {
            return false;
        }
        let other = visible[target_vis as usize];
        let a = self.section_order.iter().position(|&s| s == section);
        let b = self.section_order.iter().position(|&s| s == other);
        if let (Some(a), Some(b)) = (a, b) {
            self.section_order.swap(a, b);
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarAction {
    FocusLab(Uuid),
    OpenAgent(Uuid),
    OpenAddAgent(Uuid),
    RunWorkflow(Uuid),
    /// Open the Workflows window with this workflow selected in the editor.
    EditWorkflow(Uuid),
    OpenWorkflowPanel,
    ToggleLabFolded(Uuid),
    MoveLabUp(Uuid),
    MoveLabDown(Uuid),
    MoveSectionUp(SidebarSection),
    MoveSectionDown(SidebarSection),
}

#[allow(clippy::too_many_arguments)]
pub fn show_sidebar(
    ctx: &egui::Context,
    labs: &[Lab],
    agents: &[AgentConfig],
    statuses: &HashMap<Uuid, AgentStatus>,
    workflows: &[Workflow],
    runs: &[WorkflowRun],
    sidebar_state: &SidebarState,
) -> Vec<SidebarAction> {
    let mut actions = Vec::new();
    let pal = theme::palette();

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
                let visible = sidebar_state.visible_sections(!runs.is_empty());
                let vis_count = visible.len();
                for (vis_idx, section) in visible.into_iter().enumerate() {
                    if vis_idx > 0 {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                    }
                    let can_up = vis_idx > 0;
                    let can_down = vis_idx + 1 < vis_count;
                    match section {
                        SidebarSection::RecentRuns => {
                            show_recent_runs_section(ui, runs, can_up, can_down, &mut actions);
                        }
                        SidebarSection::Workflows => {
                            show_workflows_section(ui, workflows, can_up, can_down, &mut actions);
                        }
                        SidebarSection::LabsAndAgents => {
                            show_labs_section(
                                ui,
                                labs,
                                agents,
                                statuses,
                                workflows,
                                sidebar_state,
                                can_up,
                                can_down,
                                &mut actions,
                            );
                        }
                    }
                }
            });
        });

    actions
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarIcon {
    FoldClosed,
    FoldOpen,
    MoveUp,
    MoveDown,
}

fn icon_button(ui: &mut egui::Ui, icon: SidebarIcon, enabled: bool, hover: &str) -> egui::Response {
    let pal = theme::palette();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), sense);
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(rect, egui::CornerRadius::same(3), pal.bg_widget_hover);
    }
    let col = if !enabled {
        pal.text_muted.linear_multiply(0.4)
    } else if resp.hovered() {
        pal.text_primary
    } else {
        pal.text_secondary
    };
    let c = rect.center();
    let stroke = egui::Stroke::new(1.4_f32, col);
    match icon {
        SidebarIcon::FoldClosed => {
            p.line_segment(
                [egui::pos2(c.x - 2.0, c.y - 3.5), egui::pos2(c.x + 2.5, c.y)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(c.x + 2.5, c.y), egui::pos2(c.x - 2.0, c.y + 3.5)],
                stroke,
            );
        }
        SidebarIcon::FoldOpen => {
            p.line_segment(
                [egui::pos2(c.x - 3.5, c.y - 2.0), egui::pos2(c.x, c.y + 2.5)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(c.x, c.y + 2.5), egui::pos2(c.x + 3.5, c.y - 2.0)],
                stroke,
            );
        }
        SidebarIcon::MoveUp => {
            p.line_segment(
                [egui::pos2(c.x - 3.5, c.y + 1.5), egui::pos2(c.x, c.y - 2.5)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(c.x, c.y - 2.5), egui::pos2(c.x + 3.5, c.y + 1.5)],
                stroke,
            );
        }
        SidebarIcon::MoveDown => {
            p.line_segment(
                [egui::pos2(c.x - 3.5, c.y - 1.5), egui::pos2(c.x, c.y + 2.5)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(c.x, c.y + 2.5), egui::pos2(c.x + 3.5, c.y - 1.5)],
                stroke,
            );
        }
    }
    if enabled {
        resp.on_hover_text(hover)
    } else {
        resp
    }
}

fn show_section_header(
    ui: &mut egui::Ui,
    title: &str,
    section: SidebarSection,
    can_up: bool,
    can_down: bool,
    extra_right: impl FnOnce(&mut egui::Ui),
    actions: &mut Vec<SidebarAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .monospace()
                .size(typo.scaled_mono(10.5))
                .strong()
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if icon_button(ui, SidebarIcon::MoveDown, can_down, "Move section down").clicked() {
                actions.push(SidebarAction::MoveSectionDown(section));
            }
            if icon_button(ui, SidebarIcon::MoveUp, can_up, "Move section up").clicked() {
                actions.push(SidebarAction::MoveSectionUp(section));
            }
            extra_right(ui);
        });
    });
}

fn show_recent_runs_section(
    ui: &mut egui::Ui,
    runs: &[WorkflowRun],
    can_up: bool,
    can_down: bool,
    actions: &mut Vec<SidebarAction>,
) {
    show_section_header(
        ui,
        "RECENT RUNS",
        SidebarSection::RecentRuns,
        can_up,
        can_down,
        |_| {},
        actions,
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

fn show_workflows_section(
    ui: &mut egui::Ui,
    workflows: &[Workflow],
    can_up: bool,
    can_down: bool,
    actions: &mut Vec<SidebarAction>,
) {
    let pal = theme::palette();
    let mut open_panel = false;
    show_section_header(
        ui,
        "WORKFLOWS",
        SidebarSection::Workflows,
        can_up,
        can_down,
        |ui| {
            if ui.small_button("Manage").clicked() {
                open_panel = true;
            }
        },
        actions,
    );
    if open_panel {
        actions.push(SidebarAction::OpenWorkflowPanel);
    }
    ui.add_space(4.0);

    let unassigned: Vec<&Workflow> = workflows.iter().filter(|w| w.lab_id.is_none()).collect();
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
            workflow_row(ui, wf, actions);
            ui.add_space(3.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_labs_section(
    ui: &mut egui::Ui,
    labs: &[Lab],
    agents: &[AgentConfig],
    statuses: &HashMap<Uuid, AgentStatus>,
    workflows: &[Workflow],
    sidebar_state: &SidebarState,
    can_up: bool,
    can_down: bool,
    actions: &mut Vec<SidebarAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    show_section_header(
        ui,
        "LABS & AGENTS",
        SidebarSection::LabsAndAgents,
        can_up,
        can_down,
        |_| {},
        actions,
    );
    ui.add_space(6.0);

    if labs.is_empty() {
        ui.label(
            RichText::new("No labs yet. Click '+ New Lab' in the top bar.")
                .color(pal.text_muted)
                .italics(),
        );
        return;
    }

    let ordered = sidebar_state.ordered_labs(labs);
    let lab_count = ordered.len();
    for (idx, lab) in ordered.into_iter().enumerate() {
        let accent = theme::rgb(lab.accent_color);
        let folded = sidebar_state.is_lab_folded(lab.id);
        let lab_agents: Vec<&AgentConfig> = agents.iter().filter(|a| a.lab_id == lab.id).collect();
        let mut err_count = 0usize;
        let mut attn_count = 0usize;
        let mut busy_count = 0usize;
        for a in &lab_agents {
            match statuses.get(&a.id) {
                Some(AgentStatus::Error(_)) => err_count += 1,
                Some(AgentStatus::NeedsApproval { .. }) => attn_count += 1,
                Some(s) if s.is_busy() => busy_count += 1,
                _ => {}
            }
        }

        egui::Frame::NONE
            .fill(pal.bg_lab)
            .stroke(egui::Stroke::new(1.0_f32, pal.border_subtle))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let fold_icon = if folded {
                        SidebarIcon::FoldClosed
                    } else {
                        SidebarIcon::FoldOpen
                    };
                    if icon_button(
                        ui,
                        fold_icon,
                        true,
                        if folded { "Expand Lab" } else { "Fold Lab" },
                    )
                    .clicked()
                    {
                        actions.push(SidebarAction::ToggleLabFolded(lab.id));
                    }

                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 4.0, accent);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if !lab.is_command()
                            && ui
                                .small_button("+")
                                .on_hover_text("Add Agent to this Lab")
                                .clicked()
                        {
                            actions.push(SidebarAction::OpenAddAgent(lab.id));
                        }
                        if icon_button(
                            ui,
                            SidebarIcon::MoveDown,
                            idx + 1 < lab_count,
                            "Move Lab down",
                        )
                        .clicked()
                        {
                            actions.push(SidebarAction::MoveLabDown(lab.id));
                        }
                        if icon_button(ui, SidebarIcon::MoveUp, idx > 0, "Move Lab up").clicked() {
                            actions.push(SidebarAction::MoveLabUp(lab.id));
                        }
                        if folded {
                            if err_count > 0 || attn_count > 0 {
                                let col = if err_count > 0 {
                                    pal.color_error
                                } else {
                                    pal.color_warn
                                };
                                let total = err_count + attn_count;
                                ui.label(
                                    RichText::new(format!("!{total}"))
                                        .monospace()
                                        .size(typo.scaled_mono(9.5))
                                        .strong()
                                        .color(col),
                                )
                                .on_hover_text(format!(
                                    "{err_count} error(s), {attn_count} needing approval"
                                ));
                            } else if busy_count > 0 {
                                let (d, resp) = ui.allocate_exact_size(
                                    egui::vec2(8.0, 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .circle_filled(d.center(), 3.4, pal.color_running);
                                resp.on_hover_text(format!("{busy_count} active agent(s)"));
                            }
                        }

                        let name_w = ui.available_width().max(24.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(name_w, ui.spacing().interact_size.y),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_max_width(name_w);
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(&lab.name).strong())
                                            .truncate(),
                                    )
                                    .on_hover_text(format!(
                                        "{}\nFocus Lab\n{}",
                                        lab.name,
                                        lab.root_path.display()
                                    ))
                                    .clicked()
                                {
                                    actions.push(SidebarAction::FocusLab(lab.id));
                                }
                            },
                        );
                    });
                });

                if folded {
                    return;
                }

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
                            let (d, _) =
                                ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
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
                                            .color(theme::provider_color(agent.provider))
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
                            workflow_row(ui, wf, actions);
                        });
                    }
                }
            });
        ui.add_space(6.0);
    }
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
