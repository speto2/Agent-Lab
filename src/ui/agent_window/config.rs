use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use std::path::PathBuf;
use std::sync::Arc;

use super::hermes;
use super::widgets::{paint_hairline, paint_status_dot};
use super::{AgentWindowAction, AgentWindowState};
use crate::model::{
    AgentConfig, AgentKind, AvatarShape, BehaviorPreset, BrowserAccess, CapabilityState,
    EffortLevel, Lab, ModelOption, PermissionMode, PresetKind, Provider, HERMES_DEFAULT_EFFORT,
    HERMES_DEFAULT_MODEL,
};
use crate::overseer::memory::MEMORY_TTL_DAYS;
use crate::ui::image_picker::ImagePickerState;
use crate::ui::{avatar_editor, persona_dialog, profile_dialog, theme};

#[allow(clippy::too_many_arguments)]
pub(super) fn show_config_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    labs: &[Lab],
    agy_models: &[ModelOption],
    custom_presets: &[BehaviorPreset],
    busy: bool,
    win_state: &mut AgentWindowState,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    if win_state.config_draft.is_none() {
        win_state.config_baseline = Some(agent.clone());
        win_state.custom_model_input = agent.model.clone().unwrap_or_default();
    }
    let mut open_avatar_picker = false;
    let capabilities = Arc::clone(&win_state.capabilities);
    let baseline = win_state.config_baseline.as_ref().unwrap_or(agent).clone();
    let draft = win_state.config_draft.get_or_insert_with(|| agent.clone());
    let is_dirty = is_config_dirty(&baseline, draft);
    let draft_for_save = draft.clone();

    // Sticky bottom action bar with dirty-state indicator
    egui::TopBottomPanel::bottom(ui.id().with(("config_footer", agent.id)))
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show_inside(ui, |ui| {
            ui.add_space(4.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let save_btn = egui::Button::new(
                    RichText::new("Save Changes")
                        .monospace()
                        .size(typo.scaled_mono(10.5))
                        .strong()
                        .color(if is_dirty {
                            pal.accent_brand
                        } else {
                            pal.text_primary
                        }),
                )
                .fill(if is_dirty {
                    Color32::from_rgba_unmultiplied(
                        pal.accent_brand.r(),
                        pal.accent_brand.g(),
                        pal.accent_brand.b(),
                        32,
                    )
                } else {
                    pal.bg_widget_inactive
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if is_dirty {
                        pal.accent_brand
                    } else {
                        pal.border_subtle
                    },
                ));
                if ui.add(save_btn).clicked() {
                    actions.push(AgentWindowAction::SaveConfig(Box::new(
                        draft_for_save.clone(),
                    )));
                }

                if is_dirty {
                    paint_status_dot(ui, pal.color_warn, false, 2.8);
                    ui.label(
                        RichText::new("Unsaved changes")
                            .monospace()
                            .size(typo.scaled_mono(10.0))
                            .color(pal.color_warn),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match agent.kind {
                        // The Environment Overseer cannot be deleted.
                        AgentKind::EnvOverseer => {}
                        AgentKind::LabOverseer => {
                            if ui
                                .button(
                                    RichText::new("Delete Overseer")
                                        .monospace()
                                        .size(typo.scaled_mono(10.0))
                                        .color(pal.color_error),
                                )
                                .on_hover_text(
                                    "This Lab will have no overseer. It is not re-created on restart.",
                                )
                                .clicked()
                            {
                                actions.push(AgentWindowAction::DeleteAgent(agent.id));
                            }
                        }
                        AgentKind::Worker => {
                            if ui
                                .button(
                                    RichText::new("Delete Agent")
                                        .monospace()
                                        .size(typo.scaled_mono(10.0))
                                        .color(pal.color_error),
                                )
                                .clicked()
                            {
                                actions.push(AgentWindowAction::DeleteAgent(agent.id));
                            }
                        }
                    }
                });
            });
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show_inside(ui, |ui| {
            let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);
            egui::ScrollArea::vertical()
                .id_salt(("config_scroll", agent.id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_max_width(scroll_inner_w);
            // Section 1: Identity
            config_section(ui, "IDENTITY", |ui| {
                egui::Grid::new(("agent_cfg_identity", agent.id))
                    .num_columns(2)
                    .spacing([12.0, 7.0])
                    .show(ui, |ui| {
                        ui.label("Name:");
                        ui.text_edit_singleline(&mut draft.name);
                        ui.end_row();

                        ui.label("Role:");
                        if persona_dialog::show_role_picker(
                            ui,
                            ("cfg_role", agent.id),
                            &mut draft.role_id,
                            &mut draft.role,
                            custom_presets,
                        ) {
                            actions.push(AgentWindowAction::OpenPersonaManager(PresetKind::Role));
                        }
                        ui.end_row();

                        ui.label("Personality:");
                        if persona_dialog::show_personality_picker(
                            ui,
                            ("cfg_personality", agent.id),
                            &mut draft.personality_id,
                            custom_presets,
                        ) {
                            actions.push(AgentWindowAction::OpenPersonaManager(
                                PresetKind::Personality,
                            ));
                        }
                        ui.end_row();

                        ui.label("Assigned Lab:");
                        let cur_lab_name = labs
                            .iter()
                            .find(|l| l.id == draft.lab_id)
                            .map(|l| l.name.clone())
                            .unwrap_or_else(|| "Select Lab".to_string());
                        if agent.is_overseer() {
                            ui.label(format!("{cur_lab_name} ({})", agent.kind.label()));
                        } else {
                            egui::ComboBox::from_id_salt(("cfg_lab", agent.id))
                                .selected_text(cur_lab_name)
                                .show_ui(ui, |ui| {
                                    for lab in labs.iter().filter(|l| !l.is_command()) {
                                        ui.selectable_value(&mut draft.lab_id, lab.id, &lab.name);
                                    }
                                });
                        }
                        ui.end_row();

                        ui.label("Avatar Image:");
                        avatar_editor::show_avatar_image_row(
                            ui,
                            &mut draft.avatar_image,
                            &mut open_avatar_picker,
                        );
                        ui.end_row();

                        let has_image = draft.avatar_image.is_some();

                        ui.label("Avatar Shape:");
                        ui.add_enabled_ui(!has_image, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for shape in AvatarShape::ALL {
                                    ui.selectable_value(
                                        &mut draft.avatar_shape,
                                        shape,
                                        shape.label(),
                                    );
                                }
                            });
                        });
                        ui.end_row();

                        ui.label("Avatar Color:");
                        ui.add_enabled_ui(!has_image, |ui| {
                            avatar_editor::show_avatar_color_row(
                                ui,
                                ("cfg_avatar_color", agent.id),
                                &mut draft.avatar_color,
                            );
                        });
                        ui.end_row();
                    });
            });

            ui.add_space(8.0);

            // Section 2: Runtime & Model
            config_section(ui, "RUNTIME & MODEL", |ui| {
                egui::Grid::new(("agent_cfg_runtime", agent.id))
                    .num_columns(2)
                    .spacing([12.0, 7.0])
                    .show(ui, |ui| {
                        ui.label("Backend CLI:");
                        let previous = draft.provider;
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(
                                &mut draft.provider,
                                Provider::Agy,
                                "Antigravity (agy)",
                            );
                            ui.selectable_value(
                                &mut draft.provider,
                                Provider::Claude,
                                "Claude Code",
                            );
                            let is_worker = agent.kind == AgentKind::Worker;
                            for (provider, label, is_offered) in [
                                (Provider::Hermes, "Hermes", is_worker),
                                (Provider::Unsupported, Provider::Unsupported.label(), false),
                            ] {
                                if is_offered || agent.provider == provider {
                                    ui.selectable_value(&mut draft.provider, provider, label);
                                }
                            }
                        });
                        if draft.provider != previous {
                            hermes::follow_provider_switch(&baseline, draft, previous);
                            win_state.custom_model_input = draft.model.clone().unwrap_or_default();
                        }
                        ui.end_row();

                        ui.label("Model:");
                        let is_hermes = draft.provider == Provider::Hermes;
                        let selected_model_txt = draft
                            .model
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(if is_hermes {
                                HERMES_DEFAULT_MODEL
                            } else {
                                "CLI Default"
                            })
                            .to_string();
                        egui::ComboBox::from_id_salt(("cfg_model", agent.id))
                            .selected_text(selected_model_txt)
                            .show_ui(ui, |ui| {
                                if !is_hermes
                                    && ui
                                        .selectable_label(draft.model.is_none(), "CLI Default")
                                        .clicked()
                                {
                                    draft.model = None;
                                    win_state.custom_model_input.clear();
                                }
                                match draft.provider {
                                    Provider::Agy => {
                                        for m in agy_models {
                                            let is_sel =
                                                draft.model.as_deref() == Some(m.id.as_str());
                                            if ui
                                                .selectable_label(
                                                    is_sel,
                                                    format!("{} ({})", m.label, m.id),
                                                )
                                                .clicked()
                                            {
                                                draft.model = Some(m.id.clone());
                                                win_state.custom_model_input = m.id.clone();
                                            }
                                        }
                                    }
                                    Provider::Claude => {
                                        for (id, label) in [
                                            ("sonnet", "Claude Sonnet (latest)"),
                                            ("opus", "Claude Opus (latest)"),
                                            ("haiku", "Claude Haiku (latest)"),
                                        ] {
                                            let is_sel = draft.model.as_deref() == Some(id);
                                            if ui.selectable_label(is_sel, label).clicked() {
                                                draft.model = Some(id.to_string());
                                                win_state.custom_model_input = id.to_string();
                                            }
                                        }
                                    }
                                    Provider::Hermes => {
                                        for (id, label) in hermes::HERMES_MODELS {
                                            let is_sel = draft.model.as_deref() == Some(id);
                                            if ui.selectable_label(is_sel, label).clicked() {
                                                draft.model = Some(id.to_string());
                                                win_state.custom_model_input = id.to_string();
                                            }
                                        }
                                    }
                                    Provider::Unsupported => {}
                                }
                            });
                        ui.end_row();

                        ui.label("Custom Model ID:");
                        if ui
                            .text_edit_singleline(&mut win_state.custom_model_input)
                            .changed()
                        {
                            let trimmed = win_state.custom_model_input.trim();
                            draft.model = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            };
                        }
                        ui.end_row();

                        ui.label("Reasoning Effort:");
                        let effort_txt = draft
                            .effort
                            .or(is_hermes.then_some(HERMES_DEFAULT_EFFORT))
                            .map(|e| e.label())
                            .unwrap_or("Default");
                        egui::ComboBox::from_id_salt(("cfg_effort", agent.id))
                            .selected_text(effort_txt)
                            .show_ui(ui, |ui| {
                                if !is_hermes {
                                    ui.selectable_value(&mut draft.effort, None, "Default");
                                }
                                for e in EffortLevel::ALL {
                                    ui.selectable_value(&mut draft.effort, Some(e), e.label());
                                }
                            });
                        ui.end_row();

                        if !is_hermes {
                            ui.label("Capabilities:");
                            if profile_dialog::show_profile_picker(
                                ui,
                                ("cfg_profile", agent.id),
                                draft.provider,
                                &mut draft.capability_profile_id,
                                &capabilities.profiles,
                            ) {
                                actions.push(AgentWindowAction::OpenProfileManager);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(reason) = draft.provider.run_blocker() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(reason)
                            .size(typo.scaled_ui(11.0))
                            .color(pal.color_warn),
                    );
                }
                if draft.provider == Provider::Hermes {
                    hermes::show_runtime_notes(ui, agent, draft, busy, actions);
                }
                show_profile_notes(ui, agent, draft, &capabilities, busy, actions);
            });

            ui.add_space(8.0);

            // Section 3: Permissions
            config_section(ui, "PERMISSIONS & GUARDRAILS", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Permission Mode:");
                    egui::ComboBox::from_id_salt(("cfg_perm", agent.id))
                        .selected_text(draft.permission_mode.label())
                        .show_ui(ui, |ui| {
                            for m in PermissionMode::ALL {
                                if m.can_run_on(draft.provider) {
                                    ui.selectable_value(&mut draft.permission_mode, m, m.label())
                                        .on_hover_text(m.description_for(draft.provider));
                                }
                            }
                        });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(draft.permission_mode.description_for(draft.provider))
                        .size(typo.scaled_ui(11.0))
                        .color(theme::permission_color(draft.permission_mode)),
                );
                if let Some(warn) = draft.permission_mode.agy_write_warning(draft.provider) {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(warn)
                            .size(typo.scaled_ui(11.0))
                            .color(pal.color_warn),
                    );
                }
                if draft.provider == Provider::Hermes {
                    hermes::show_browser_note(ui);
                } else {
                    show_browser_row(ui, agent, draft);
                }
                if agent.is_overseer() {
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut draft.memory_auto_prune,
                        format!("Automatically remove old memories ({MEMORY_TTL_DAYS} days)"),
                    )
                    .on_hover_text(
                        "Locked notes are never removed automatically. The hard cap still applies when off.",
                    );
                }
            });

            ui.add_space(8.0);

            // Section 4: Instructions & Extra Folders
            config_section(ui, "INSTRUCTIONS & EXTRA FOLDERS", |ui| {
                ui.label(
                    RichText::new("System Persona / Instructions:")
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_secondary),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut draft.system_prompt)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("Optional custom instructions for this agent..."),
                );

                ui.add_space(8.0);
                ui.label(
                    RichText::new(if draft.provider == Provider::Hermes {
                        "Agent Extra Folders:"
                    } else {
                        "Agent Extra Folders (--add-dir):"
                    })
                        .size(typo.scaled_ui(11.5))
                        .color(pal.text_secondary),
                );
                if draft.provider == Provider::Hermes {
                    hermes::show_folder_note(ui);
                }
                let mut remove_idx = None;
                for (i, d) in draft.extra_dirs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(d.display().to_string())
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.text_primary),
                        );
                        if ui.small_button("x").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(idx) = remove_idx {
                    draft.extra_dirs.remove(idx);
                }
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut win_state.new_extra_dir);
                    if ui.button("Add Dir").clicked() {
                        let p = PathBuf::from(win_state.new_extra_dir.trim());
                        if !win_state.new_extra_dir.trim().is_empty()
                            && !draft.extra_dirs.contains(&p)
                        {
                            draft.extra_dirs.push(p);
                            win_state.new_extra_dir.clear();
                        }
                    }
                });
            });
        });
        });
    if open_avatar_picker {
        win_state.avatar_picker = Some(ImagePickerState::new());
    }
}

fn show_browser_row(ui: &mut egui::Ui, agent: &AgentConfig, draft: &mut AgentConfig) {
    let pal = theme::palette();
    let typo = theme::typography();
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Browser Access:");
        egui::ComboBox::from_id_salt(("cfg_browser", agent.id))
            .selected_text(draft.browser_access.label())
            .show_ui(ui, |ui| {
                for mode in BrowserAccess::ALL {
                    ui.selectable_value(&mut draft.browser_access, mode, mode.label())
                        .on_hover_text(mode.description());
                }
            });
    });
    ui.add_space(2.0);
    ui.label(
        RichText::new(draft.browser_access.description())
            .size(typo.scaled_ui(11.0))
            .color(pal.text_secondary),
    );
    if draft.browser_access == BrowserAccess::Attach {
        ui.add_space(2.0);
        ui.label(
            RichText::new("This agent can act in your logged-in Chrome profile.")
                .size(typo.scaled_ui(11.0))
                .strong()
                .color(pal.color_error),
        );
    }
}

pub(super) fn fresh_session_button(
    ui: &mut egui::Ui,
    agent_id: uuid::Uuid,
    busy: bool,
    unsaved: bool,
    actions: &mut Vec<AgentWindowAction>,
) {
    let hint = if unsaved {
        "Save the changes first"
    } else {
        "Wait until the agent is idle, its terminal is closed and no request waits for approval"
    };
    if ui
        .add_enabled(!busy && !unsaved, egui::Button::new("Start fresh session"))
        .on_disabled_hover_text(hint)
        .clicked()
    {
        actions.push(AgentWindowAction::StartFreshSession(agent_id));
    }
}

fn show_profile_notes(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    draft: &AgentConfig,
    capabilities: &CapabilityState,
    busy: bool,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let note_size = theme::typography().scaled_ui(11.0);
    let unsaved = agent.capability_profile_id != draft.capability_profile_id;
    let has_profile = agent.capability_profile_id.is_some() || unsaved;
    let has_session = agent.session_id.as_deref().is_some_and(|s| !s.is_empty());
    if draft.provider == Provider::Claude
        && has_profile
        && has_session
        && agent.provider == Provider::Claude
    {
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "A change applies from the next turn, but context that is already loaded stays \
                 until a fresh session starts. The chat is kept.",
            )
            .size(note_size)
            .color(pal.text_secondary),
        );
        fresh_session_button(ui, agent.id, busy, unsaved, actions);
    }
    let profile = draft
        .capability_profile_id
        .as_deref()
        .and_then(|id| capabilities.profile(id));
    let Some(profile) = profile else {
        return;
    };
    let missing = match draft.provider {
        Provider::Claude => profile.left_out_mentions(&capabilities.catalog, &draft.system_prompt),
        Provider::Agy => {
            profile.agy_left_out_mentions(&capabilities.agy_catalog, &draft.system_prompt)
        }
        Provider::Hermes | Provider::Unsupported => Default::default(),
    };
    if !missing.is_empty() {
        let names: Vec<&str> = missing.iter().map(String::as_str).collect();
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "This agent's instructions mention items that the profile leaves out: {}",
                names.join(", ")
            ))
            .size(note_size)
            .color(pal.color_warn),
        );
    }
}

fn config_section(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let pal = theme::palette();
    let typo = theme::typography();
    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .monospace()
                    .size(typo.scaled_mono(10.0))
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(5.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(6.0);
            add_contents(ui);
        });
}

pub fn is_config_dirty(live: &AgentConfig, draft: &AgentConfig) -> bool {
    live.name != draft.name
        || live.role != draft.role
        || live.role_id != draft.role_id
        || live.personality_id != draft.personality_id
        || live.lab_id != draft.lab_id
        || live.provider != draft.provider
        || live.model != draft.model
        || live.permission_mode != draft.permission_mode
        || live.effort != draft.effort
        || live.avatar_shape != draft.avatar_shape
        || live.avatar_color != draft.avatar_color
        || live.avatar_image != draft.avatar_image
        || live.system_prompt != draft.system_prompt
        || live.extra_dirs != draft.extra_dirs
        || live.memory_auto_prune != draft.memory_auto_prune
        || live.browser_access != draft.browser_access
        || live.capability_profile_id != draft.capability_profile_id
}
