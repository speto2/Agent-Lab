use eframe::egui::{self, RichText};

use super::config::fresh_session_button;
use super::AgentWindowAction;
use crate::model::{
    AgentConfig, AgentStatus, EffortLevel, PermissionMode, HERMES_DEFAULT_EFFORT,
    HERMES_DEFAULT_MODEL,
};
use crate::runtime::hermes::HERMES_PROVIDER_MISSING;
use crate::ui::theme;

pub(in crate::ui) const HERMES_MODELS: [(&str, &str); 2] = [
    ("qwen4", "qwen4 (131,072 context)"),
    ("glimmer", "glimmer (196,608 context)"),
];

const EFFORT_NOTE: &str = "Only Low effort has been tested with Hermes.";
const SHARED_PROFILE_NOTE: &str = "All Hermes agents share one Hermes profile: its settings, SOUL.md and memory. Capability profiles are not available.";
const LAUNCH_CHANGE_NOTE: &str =
    "This change starts a fresh session with the next message. The chat is kept.";
const BROWSER_NOTE: &str = "Browser Access is not available for Hermes agents.";
const FOLDER_NOTE: &str =
    "Hermes does not keep an agent inside its folders. Extra folders are only named in the prompt.";

fn note(ui: &mut egui::Ui, text: &str, is_warning: bool) {
    let pal = theme::palette();
    let color = if is_warning {
        pal.color_warn
    } else {
        pal.text_secondary
    };
    ui.add_space(4.0);
    ui.label(
        RichText::new(text)
            .size(theme::typography().scaled_ui(11.0))
            .color(color),
    );
}

fn changes_launch(saved: &AgentConfig, draft: &AgentConfig) -> bool {
    let launch = |a: &AgentConfig| {
        let model = a.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
        (
            model.unwrap_or(HERMES_DEFAULT_MODEL).to_string(),
            a.effort.unwrap_or(HERMES_DEFAULT_EFFORT),
            a.permission_mode == PermissionMode::Bypass,
            a.lab_id,
        )
    };
    launch(saved) != launch(draft)
}

pub(super) fn show_runtime_notes(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    draft: &AgentConfig,
    busy: bool,
    actions: &mut Vec<AgentWindowAction>,
) {
    note(ui, EFFORT_NOTE, false);
    note(ui, SHARED_PROFILE_NOTE, false);
    let has_session = agent.session_id.as_deref().is_some_and(|s| !s.is_empty());
    if agent.provider != draft.provider || !has_session {
        return;
    }
    let is_changed = changes_launch(agent, draft);
    if is_changed {
        note(ui, LAUNCH_CHANGE_NOTE, true);
    }
    ui.add_space(4.0);
    fresh_session_button(ui, agent.id, busy, is_changed, actions);
}

pub(super) fn show_browser_note(ui: &mut egui::Ui) {
    note(ui, BROWSER_NOTE, false);
}

pub(super) fn show_wait_note(ui: &mut egui::Ui, status: &AgentStatus) {
    if let Some(text) = status.wait_note() {
        note(ui, &text, true);
        ui.add_space(4.0);
    }
}

pub(in crate::ui) fn show_new_agent_rows(ui: &mut egui::Ui, agent: &mut AgentConfig) {
    ui.label("Custom Model ID:");
    ui.text_edit_singleline(agent.model.get_or_insert_default());
    ui.end_row();

    ui.label("Reasoning Effort:");
    ui.vertical(|ui| {
        let effort = agent.effort.get_or_insert(HERMES_DEFAULT_EFFORT);
        egui::ComboBox::from_id_salt("add_agent_effort")
            .selected_text(effort.label())
            .show_ui(ui, |ui| {
                for e in EffortLevel::ALL {
                    ui.selectable_value(effort, e, e.label());
                }
            });
        note(ui, EFFORT_NOTE, false);
    });
    ui.end_row();
}

pub(in crate::ui) fn show_new_agent_notes(ui: &mut egui::Ui, is_ready: bool) {
    if !is_ready {
        note(ui, HERMES_PROVIDER_MISSING, true);
    }
    note(ui, SHARED_PROFILE_NOTE, false);
}

pub(super) fn show_folder_note(ui: &mut egui::Ui) {
    note(ui, FOLDER_NOTE, false);
}
