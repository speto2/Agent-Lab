use eframe::egui::{self, RichText, Stroke};

use crate::model::{
    find_preset_by_id, presets_for_kind, AgentConfig, BehaviorPreset, PresetKind,
};
use crate::ui::theme;

#[derive(Debug, Clone)]
pub struct PersonaDialogState {
    pub active_tab: PresetKind,
    pub selected_id: Option<String>,
    /// Draft being created or edited (always custom / non-builtin).
    pub editing: Option<BehaviorPreset>,
    pub is_new_draft: bool,
    pub error: Option<String>,
}

impl PersonaDialogState {
    pub fn open(kind: PresetKind) -> Self {
        Self {
            active_tab: kind,
            selected_id: None,
            editing: None,
            is_new_draft: false,
            error: None,
        }
    }

    pub fn switch_tab(&mut self, kind: PresetKind) {
        if self.active_tab != kind {
            self.active_tab = kind;
            self.selected_id = None;
            self.editing = None;
            self.is_new_draft = false;
            self.error = None;
        }
    }

    pub fn start_new(&mut self, kind: PresetKind) {
        self.active_tab = kind;
        let draft = BehaviorPreset::new_custom(kind, "", "", "");
        self.selected_id = Some(draft.id.clone());
        self.editing = Some(draft);
        self.is_new_draft = true;
        self.error = None;
    }
}

#[derive(Debug, Clone)]
pub enum PersonaDialogAction {
    SavePreset(BehaviorPreset),
    DeletePreset(String),
    Close,
}

/// Reusable Role ComboBox picker + "Manage" button.
/// Returns `true` if the user clicked "Manage".
pub fn show_role_picker(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    role_id: &mut Option<String>,
    role_label: &mut String,
    custom_presets: &[BehaviorPreset],
) -> bool {
    let mut open_manager = false;
    let all_roles = presets_for_kind(PresetKind::Role, custom_presets);
    let selected_text = role_id
        .as_deref()
        .and_then(|id| all_roles.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .or_else(|| {
            let trimmed = role_label.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(format!("{trimmed} (custom text)"))
            }
        })
        .unwrap_or_else(|| "None".to_string());

    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(selected_text)
            .width(180.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(role_id.is_none() && role_label.trim().is_empty(), "None")
                    .clicked()
                {
                    *role_id = None;
                    role_label.clear();
                }
                ui.separator();
                let mut showed_custom_sep = false;
                for preset in &all_roles {
                    if !preset.builtin && !showed_custom_sep {
                        ui.separator();
                        showed_custom_sep = true;
                    }
                    let is_sel = role_id.as_deref() == Some(preset.id.as_str());
                    let label = if preset.builtin {
                        preset.name.clone()
                    } else {
                        format!("{} (Custom)", preset.name)
                    };
                    let resp = ui.selectable_label(is_sel, label);
                    let resp = if !preset.summary.trim().is_empty() {
                        resp.on_hover_text(&preset.summary)
                    } else {
                        resp
                    };
                    if resp.clicked() {
                        *role_id = Some(preset.id.clone());
                        *role_label = preset.name.clone();
                    }
                }
            });
        if ui
            .small_button("+ / Edit")
            .on_hover_text("Create or manage custom Roles")
            .clicked()
        {
            open_manager = true;
        }
    });
    open_manager
}

/// Reusable Personality ComboBox picker + "Manage" button.
/// Returns `true` if the user clicked "Manage".
pub fn show_personality_picker(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    personality_id: &mut Option<String>,
    custom_presets: &[BehaviorPreset],
) -> bool {
    let mut open_manager = false;
    let all_personalities = presets_for_kind(PresetKind::Personality, custom_presets);
    let selected_text = personality_id
        .as_deref()
        .and_then(|id| all_personalities.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "None".to_string());

    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(selected_text)
            .width(180.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(personality_id.is_none(), "None")
                    .clicked()
                {
                    *personality_id = None;
                }
                ui.separator();
                let mut showed_custom_sep = false;
                for preset in &all_personalities {
                    if !preset.builtin && !showed_custom_sep {
                        ui.separator();
                        showed_custom_sep = true;
                    }
                    let is_sel = personality_id.as_deref() == Some(preset.id.as_str());
                    let label = if preset.builtin {
                        preset.name.clone()
                    } else {
                        format!("{} (Custom)", preset.name)
                    };
                    let resp = ui.selectable_label(is_sel, label);
                    let resp = if !preset.summary.trim().is_empty() {
                        resp.on_hover_text(&preset.summary)
                    } else {
                        resp
                    };
                    if resp.clicked() {
                        *personality_id = Some(preset.id.clone());
                    }
                }
            });
        if ui
            .small_button("+ / Edit")
            .on_hover_text("Create or manage custom Personalities")
            .clicked()
        {
            open_manager = true;
        }
    });
    open_manager
}

/// Floating manager modal for viewing built-in Roles & Personalities and
/// creating, editing, duplicating, or deleting custom ones.
pub fn show_persona_dialog(
    ctx: &egui::Context,
    state: &mut PersonaDialogState,
    custom_presets: &[BehaviorPreset],
    agents: &[AgentConfig],
) -> Option<PersonaDialogAction> {
    let mut action = None;
    let mut open = true;
    let pal = theme::palette();

    egui::Window::new("Roles & Personalities")
        .id(egui::Id::new("persona_manager_dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([660.0, 470.0])
        .min_size([520.0, 380.0])
        .show(ctx, |ui| {
            // Top tab strip + New button
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        state.active_tab == PresetKind::Role,
                        RichText::new("Roles").strong(),
                    )
                    .clicked()
                {
                    state.switch_tab(PresetKind::Role);
                }
                if ui
                    .selectable_label(
                        state.active_tab == PresetKind::Personality,
                        RichText::new("Personalities").strong(),
                    )
                    .clicked()
                {
                    state.switch_tab(PresetKind::Personality);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn_label = format!("+ New {}", state.active_tab.label());
                    if ui.button(RichText::new(btn_label).strong()).clicked() {
                        state.start_new(state.active_tab);
                    }
                });
            });
            ui.separator();

            let presets = presets_for_kind(state.active_tab, custom_presets);

            // Auto-select first preset when nothing is selected and not creating new.
            if state.selected_id.is_none() && state.editing.is_none() {
                state.selected_id = presets.first().map(|p| p.id.clone());
            }

            let available_h = (ui.available_height() - 6.0).max(260.0);
            ui.horizontal_top(|ui| {
                // Left list: Built-in + Custom presets
                ui.allocate_ui_with_layout(
                    egui::vec2(210.0, available_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(("persona_list_scroll", state.active_tab))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("BUILT-IN")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.text_muted),
                                );
                                ui.add_space(2.0);
                                for preset in presets.iter().filter(|p| p.builtin) {
                                    let sel = state.selected_id.as_deref()
                                        == Some(preset.id.as_str())
                                        && !state.is_new_draft;
                                    let used = count_usage(agents, preset);
                                    let label = if used > 0 {
                                        format!("{} ({used})", preset.name)
                                    } else {
                                        preset.name.clone()
                                    };
                                    if ui.selectable_label(sel, label).clicked() {
                                        state.selected_id = Some(preset.id.clone());
                                        state.editing = None;
                                        state.is_new_draft = false;
                                        state.error = None;
                                    }
                                }

                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("CUSTOM")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.text_muted),
                                );
                                ui.add_space(2.0);
                                let custom_list: Vec<&BehaviorPreset> =
                                    presets.iter().filter(|p| !p.builtin).collect();
                                if custom_list.is_empty() {
                                    ui.label(
                                        RichText::new("None yet. Click + New.")
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                }
                                for preset in custom_list {
                                    let sel = state.selected_id.as_deref()
                                        == Some(preset.id.as_str())
                                        && !state.is_new_draft;
                                    let used = count_usage(agents, preset);
                                    let label = if used > 0 {
                                        format!("{} ({used})", preset.name)
                                    } else {
                                        preset.name.clone()
                                    };
                                    if ui.selectable_label(sel, label).clicked() {
                                        state.selected_id = Some(preset.id.clone());
                                        state.editing = Some(preset.clone());
                                        state.is_new_draft = false;
                                        state.error = None;
                                    }
                                }
                            });
                    },
                );

                ui.separator();

                // Right detail / editor pane
                ui.vertical(|ui| {
                    if let Some(ref mut draft) = state.editing {
                        let heading = if state.is_new_draft {
                            format!("New Custom {}", draft.kind.label())
                        } else {
                            format!("Edit Custom {}", draft.kind.label())
                        };
                        ui.label(RichText::new(heading).strong().size(14.0));
                        ui.add_space(6.0);

                        egui::Grid::new("persona_edit_grid")
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Name:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut draft.name)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("e.g. Security Auditor or Stoic"),
                                );
                                ui.end_row();

                                ui.label("Summary:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut draft.summary)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("Short 1-line description shown on hover"),
                                );
                                ui.end_row();
                            });

                        ui.add_space(6.0);
                        ui.label("Behavioral Instructions (always applied to assigned agents):");
                        ui.add(
                            egui::TextEdit::multiline(&mut draft.instructions)
                                .desired_rows(8)
                                .desired_width(f32::INFINITY)
                                .hint_text(
                                    "Describe how agents with this role or personality should think, act, and respond...",
                                ),
                        );

                        if let Some(ref err) = state.error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(err).color(pal.color_error));
                        }

                        ui.add_space(10.0);
                        let mut save_clicked = false;
                        let mut cancel_clicked = false;
                        let mut delete_id: Option<String> = None;
                        let used = if state.is_new_draft {
                            0
                        } else {
                            count_usage(agents, draft)
                        };

                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Save").strong()).clicked() {
                                save_clicked = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel_clicked = true;
                            }
                            if !state.is_new_draft {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let del_resp = ui.button(
                                            RichText::new("Delete").color(pal.color_error),
                                        );
                                        let del_resp = if used > 0 {
                                            del_resp.on_hover_text(format!(
                                                "Used by {used} agent(s); deleting clears it on those agents."
                                            ))
                                        } else {
                                            del_resp
                                        };
                                        if del_resp.clicked() {
                                            delete_id = Some(draft.id.clone());
                                        }
                                    },
                                );
                            }
                        });

                        if save_clicked {
                            let name = draft.name.trim().to_string();
                            let instructions = draft.instructions.trim().to_string();
                            let duplicate = presets.iter().any(|p| {
                                p.id != draft.id
                                    && p.name.eq_ignore_ascii_case(&name)
                            });
                            if name.is_empty() {
                                state.error = Some("Name cannot be empty.".to_string());
                            } else if instructions.is_empty() {
                                state.error =
                                    Some("Behavioral instructions cannot be empty.".to_string());
                            } else if duplicate {
                                state.error = Some(format!(
                                    "A {} named \"{name}\" already exists.",
                                    draft.kind.label().to_lowercase()
                                ));
                            } else {
                                let mut saved = draft.clone();
                                saved.name = name;
                                saved.summary = saved.summary.trim().to_string();
                                saved.instructions = instructions;
                                saved.builtin = false;
                                state.selected_id = Some(saved.id.clone());
                                state.is_new_draft = false;
                                state.error = None;
                                state.editing = None;
                                action = Some(PersonaDialogAction::SavePreset(saved));
                            }
                        } else if cancel_clicked {
                            if state.is_new_draft {
                                state.selected_id = presets.first().map(|p| p.id.clone());
                            }
                            state.editing = None;
                            state.is_new_draft = false;
                            state.error = None;
                        } else if let Some(id) = delete_id {
                            state.editing = None;
                            state.selected_id = None;
                            state.is_new_draft = false;
                            state.error = None;
                            action = Some(PersonaDialogAction::DeletePreset(id));
                        }
                    } else if let Some(selected) = state
                        .selected_id
                        .as_deref()
                        .and_then(|id| find_preset_by_id(id, custom_presets))
                    {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&selected.name).strong().size(15.0));
                            if selected.builtin {
                                theme::pill(ui, "BUILT-IN", pal.text_muted);
                            } else {
                                theme::pill(ui, "CUSTOM", pal.accent_brand);
                            }
                        });
                        if !selected.summary.trim().is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new(&selected.summary).color(pal.text_muted));
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("BEHAVIORAL INSTRUCTIONS")
                                .size(10.0)
                                .strong()
                                .color(pal.text_muted),
                        );
                        egui::Frame::NONE
                            .fill(pal.bg_input)
                            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                            .inner_margin(8.0)
                            .corner_radius(4.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(&selected.instructions);
                            });

                        let used = count_usage(agents, &selected);
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "Currently assigned to {used} agent{}.",
                                if used == 1 { "" } else { "s" }
                            ))
                            .size(11.0)
                            .color(pal.text_muted),
                        );

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("Duplicate as Custom").clicked() {
                                let copy = BehaviorPreset::new_custom(
                                    selected.kind,
                                    format!("{} (Custom)", selected.name),
                                    selected.summary.clone(),
                                    selected.instructions.clone(),
                                );
                                state.selected_id = Some(copy.id.clone());
                                state.editing = Some(copy);
                                state.is_new_draft = true;
                                state.error = None;
                            }
                            if !selected.builtin && ui.button("Edit").clicked() {
                                state.editing = Some(selected.clone());
                                state.is_new_draft = false;
                                state.error = None;
                            }
                        });
                    } else {
                        ui.label(
                            RichText::new("Select a preset on the left or click + New.")
                                .color(pal.text_muted),
                        );
                    }
                });
            });
        });

    if !open && action.is_none() {
        action = Some(PersonaDialogAction::Close);
    }
    action
}

fn count_usage(agents: &[AgentConfig], preset: &BehaviorPreset) -> usize {
    match preset.kind {
        PresetKind::Role => agents
            .iter()
            .filter(|a| a.role_id.as_deref() == Some(preset.id.as_str()))
            .count(),
        PresetKind::Personality => agents
            .iter()
            .filter(|a| a.personality_id.as_deref() == Some(preset.id.as_str()))
            .count(),
    }
}
