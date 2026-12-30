use eframe::egui::{self, RichText, Stroke};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    AgentConfig, AvatarShape, BehaviorPreset, CapabilityProfile, DiscoveredMcp, Lab, LabLink,
    LinkKind, ModelOption, PermissionMode, PresetKind, Provider, Workflow,
    DEFAULT_OVERSEER_PERSONALITY_ID, DEFAULT_OVERSEER_ROLE_ID,
};
use crate::sim::derive_effective_conduits;
use crate::ui::agent_window::hermes::{self, HERMES_MODELS};
use crate::ui::image_picker::{self, ImagePickerState};
use crate::ui::{avatar_editor, persona_dialog, profile_dialog, theme};

#[derive(Debug, Clone)]
pub struct FolderPickerState {
    pub current_dir: PathBuf,
    pub target: FolderPickerTarget,
    /// Cached subdirectory listing of `listed_dir`, so the directory is not
    /// re-read and stat'ed on the UI thread every frame.
    listing: Option<(PathBuf, Vec<PathBuf>)>,
}

impl FolderPickerState {
    pub fn new(current_dir: PathBuf, target: FolderPickerTarget) -> Self {
        Self {
            current_dir,
            target,
            listing: None,
        }
    }

    fn subdirs(&mut self) -> &[PathBuf] {
        let stale = self
            .listing
            .as_ref()
            .is_none_or(|(dir, _)| *dir != self.current_dir);
        if stale {
            let mut subdirs: Vec<PathBuf> = std::fs::read_dir(&self.current_dir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && !p
                            .file_name()
                            .map(|n| n.to_string_lossy().starts_with('.'))
                            .unwrap_or(false)
                })
                .collect();
            subdirs.sort();
            self.listing = Some((self.current_dir.clone(), subdirs));
        }
        self.listing.as_ref().map_or(&[], |(_, v)| v.as_slice())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderPickerTarget {
    LabRoot,
    LabExtraDir,
}

#[derive(Debug, Clone)]
pub struct LabDialogState {
    pub is_new: bool,
    pub lab: Lab,
    pub root_path_input: String,
    pub extra_dir_input: String,
    pub error_msg: Option<String>,
    pub folder_picker: Option<FolderPickerState>,
    /// CLI of the Lab Overseer created with a new Lab.
    pub lo_provider: Provider,
    /// Role & Personality of the Lab Overseer created with a new Lab.
    pub lo_role_id: Option<String>,
    pub lo_role_label: String,
    pub lo_personality_id: Option<String>,
    /// `lab.auto_watch` when the dialog opened, to tell a user edit from a
    /// change made elsewhere meanwhile.
    pub auto_watch_baseline: Option<bool>,
}

impl LabDialogState {
    pub fn new_lab(suggested_pos: [f32; 2], default_dir: PathBuf) -> Self {
        let lab = Lab::new("New Lab", default_dir.clone(), suggested_pos);
        Self {
            is_new: true,
            lab,
            root_path_input: default_dir.display().to_string(),
            extra_dir_input: String::new(),
            error_msg: None,
            folder_picker: None,
            lo_provider: Provider::Claude,
            lo_role_id: Some(DEFAULT_OVERSEER_ROLE_ID.to_string()),
            lo_role_label: "Coordinator".to_string(),
            lo_personality_id: Some(DEFAULT_OVERSEER_PERSONALITY_ID.to_string()),
            auto_watch_baseline: None,
        }
    }

    pub fn edit_lab(lab: Lab) -> Self {
        let root_path_input = lab.root_path.display().to_string();
        let auto_watch_baseline = lab.auto_watch;
        Self {
            is_new: false,
            lab,
            root_path_input,
            extra_dir_input: String::new(),
            error_msg: None,
            folder_picker: None,
            lo_provider: Provider::Claude,
            lo_role_id: Some(DEFAULT_OVERSEER_ROLE_ID.to_string()),
            lo_role_label: "Coordinator".to_string(),
            lo_personality_id: Some(DEFAULT_OVERSEER_PERSONALITY_ID.to_string()),
            auto_watch_baseline,
        }
    }
}

#[derive(Debug, Clone)]
pub enum LabDialogAction {
    SaveLab(Lab),
    DeleteLab(Uuid),
    /// Global Lab Overseer auto-watch default (toggled in the Command Lab dialog).
    SetGlobalAutoWatch(bool),
    OpenPersonaManager(PresetKind),
    Close,
}

pub fn show_lab_dialog(
    ctx: &egui::Context,
    state: &mut LabDialogState,
    all_mcps: &[DiscoveredMcp],
    global_auto_watch: bool,
    custom_presets: &[BehaviorPreset],
) -> Option<LabDialogAction> {
    let mut action = None;
    let mut open = true;
    let pal = theme::palette();
    let is_command = state.lab.is_command();
    let title = if state.is_new {
        "Create New Lab"
    } else if is_command {
        "Edit Command Lab"
    } else {
        "Edit Lab"
    };

    let lab_win_id = egui::Id::new("lab_dialog_win");
    crate::ui::window_resize::show_resizable_window(
        ctx,
        lab_win_id,
        title,
        &mut open,
        false,
        [500.0, 440.0],
        [360.0, 280.0],
        |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                egui::Grid::new("lab_form_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Lab Name:");
                        if is_command {
                            ui.label(&state.lab.name);
                        } else {
                            ui.text_edit_singleline(&mut state.lab.name);
                        }
                        ui.end_row();

                        ui.label("Workspace Folder:");
                        if is_command {
                            // Generated knowledge-pack files live here; not editable.
                            ui.label(
                                RichText::new(state.root_path_input.as_str())
                                    .monospace()
                                    .size(11.0),
                            );
                        } else {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.root_path_input)
                                    .desired_width(240.0),
                            );
                            if ui.button("Browse").clicked() {
                                let start = PathBuf::from(state.root_path_input.trim());
                                let dir = if start.is_dir() {
                                    start
                                } else {
                                    home_dir()
                                };
                                state.folder_picker =
                                    Some(FolderPickerState::new(dir, FolderPickerTarget::LabRoot));
                            }
                        });
                        }
                        ui.end_row();

                        if is_command {
                            ui.label("Auto-watch:");
                            let mut on = global_auto_watch;
                            if ui
                                .checkbox(&mut on, "Lab Overseer auto-watch (global default)")
                                .on_hover_text(
                                    "Lab Overseers react on their own when a worker fails, needs \
                                     approval or finishes a task they sent. Each Lab can override this.",
                                )
                                .changed()
                            {
                                action = Some(LabDialogAction::SetGlobalAutoWatch(on));
                            }
                            ui.end_row();
                        } else {
                            ui.label("Auto-watch:");
                            ui.horizontal(|ui| {
                                let default_label = format!(
                                    "Default ({})",
                                    if global_auto_watch { "on" } else { "off" }
                                );
                                ui.selectable_value(&mut state.lab.auto_watch, None, default_label);
                                ui.selectable_value(&mut state.lab.auto_watch, Some(true), "On");
                                ui.selectable_value(&mut state.lab.auto_watch, Some(false), "Off");
                            })
                            .response
                            .on_hover_text("Whether this Lab's overseer reacts to worker events on its own");
                            ui.end_row();
                        }

                        if state.is_new {
                            ui.label("Lab Overseer CLI:");
                            ui.horizontal(|ui| {
                                ui.selectable_value(
                                    &mut state.lo_provider,
                                    Provider::Claude,
                                    "Claude Code",
                                );
                                ui.selectable_value(
                                    &mut state.lo_provider,
                                    Provider::Agy,
                                    "Antigravity (agy)",
                                );
                            })
                            .response
                            .on_hover_text(
                                "Every new Lab gets a Lab Overseer. You can change its CLI later in its Config tab.",
                            );
                            ui.end_row();

                            ui.label("Overseer Role:");
                            if persona_dialog::show_role_picker(
                                ui,
                                "new_lab_lo_role",
                                &mut state.lo_role_id,
                                &mut state.lo_role_label,
                                custom_presets,
                            ) {
                                action = Some(LabDialogAction::OpenPersonaManager(PresetKind::Role));
                            }
                            ui.end_row();

                            ui.label("Overseer Personality:");
                            if persona_dialog::show_personality_picker(
                                ui,
                                "new_lab_lo_personality",
                                &mut state.lo_personality_id,
                                custom_presets,
                            ) {
                                action = Some(LabDialogAction::OpenPersonaManager(
                                    PresetKind::Personality,
                                ));
                            }
                            ui.end_row();
                        }

                        ui.label("Accent Color:");
                        ui.horizontal(|ui| {
                            for c in theme::LAB_ACCENT_PALETTE {
                                let col = theme::rgb(c);
                                let selected = state.lab.accent_color == c;
                                let (r, resp) = ui.allocate_exact_size(
                                    egui::vec2(20.0, 20.0),
                                    egui::Sense::click(),
                                );
                                ui.painter().circle_filled(r.center(), 8.0, col);
                                if selected {
                                    ui.painter().circle_stroke(
                                        r.center(),
                                        9.2,
                                        Stroke::new(1.6_f32, pal.text_primary),
                                    );
                                }
                                if resp.clicked() {
                                    state.lab.accent_color = c;
                                }
                            }
                        });
                        ui.end_row();
                    });

                ui.add_space(8.0);
                ui.label(
                    RichText::new("Connected Folders (--add-dir)")
                        .strong()
                        .size(12.0),
                );
                ui.label(
                    RichText::new("Additional directories mounted visually in this Lab and granted to its agents.")
                        .size(11.0)
                        .color(pal.text_muted),
                );

                let mut rm_idx = None;
                for (i, d) in state.lab.extra_dirs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d.display().to_string()).monospace().size(11.0));
                        if ui.small_button("Remove").clicked() {
                            rm_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = rm_idx {
                    state.lab.extra_dirs.remove(i);
                }

                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.extra_dir_input)
                            .desired_width(250.0)
                            .hint_text("/path/to/extra/folder"),
                    );
                    if ui.button("Add").clicked() {
                        let p = PathBuf::from(state.extra_dir_input.trim());
                        if !state.extra_dir_input.trim().is_empty()
                            && !state.lab.extra_dirs.contains(&p)
                        {
                            state.lab.extra_dirs.push(p);
                            state.extra_dir_input.clear();
                        }
                    }
                    if ui.button("Browse").clicked() {
                        state.folder_picker = Some(FolderPickerState::new(
                            home_dir(),
                            FolderPickerTarget::LabExtraDir,
                        ));
                    }
                });

                ui.add_space(10.0);
                ui.label(
                    RichText::new("Pinned Services / MCPs (optional filter)")
                        .strong()
                        .size(12.0),
                );
                ui.label(
                    RichText::new("Leave all unchecked to automatically show enabled MCPs for this Lab's agents.")
                        .size(11.0)
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);

                // Deduplicate discovered MCP names
                let mut unique_names: Vec<String> = Vec::new();
                for m in all_mcps {
                    if !unique_names
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&m.name))
                    {
                        unique_names.push(m.name.clone());
                    }
                }
                if unique_names.is_empty() {
                    ui.label(RichText::new("No MCPs discovered yet.").color(pal.text_muted));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for name in &unique_names {
                            let mut pinned = state
                                .lab
                                .pinned_mcps
                                .iter()
                                .any(|p| p.eq_ignore_ascii_case(name));
                            if ui.checkbox(&mut pinned, name).changed() {
                                if pinned {
                                    state.lab.pinned_mcps.push(name.clone());
                                } else {
                                    state
                                        .lab
                                        .pinned_mcps
                                        .retain(|p| !p.eq_ignore_ascii_case(name));
                                }
                            }
                        }
                    });
                }

                ui.add_space(8.0);
                ui.label("Lab Notes:");
                ui.add(
                    egui::TextEdit::multiline(&mut state.lab.notes)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );

                if let Some(ref err) = state.error_msg {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(pal.color_error));
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Save Lab").strong()).clicked() {
                        let root = PathBuf::from(state.root_path_input.trim());
                        if state.lab.name.trim().is_empty() {
                            state.error_msg = Some("Lab name cannot be empty.".to_string());
                        } else if !root.is_dir() {
                            state.error_msg = Some(format!(
                                "Workspace directory does not exist: {}",
                                root.display()
                            ));
                        } else {
                            state.lab.root_path = root;
                            action = Some(LabDialogAction::SaveLab(state.lab.clone()));
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(LabDialogAction::Close);
                    }
                    if !state.is_new && !is_command {
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui
                                    .button(RichText::new("Delete Lab").color(pal.color_error))
                                    .clicked()
                                {
                                    action = Some(LabDialogAction::DeleteLab(state.lab.id));
                                }
                            },
                        );
                    }
                });
            });
        },
    );

    // Built-in directory browser modal
    if let Some(mut picker) = state.folder_picker.take() {
        let mut picker_open = true;
        let mut picker_cancelled = false;
        let mut selected_dir: Option<PathBuf> = None;

        let fp_win_id = egui::Id::new("folder_picker_modal");
        crate::ui::window_resize::show_resizable_window(
            ctx,
            fp_win_id,
            "Select Directory",
            &mut picker_open,
            false,
            [440.0, 360.0],
            [300.0, 240.0],
            |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Home").clicked() {
                        picker.current_dir = home_dir();
                    }
                    if ui.button("Up ..").clicked() {
                        if let Some(parent) = picker.current_dir.parent() {
                            picker.current_dir = parent.to_path_buf();
                        }
                    }
                    ui.label(
                        RichText::new(picker.current_dir.display().to_string())
                            .monospace()
                            .size(11.0),
                    );
                });
                ui.separator();

                let subdirs: Vec<PathBuf> = picker.subdirs().to_vec();

                egui::TopBottomPanel::bottom("folder_picker_footer")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .button(RichText::new("Use This Folder").strong())
                                .clicked()
                            {
                                selected_dir = Some(picker.current_dir.clone());
                            }
                            if ui.button("Cancel").clicked() {
                                picker_cancelled = true;
                            }
                        });
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show_inside(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if subdirs.is_empty() {
                                    ui.label(
                                        RichText::new("(No subdirectories)").color(pal.text_muted),
                                    );
                                }
                                for dir in subdirs {
                                    let name = dir
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_else(|| dir.display().to_string());
                                    if ui
                                        .selectable_label(false, format!("[DIR] {}", name))
                                        .clicked()
                                    {
                                        picker.current_dir = dir;
                                    }
                                }
                            });
                    });
            },
        );

        if let Some(chosen) = selected_dir {
            match picker.target {
                FolderPickerTarget::LabRoot => {
                    state.root_path_input = chosen.display().to_string();
                }
                FolderPickerTarget::LabExtraDir => {
                    if !state.lab.extra_dirs.contains(&chosen) {
                        state.lab.extra_dirs.push(chosen);
                    }
                }
            }
        } else if picker_open && !picker_cancelled {
            state.folder_picker = Some(picker);
        }
    }

    if !open && action.is_none() {
        action = Some(LabDialogAction::Close);
    }
    action
}

// --- Add Agent Dialog ---

#[derive(Debug, Clone)]
pub struct AddAgentDialogState {
    pub agent: AgentConfig,
    pub avatar_picker: Option<ImagePickerState>,
    pub is_hermes_ready: bool,
}

impl AddAgentDialogState {
    pub fn new(lab_id: Uuid) -> Self {
        let mut agent = AgentConfig::new(lab_id, "Agent", "Engineer", Provider::Agy);
        agent.role_id = Some("role:engineer".to_string());
        agent.personality_id = Some("personality:pragmatic".to_string());
        Self {
            agent,
            avatar_picker: None,
            is_hermes_ready: false,
        }
    }
}

pub fn apply_provider_switch(agent: &mut AgentConfig, prev: Provider, next: Provider) {
    let defaults = AgentConfig::new(agent.lab_id, "", "", next);
    agent.provider = next;
    agent.model = defaults.model;
    if [prev, next].contains(&Provider::Hermes) {
        agent.effort = defaults.effort;
        agent.permission_mode = defaults.permission_mode;
    }
    if next == Provider::Hermes {
        agent.capability_profile_id = None;
    }
    let (prev_color, prev_shape) = prev.default_avatar();
    let (next_color, next_shape) = next.default_avatar();
    if agent.avatar_color == prev_color {
        agent.avatar_color = next_color;
    }
    if agent.avatar_shape == prev_shape {
        agent.avatar_shape = next_shape;
    }
}

#[derive(Debug, Clone)]
pub enum AddAgentAction {
    Create(Box<AgentConfig>),
    OpenPersonaManager(PresetKind),
    OpenProfileManager,
    Close,
}

pub fn show_add_agent_dialog(
    ctx: &egui::Context,
    state: &mut AddAgentDialogState,
    labs: &[Lab],
    agy_models: &[ModelOption],
    custom_presets: &[BehaviorPreset],
    profiles: &[CapabilityProfile],
) -> Option<AddAgentAction> {
    let mut action = None;
    let mut open = true;
    let mut open_avatar_picker = false;

    let add_win_id = egui::Id::new("add_agent_dialog");
    crate::ui::window_resize::show_resizable_window(
        ctx,
        add_win_id,
        "Add Agent to Lab",
        &mut open,
        false,
        [450.0, 400.0],
        [360.0, 280.0],
        |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("add_agent_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Lab:");
                            let lab_name = labs
                                .iter()
                                .find(|l| l.id == state.agent.lab_id)
                                .map(|l| l.name.clone())
                                .unwrap_or_else(|| "Select Lab".to_string());
                            egui::ComboBox::from_id_salt("add_agent_lab")
                                .selected_text(lab_name)
                                .show_ui(ui, |ui| {
                                    for l in labs.iter().filter(|l| !l.is_command()) {
                                        ui.selectable_value(&mut state.agent.lab_id, l.id, &l.name);
                                    }
                                });
                            ui.end_row();

                            ui.label("Name:");
                            ui.text_edit_singleline(&mut state.agent.name);
                            ui.end_row();

                            ui.label("Role:");
                            if persona_dialog::show_role_picker(
                                ui,
                                "add_agent_role",
                                &mut state.agent.role_id,
                                &mut state.agent.role,
                                custom_presets,
                            ) {
                                action = Some(AddAgentAction::OpenPersonaManager(PresetKind::Role));
                            }
                            ui.end_row();

                            ui.label("Personality:");
                            if persona_dialog::show_personality_picker(
                                ui,
                                "add_agent_personality",
                                &mut state.agent.personality_id,
                                custom_presets,
                            ) {
                                action = Some(AddAgentAction::OpenPersonaManager(
                                    PresetKind::Personality,
                                ));
                            }
                            ui.end_row();

                            ui.label("CLI Backend:");
                            let prev_provider = state.agent.provider;
                            ui.horizontal_wrapped(|ui| {
                                for (provider, label) in [
                                    (Provider::Agy, "Antigravity (agy)"),
                                    (Provider::Claude, "Claude Code"),
                                    (Provider::Hermes, Provider::Hermes.label()),
                                ] {
                                    if ui
                                        .selectable_value(
                                            &mut state.agent.provider,
                                            provider,
                                            label,
                                        )
                                        .changed()
                                    {
                                        apply_provider_switch(
                                            &mut state.agent,
                                            prev_provider,
                                            provider,
                                        );
                                    }
                                }
                            });
                            ui.end_row();

                            let is_hermes = state.agent.provider == Provider::Hermes;
                            ui.label("Model:");
                            let sel = state
                                .agent
                                .model
                                .as_deref()
                                .unwrap_or("CLI Default")
                                .to_string();
                            egui::ComboBox::from_id_salt("add_agent_model")
                                .selected_text(sel)
                                .show_ui(ui, |ui| {
                                    if !is_hermes
                                        && ui
                                            .selectable_label(
                                                state.agent.model.is_none(),
                                                "CLI Default",
                                            )
                                            .clicked()
                                    {
                                        state.agent.model = None;
                                    }
                                    match state.agent.provider {
                                        Provider::Agy => {
                                            for m in agy_models {
                                                let is_s = state.agent.model.as_deref()
                                                    == Some(m.id.as_str());
                                                if ui.selectable_label(is_s, &m.label).clicked() {
                                                    state.agent.model = Some(m.id.clone());
                                                }
                                            }
                                        }
                                        Provider::Claude => {
                                            for (id, label) in [
                                                ("sonnet", "Claude Sonnet"),
                                                ("opus", "Claude Opus"),
                                                ("haiku", "Claude Haiku"),
                                            ] {
                                                let is_s = state.agent.model.as_deref() == Some(id);
                                                if ui.selectable_label(is_s, label).clicked() {
                                                    state.agent.model = Some(id.to_string());
                                                }
                                            }
                                        }
                                        Provider::Hermes => {
                                            for (id, label) in HERMES_MODELS {
                                                let is_s = state.agent.model.as_deref() == Some(id);
                                                if ui.selectable_label(is_s, label).clicked() {
                                                    state.agent.model = Some(id.to_string());
                                                }
                                            }
                                        }
                                        Provider::Unsupported => {}
                                    }
                                });
                            ui.end_row();

                            if is_hermes {
                                hermes::show_new_agent_rows(ui, &mut state.agent);
                            } else {
                                ui.label("Capabilities:");
                                if profile_dialog::show_profile_picker(
                                    ui,
                                    "add_agent_profile",
                                    state.agent.provider,
                                    &mut state.agent.capability_profile_id,
                                    profiles,
                                ) {
                                    action = Some(AddAgentAction::OpenProfileManager);
                                }
                                ui.end_row();
                            }

                            ui.label("Permissions:");
                            ui.vertical(|ui| {
                                egui::ComboBox::from_id_salt("add_agent_perm")
                                    .selected_text(state.agent.permission_mode.label())
                                    .show_ui(ui, |ui| {
                                        let provider = state.agent.provider;
                                        for m in PermissionMode::ALL {
                                            if !m.can_run_on(provider) {
                                                continue;
                                            }
                                            ui.selectable_value(
                                                &mut state.agent.permission_mode,
                                                m,
                                                m.label(),
                                            )
                                            .on_hover_text(m.description_for(provider));
                                        }
                                    });
                                if is_hermes {
                                    let mode = state.agent.permission_mode;
                                    ui.label(
                                        RichText::new(mode.description_for(Provider::Hermes))
                                            .size(theme::typography().scaled_ui(11.0))
                                            .color(theme::permission_color(mode)),
                                    );
                                }
                                if let Some(warn) = state
                                    .agent
                                    .permission_mode
                                    .agy_write_warning(state.agent.provider)
                                {
                                    ui.label(
                                        RichText::new(warn)
                                            .size(theme::typography().scaled_ui(11.0))
                                            .color(theme::palette().color_warn),
                                    );
                                }
                            });
                            ui.end_row();

                            ui.label("Avatar Image:");
                            avatar_editor::show_avatar_image_row(
                                ui,
                                &mut state.agent.avatar_image,
                                &mut open_avatar_picker,
                            );
                            ui.end_row();

                            let has_image = state.agent.avatar_image.is_some();

                            ui.label("Avatar Shape:");
                            ui.add_enabled_ui(!has_image, |ui| {
                                ui.horizontal(|ui| {
                                    for s in AvatarShape::ALL {
                                        ui.selectable_value(
                                            &mut state.agent.avatar_shape,
                                            s,
                                            s.label(),
                                        );
                                    }
                                });
                            });
                            ui.end_row();

                            ui.label("Color:");
                            ui.add_enabled_ui(!has_image, |ui| {
                                avatar_editor::show_avatar_color_row(
                                    ui,
                                    "add_agent_avatar_color",
                                    &mut state.agent.avatar_color,
                                );
                            });
                            ui.end_row();
                        });

                    if state.agent.provider == Provider::Hermes {
                        hermes::show_new_agent_notes(ui, state.is_hermes_ready);
                    }
                    ui.add_space(6.0);
                    ui.label("System Instructions (optional):");
                    ui.add(
                        egui::TextEdit::multiline(&mut state.agent.system_prompt)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let valid = !state.agent.name.trim().is_empty();
                        if ui
                            .add_enabled(
                                valid,
                                egui::Button::new(RichText::new("Create Agent").strong()),
                            )
                            .clicked()
                        {
                            let mut agent = state.agent.clone();
                            let model = agent.model.as_deref().map(str::trim);
                            agent.model = model.filter(|m| !m.is_empty()).map(str::to_string);
                            action = Some(AddAgentAction::Create(Box::new(agent)));
                        }
                        if ui.button("Cancel").clicked() {
                            action = Some(AddAgentAction::Close);
                        }
                    });
                });
        },
    );

    if open_avatar_picker {
        state.avatar_picker = Some(ImagePickerState::new());
    }
    if let Some(imported) = image_picker::show_image_picker(
        ctx,
        egui::Id::new("add_agent_avatar_picker"),
        &mut state.avatar_picker,
    ) {
        state.agent.avatar_image = Some(imported);
    }

    if !open && action.is_none() {
        state.avatar_picker = None;
        action = Some(AddAgentAction::Close);
    }
    action
}

// --- Connect Labs Dialog ---

#[derive(Debug, Clone)]
pub struct ConnectLabsDialogState {
    pub from_lab_id: Option<Uuid>,
    pub to_lab_id: Option<Uuid>,
    pub label: String,
    pub share_workspace_dir: bool,
}

impl ConnectLabsDialogState {
    /// Defaults to the first two Standard Labs; the Command Lab is never linked.
    pub fn new(labs: &[Lab]) -> Self {
        let mut standard = labs.iter().filter(|l| !l.is_command());
        Self {
            from_lab_id: standard.next().map(|l| l.id),
            to_lab_id: standard.next().map(|l| l.id),
            label: String::new(),
            share_workspace_dir: true,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ConnectLabsAction {
    AddLink(LabLink),
    DeleteLink(Uuid),
    Close,
}

pub fn show_connect_labs_dialog(
    ctx: &egui::Context,
    state: &mut ConnectLabsDialogState,
    labs: &[Lab],
    agents: &[AgentConfig],
    links: &[LabLink],
    workflows: &[Workflow],
) -> Option<ConnectLabsAction> {
    let mut action = None;
    let mut open = true;
    let pal = theme::palette();

    let conn_win_id = egui::Id::new("connect_labs_dialog");
    crate::ui::window_resize::show_resizable_window(
        ctx,
        conn_win_id,
        "Connected Labs & Conduits",
        &mut open,
        false,
        [480.0, 360.0],
        [360.0, 260.0],
        |ui| {
            if labs.iter().filter(|l| !l.is_command()).count() < 2 {
                ui.label(
                    RichText::new("Create at least 2 Labs to connect workspaces together.")
                        .color(pal.text_muted),
                );
            } else {
                ui.label(
                    RichText::new("CREATE NEW CONNECTION")
                        .size(11.0)
                        .strong()
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);
                egui::Grid::new("connect_labs_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("From Lab:");
                        let from_name = state
                            .from_lab_id
                            .and_then(|id| labs.iter().find(|l| l.id == id))
                            .map(|l| l.name.clone())
                            .unwrap_or_else(|| "Select Lab".to_string());
                        egui::ComboBox::from_id_salt("link_from_lab")
                            .selected_text(from_name)
                            .show_ui(ui, |ui| {
                                for l in labs.iter().filter(|l| !l.is_command()) {
                                    ui.selectable_value(
                                        &mut state.from_lab_id,
                                        Some(l.id),
                                        &l.name,
                                    );
                                }
                            });
                        ui.end_row();

                        ui.label("To Lab:");
                        let to_name = state
                            .to_lab_id
                            .and_then(|id| labs.iter().find(|l| l.id == id))
                            .map(|l| l.name.clone())
                            .unwrap_or_else(|| "Select Lab".to_string());
                        egui::ComboBox::from_id_salt("link_to_lab")
                            .selected_text(to_name)
                            .show_ui(ui, |ui| {
                                for l in labs.iter().filter(|l| !l.is_command()) {
                                    ui.selectable_value(&mut state.to_lab_id, Some(l.id), &l.name);
                                }
                            });
                        ui.end_row();

                        ui.label("Connection Label:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.label)
                                .hint_text("e.g. API Contract / Shared Types"),
                        );
                        ui.end_row();
                    });

                ui.checkbox(
                    &mut state.share_workspace_dir,
                    "Mount target Lab's workspace directory into source Lab (--add-dir)",
                );

                let can_create = matches!(
                    (state.from_lab_id, state.to_lab_id),
                    (Some(a), Some(b)) if a != b
                );
                if ui
                    .add_enabled(can_create, egui::Button::new("Connect Labs"))
                    .clicked()
                {
                    if let (Some(a), Some(b)) = (state.from_lab_id, state.to_lab_id) {
                        let kind = if state.share_workspace_dir {
                            LinkKind::SharedFolder
                        } else {
                            LinkKind::Manual
                        };
                        let link = LabLink::new(
                            a,
                            b,
                            kind,
                            state.label.trim().to_string(),
                            state.share_workspace_dir,
                        );
                        state.label.clear();
                        action = Some(ConnectLabsAction::AddLink(link));
                    }
                }
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(
                RichText::new("ACTIVE CONNECTIONS (MANUAL + AUTO-DETECTED)")
                    .size(11.0)
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(4.0);

            // Overseer conduits are derived and cannot be managed here.
            let conduits: Vec<_> = derive_effective_conduits(labs, agents, links, workflows)
                .into_iter()
                .filter(|c| c.kind != LinkKind::Overseer)
                .collect();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if conduits.is_empty() {
                        ui.label(
                            RichText::new("No cross-Lab connections yet.").color(pal.text_muted),
                        );
                    }
                    for c in conduits {
                        let from_name = labs
                            .iter()
                            .find(|l| l.id == c.from_lab_id)
                            .map(|l| l.name.as_str())
                            .unwrap_or("?");
                        let to_name = labs
                            .iter()
                            .find(|l| l.id == c.to_lab_id)
                            .map(|l| l.name.as_str())
                            .unwrap_or("?");

                        ui.horizontal(|ui| {
                            theme::pill(ui, c.kind.label(), theme::link_color(c.kind));
                            ui.label(format!("{} -> {} ({})", from_name, to_name, c.label));
                            if let Some(id) = c.id {
                                if ui.small_button("Remove").clicked() {
                                    action = Some(ConnectLabsAction::DeleteLink(id));
                                }
                            } else {
                                ui.label(RichText::new("auto").size(10.0).color(pal.text_muted));
                            }
                        });
                    }
                });
        },
    );

    if !open && action.is_none() {
        action = Some(ConnectLabsAction::Close);
    }
    action
}

fn home_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"))
}
