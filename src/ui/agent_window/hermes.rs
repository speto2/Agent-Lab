use eframe::egui::{self, RichText};

use super::config::fresh_session_button;
use super::AgentWindowAction;
use crate::model::{
    AgentConfig, AgentStatus, EffortLevel, PermissionMode, Provider, HERMES_DEFAULT_EFFORT,
    HERMES_DEFAULT_MODEL,
};
use crate::runtime::hermes::HERMES_PROVIDER_MISSING;
use crate::ui::theme;

pub(in crate::ui) const HERMES_MODELS: [(&str, &str); 3] = [
    ("qwen4", "qwen4 (131,072 context)"),
    ("glimmer", "glimmer (196,608 context)"),
    ("qwen4-uncensored", "qwen4-uncensored"),
];

const EFFORT_NOTE: &str = "Only Low effort has been tested with Hermes.";
const SHARED_PROFILE_NOTE: &str = "All Hermes agents share one Hermes profile: its settings, SOUL.md and memory. Capability profiles are not available.";
const LAUNCH_CHANGE_NOTE: &str =
    "This change starts a fresh session with the next message. The chat is kept.";
const RELEASE_WARNING: &str = "The earlier turn may still be running. It may still change files, and two turns may then share the model server.";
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
    if agent.provider != Provider::Hermes {
        show_switch_note(ui, agent, draft);
    }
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

pub(super) fn show_wait_note(
    ui: &mut egui::Ui,
    status: &AgentStatus,
    actions: &mut Vec<AgentWindowAction>,
) {
    let Some(text) = status.wait_note(chrono::Utc::now()) else {
        return;
    };
    note(ui, &text, true);
    if let AgentStatus::Waiting {
        held_until: Some(_),
        ..
    } = status
    {
        ui.add_space(4.0);
        if ui.button("Start now anyway").clicked() {
            actions.push(AgentWindowAction::ReleaseHermesQueue);
        }
        note(ui, RELEASE_WARNING, false);
    }
    ui.add_space(4.0);
}

pub(super) fn follow_provider_switch(
    saved: &AgentConfig,
    draft: &mut AgentConfig,
    previous: Provider,
) {
    if draft.provider == previous || ![draft.provider, previous].contains(&Provider::Hermes) {
        return;
    }
    let is_leaving = draft.provider != Provider::Hermes && saved.provider != Provider::Hermes;
    if !is_leaving && draft.provider != saved.provider {
        draft.adopt_provider_defaults();
        return;
    }
    draft.model = saved.model.clone();
    draft.effort = saved.effort;
    draft.permission_mode = saved.permission_mode;
    draft.capability_profile_id = saved.capability_profile_id.clone();
    draft.browser_access = saved.browser_access;
}

fn show_switch_note(ui: &mut egui::Ui, saved: &AgentConfig, draft: &AgentConfig) {
    let mode = draft.permission_mode;
    let change = if saved.permission_mode == mode {
        format!("keeps its permission mode {}", mode.label())
    } else {
        let (from, to) = (saved.permission_mode.label(), mode.label());
        format!("changes its permission mode from {from} to {to}")
    };
    let text = format!(
        "Saving switches this agent to Hermes and {change}. {} It starts a fresh session, without a capability profile or Browser Access.",
        mode.description_for(Provider::Hermes)
    );
    note(ui, &text, true);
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

#[cfg(test)]
mod tests {
    use super::HERMES_MODELS;
    use crate::overseer::knowledge::ACTIONS_SCHEMA;

    #[test]
    fn overseers_are_told_about_every_model_in_the_pickers() {
        for (id, _) in HERMES_MODELS {
            assert!(ACTIONS_SCHEMA.contains(&format!("`{id}`")), "{id}");
        }
    }
}
