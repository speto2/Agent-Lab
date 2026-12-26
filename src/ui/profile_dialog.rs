use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, RichText};

use crate::model::{
    AgentConfig, AgyCapabilityCatalog, CapabilityCatalog, CapabilityProfile, CapabilityState,
    Provider, Selection,
};
use crate::ui::theme;

const ITEM_LIST_HEIGHT: f32 = 150.0;

#[derive(Debug, Clone)]
pub struct ProfileDialogState {
    pub selected_id: Option<String>,
    pub editing: Option<CapabilityProfile>,
    pub is_new_draft: bool,
    pub confirm_delete: bool,
    pub error: Option<String>,
    pub active_provider: Provider,
    search: SectionSearch,
}

impl Default for ProfileDialogState {
    fn default() -> Self {
        Self {
            selected_id: None,
            editing: None,
            is_new_draft: false,
            confirm_delete: false,
            error: None,
            active_provider: Provider::Claude,
            search: SectionSearch::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct SectionSearch {
    skills: String,
    plugins: String,
    subagents: String,
    mcp_servers: String,
}

impl ProfileDialogState {
    pub fn start_new(&mut self, catalog: &CapabilityCatalog) {
        self.edit(CapabilityProfile::new_lean("", catalog), true);
    }

    fn edit(&mut self, draft: CapabilityProfile, is_new: bool) {
        let active_provider = self.active_provider;
        *self = Self {
            selected_id: Some(draft.id.clone()),
            editing: Some(draft),
            is_new_draft: is_new,
            active_provider,
            ..Self::default()
        };
    }
}

#[derive(Debug, Clone)]
pub enum ProfileDialogAction {
    SaveProfile(Box<CapabilityProfile>),
    DeleteProfile(String),
    Close,
}

pub fn show_profile_picker(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    provider: Provider,
    profile_id: &mut Option<String>,
    profiles: &[CapabilityProfile],
) -> bool {
    let assigned = profile_id.as_deref();
    let selected = profiles.iter().find(|p| assigned == Some(p.id.as_str()));
    let selected_text = match (assigned, selected) {
        (None, _) => "Full".to_string(),
        (Some(_), None) => "Full (profile not found)".to_string(),
        (Some(_), Some(profile)) => profile_label(profile),
    };
    let unreadable = selected.is_some_and(|p| p.unreadable);
    let mut open_manager = false;
    let picker = |ui: &mut egui::Ui| {
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(selected_text)
            .width(180.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(profile_id, None, "Full")
                    .on_hover_text("Loads every skill, plugin, sub-agent and MCP server");
                if !profiles.is_empty() {
                    ui.separator();
                }
                for profile in profiles {
                    ui.selectable_value(
                        profile_id,
                        Some(profile.id.clone()),
                        profile_label(profile),
                    );
                }
            });
        open_manager = ui
            .small_button("Manage")
            .on_hover_text("Create or change capability profiles")
            .clicked();
        if provider == Provider::Agy {
            ui.label(
                RichText::new("Checked with agy 1.6.4")
                    .size(11.0)
                    .color(theme::palette().text_muted),
            );
        }
    };
    ui.vertical(|ui| {
        ui.horizontal(picker);
        if unreadable {
            ui.label(
                RichText::new("This profile cannot be read: the agent loads everything.")
                    .size(11.0)
                    .color(theme::palette().color_warn),
            );
        }
    });
    open_manager
}

fn profile_label(profile: &CapabilityProfile) -> String {
    if profile.unreadable {
        format!("{} (unreadable)", profile.name)
    } else {
        profile.name.clone()
    }
}

pub fn show_profile_dialog(
    ctx: &egui::Context,
    state: &mut ProfileDialogState,
    capabilities: &CapabilityState,
    agents: &[AgentConfig],
) -> Option<ProfileDialogAction> {
    let mut action = None;
    let mut open = true;

    egui::Window::new("Capability Profiles")
        .id(egui::Id::new("capability_profile_dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([720.0, 640.0])
        .min_size([560.0, 420.0])
        .show(ctx, |ui| {
            if state.editing.is_none() {
                if let Some(first) = capabilities.profiles.first() {
                    state.edit(first.clone(), false);
                }
            }
            let problems = capabilities.load_problems.iter();
            for problem in problems.chain(&capabilities.save_problem) {
                ui.label(RichText::new(problem).color(theme::palette().color_warn));
            }
            let available_h = (ui.available_height() - 6.0).max(320.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(180.0, available_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| show_profile_list(ui, state, capabilities, agents),
                );
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_max_height(available_h);
                    action = show_profile_editor(ui, state, capabilities, agents);
                });
            });
        });

    if !open && action.is_none() {
        action = Some(ProfileDialogAction::Close);
    }
    action
}

fn show_profile_list(
    ui: &mut egui::Ui,
    state: &mut ProfileDialogState,
    capabilities: &CapabilityState,
    agents: &[AgentConfig],
) {
    if ui.button(RichText::new("+ New profile").strong()).clicked() {
        state.start_new(&capabilities.catalog);
    }
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .id_salt("profile_list_scroll")
        .show(ui, |ui| {
            for profile in &capabilities.profiles {
                let label = match count_usage(agents, &profile.id) {
                    0 => profile_label(profile),
                    used => format!("{} ({used})", profile_label(profile)),
                };
                let selected = state.selected_id.as_deref() == Some(profile.id.as_str());
                if ui.selectable_label(selected, label).clicked() {
                    state.edit(profile.clone(), false);
                }
            }
        });
}

fn show_profile_editor(
    ui: &mut egui::Ui,
    state: &mut ProfileDialogState,
    capabilities: &CapabilityState,
    agents: &[AgentConfig],
) -> Option<ProfileDialogAction> {
    let pal = theme::palette();
    let Some(draft) = state.editing.as_mut() else {
        ui.label(
            RichText::new(
                "A profile decides which skills, plugins, sub-agents and MCP servers an \
                 agent loads, separately for Claude Code and Antigravity (agy). Rules, \
                 CLAUDE.md, AGENTS.md, GEMINI.md, memory and hooks in settings files \
                 always load.",
            )
            .color(pal.text_muted),
        );
        return None;
    };

    ui.horizontal(|ui| {
        ui.label("Name:");
        ui.add(
            egui::TextEdit::singleline(&mut draft.name)
                .desired_width(f32::INFINITY)
                .hint_text("e.g. Lean engineer"),
        );
    });
    show_unreadable_warning(ui, draft, capabilities);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.active_provider, Provider::Claude, "Claude Code");
        ui.selectable_value(
            &mut state.active_provider,
            Provider::Agy,
            "Antigravity (agy)",
        );
        if state.active_provider == Provider::Agy {
            ui.label(
                RichText::new("Checked with agy 1.6.4")
                    .size(11.0)
                    .color(pal.text_muted),
            );
        }
    });
    ui.add_space(4.0);

    let footer_h = 74.0;
    egui::ScrollArea::vertical()
        .id_salt(("profile_editor_scroll", &draft.id, state.active_provider))
        .max_height((ui.available_height() - footer_h).max(200.0))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_enabled_ui(!draft.unreadable, |ui| match state.active_provider {
                Provider::Claude => {
                    show_sections(ui, draft, &mut state.search, &capabilities.catalog);
                }
                Provider::Agy => {
                    show_agy_sections(ui, draft, &mut state.search, &capabilities.agy_catalog);
                }
            });
        });

    ui.add_space(6.0);
    if let Some(ref err) = state.error {
        ui.label(RichText::new(err).color(pal.color_error));
    }
    show_editor_buttons(ui, state, capabilities, agents)
}

fn show_unreadable_warning(
    ui: &mut egui::Ui,
    draft: &mut CapabilityProfile,
    capabilities: &CapabilityState,
) {
    let warn = theme::palette().color_warn;
    if draft.unreadable {
        let text = "The stored data of this profile cannot be read, so its agents load \
                    everything. The data is kept until you replace it.";
        ui.label(RichText::new(text).color(warn));
        if ui.button("Replace stored data").clicked() {
            draft.unreadable = false;
        }
    } else if capabilities
        .profile(&draft.id)
        .is_some_and(|p| p.unreadable)
    {
        let text = "Save replaces the stored data of this profile. Cancel keeps it.";
        ui.label(RichText::new(text).color(warn));
    }
}

fn show_editor_buttons(
    ui: &mut egui::Ui,
    state: &mut ProfileDialogState,
    capabilities: &CapabilityState,
    agents: &[AgentConfig],
) -> Option<ProfileDialogAction> {
    let draft = state.editing.clone()?;
    let mut action = None;

    if state.confirm_delete {
        let used = count_usage(agents, &draft.id);
        ui.horizontal_wrapped(|ui| {
            ui.label(match used {
                0 => "No agent uses this profile.".to_string(),
                1 => "1 agent uses this profile and goes back to Full.".to_string(),
                n => format!("{n} agents use this profile and go back to Full."),
            });
            let delete = RichText::new("Delete profile").color(theme::palette().color_error);
            if ui.button(delete).clicked() {
                action = Some(ProfileDialogAction::DeleteProfile(draft.id.clone()));
            }
            if ui.button("Keep").clicked() {
                state.confirm_delete = false;
            }
        });
        return action;
    }

    ui.horizontal(|ui| {
        let writable = !draft.unreadable;
        let save = egui::Button::new(RichText::new("Save").strong());
        if ui.add_enabled(writable, save).clicked() {
            match validated(&draft, &capabilities.profiles) {
                Ok(profile) => {
                    state.edit(profile.clone(), false);
                    action = Some(ProfileDialogAction::SaveProfile(Box::new(profile)));
                }
                Err(e) => state.error = Some(e),
            }
        }
        let saved = capabilities.profile(&draft.id);
        if ui.button("Cancel").clicked() {
            match saved {
                Some(profile) => state.edit(profile.clone(), false),
                None => *state = ProfileDialogState::default(),
            }
        }
        if state.is_new_draft {
            return;
        }
        let duplicate = egui::Button::new("Duplicate");
        if ui.add_enabled(writable, duplicate).clicked() {
            let fresh = CapabilityProfile::new(format!("{} (copy)", draft.name));
            let copy = CapabilityProfile {
                id: fresh.id,
                name: fresh.name,
                created_at: fresh.created_at,
                ..draft.clone()
            };
            state.edit(copy, true);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let delete = RichText::new("Delete").color(theme::palette().color_error);
            if ui.button(delete).clicked() {
                state.confirm_delete = true;
            }
        });
    });
    action
}

fn validated(
    draft: &CapabilityProfile,
    profiles: &[CapabilityProfile],
) -> Result<CapabilityProfile, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err("Name cannot be empty.".to_string());
    }
    if profiles
        .iter()
        .any(|p| p.id != draft.id && p.name.eq_ignore_ascii_case(name))
    {
        return Err(format!("A profile named \"{name}\" already exists."));
    }
    Ok(CapabilityProfile {
        name: name.to_string(),
        ..draft.clone()
    })
}

fn show_sections(
    ui: &mut egui::Ui,
    draft: &mut CapabilityProfile,
    search: &mut SectionSearch,
    catalog: &CapabilityCatalog,
) {
    let own_skills: BTreeSet<String> = catalog
        .skills
        .iter()
        .filter(|name| catalog.plugin_of_skill(name).is_none())
        .cloned()
        .collect();
    let rules = &catalog.rule_referenced;
    Section {
        title: "Skills",
        note: "A skill that is left out still runs when you type its /name.",
        known: &own_skills,
        rules,
        plugins_of: None,
    }
    .show(ui, &mut draft.skills, &mut search.skills);
    Section {
        title: "Sub-agents",
        note: "",
        known: &catalog.subagents,
        rules,
        plugins_of: None,
    }
    .show(ui, &mut draft.subagents, &mut search.subagents);
    Section {
        title: "MCP servers",
        note: "Browser Access controls the labbrowser server, not the profile.",
        known: &catalog.mcp_servers,
        rules,
        plugins_of: None,
    }
    .show(ui, &mut draft.mcp_servers, &mut search.mcp_servers);
    Section {
        title: "Plugins",
        note: "A plugin is left out as a whole, with its skills and its hooks. \
               That includes safety hooks.",
        known: &catalog.plugins,
        rules,
        plugins_of: Some(catalog),
    }
    .show(ui, &mut draft.plugins, &mut search.plugins);
}

fn show_agy_sections(
    ui: &mut egui::Ui,
    draft: &mut CapabilityProfile,
    search: &mut SectionSearch,
    catalog: &AgyCapabilityCatalog,
) {
    let pal = theme::palette();
    let empty_rules = BTreeSet::new();
    let standalone_skills = catalog.standalone_skills();
    Section {
        title: "Skills",
        note: "A skill that is left out does not run, not even when you type its /name.",
        known: &standalone_skills,
        rules: &empty_rules,
        plugins_of: None,
    }
    .show(ui, &mut draft.agy.skills, &mut search.skills);

    ui.push_id("agy_subagents", |ui| {
        ui.label(RichText::new("Sub-agents").strong());
        ui.label(
            RichText::new("Not limited for agy agents.")
                .size(11.0)
                .color(pal.text_muted),
        );
    });
    ui.add_space(6.0);
    ui.separator();

    show_agy_mcp_section(
        ui,
        &mut draft.agy.mcp_servers,
        &mut search.mcp_servers,
        catalog,
    );
    show_agy_plugins_section(ui, &mut draft.agy.plugins, &mut search.plugins, catalog);
}

fn show_agy_mcp_section(
    ui: &mut egui::Ui,
    selection: &mut Selection,
    search: &mut String,
    catalog: &AgyCapabilityCatalog,
) {
    let pal = theme::palette();
    let all_mcps: BTreeMap<String, Option<String>> = catalog.all_mcp_servers();
    let known: BTreeSet<String> = all_mcps.keys().cloned().collect();
    let has_plugin_mcps = all_mcps.values().any(Option::is_some);
    let note = if has_plugin_mcps {
        "Blocks calls. Does not save tokens. To save tokens, leave out the whole plugin. \
         Browser Access controls the labbrowser server, not the profile."
    } else {
        "Blocks calls. Does not save tokens. Browser Access controls the labbrowser server, \
         not the profile."
    };
    ui.push_id("agy_mcp_servers", |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("MCP servers").strong());
            let all = matches!(selection, Selection::All);
            if ui.radio(all, "All").clicked() {
                *selection = Selection::All;
            }
            if ui.radio(!all, "Only selected").clicked() && all {
                *selection = Selection::Only(known.clone());
            }
            if let Selection::Only(names) = selection {
                let ticked = known.intersection(names).count();
                ui.label(
                    RichText::new(format!("{ticked} of {}", known.len())).color(pal.text_muted),
                );
            }
        });
        ui.label(RichText::new(note).size(11.0).color(pal.text_muted));
        if let Selection::Only(names) = selection {
            let query = search.trim().to_lowercase();
            let rows: Vec<String> = known
                .union(names)
                .filter(|name| name.to_lowercase().contains(&query))
                .cloned()
                .collect();
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(search)
                        .desired_width(180.0)
                        .hint_text("Search"),
                );
                if ui.small_button("Select all").clicked() {
                    names.extend(rows.iter().cloned());
                }
                if ui.small_button("Clear").clicked() {
                    names.retain(|name| !rows.contains(name));
                }
            });
            if rows.is_empty() {
                let text = if known.is_empty() {
                    "Nothing discovered yet. Names appear after a scan."
                } else {
                    "No match."
                };
                ui.label(RichText::new(text).color(pal.text_muted));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("agy_mcp_items")
                    .max_height(ITEM_LIST_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for name in &rows {
                            let label = match all_mcps.get(name) {
                                Some(Some(plugin)) => format!("{name} (plugin: {plugin})"),
                                Some(None) => name.clone(),
                                None => format!("{name} (not found)"),
                            };
                            let mut ticked = names.contains(name);
                            if ui.checkbox(&mut ticked, label).changed() {
                                if ticked {
                                    names.insert(name.clone());
                                } else {
                                    names.remove(name);
                                }
                            }
                        }
                    });
            }
        }
    });
    ui.add_space(6.0);
    ui.separator();
}

fn show_agy_plugins_section(
    ui: &mut egui::Ui,
    selection: &mut Selection,
    search: &mut String,
    catalog: &AgyCapabilityCatalog,
) {
    let pal = theme::palette();
    let known: BTreeSet<String> = catalog.plugins.keys().cloned().collect();
    ui.push_id("agy_plugins", |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Plugins").strong());
            let all = matches!(selection, Selection::All);
            if ui.radio(all, "All").clicked() {
                *selection = Selection::All;
            }
            if ui.radio(!all, "Only selected").clicked() && all {
                *selection = Selection::Only(known.clone());
            }
            if let Selection::Only(names) = selection {
                let ticked = known.intersection(names).count();
                ui.label(
                    RichText::new(format!("{ticked} of {}", known.len())).color(pal.text_muted),
                );
            }
        });
        ui.label(
            RichText::new(
                "Left out as a whole, with its skills, hooks and rules. That includes safety hooks.",
            )
            .size(11.0)
            .color(pal.text_muted),
        );
        if let Selection::Only(names) = selection {
            let dropped_with_hooks_or_rules: Vec<&str> = catalog
                .plugins
                .iter()
                .filter(|(name, info)| info.has_hooks_or_rules() && !names.contains(*name))
                .map(|(name, _)| name.as_str())
                .collect();
            if !dropped_with_hooks_or_rules.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "Unticking plugins with hooks or rules stops them too: {}",
                        dropped_with_hooks_or_rules.join(", ")
                    ))
                    .size(11.0)
                    .color(pal.color_warn),
                );
            }
            let query = search.trim().to_lowercase();
            let rows: Vec<String> = known
                .union(names)
                .filter(|name| name.to_lowercase().contains(&query))
                .cloned()
                .collect();
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(search)
                        .desired_width(180.0)
                        .hint_text("Search"),
                );
                if ui.small_button("Select all").clicked() {
                    names.extend(rows.iter().cloned());
                }
                if ui.small_button("Clear").clicked() {
                    names.retain(|name| !rows.contains(name));
                }
            });
            if rows.is_empty() {
                let text = if known.is_empty() {
                    "Nothing discovered yet. Names appear after a scan."
                } else {
                    "No match."
                };
                ui.label(RichText::new(text).color(pal.text_muted));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("agy_plugin_items")
                    .max_height(ITEM_LIST_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for name in &rows {
                            let label = match catalog.plugins.get(name) {
                                Some(info) if !info.hooks.is_empty() && !info.rules.is_empty() => {
                                    format!("{name} (hooks, rules)")
                                }
                                Some(info) if !info.hooks.is_empty() => {
                                    format!("{name} (hooks)")
                                }
                                Some(info) if !info.rules.is_empty() => {
                                    format!("{name} (rules)")
                                }
                                Some(_) => name.clone(),
                                None => format!("{name} (not found)"),
                            };
                            let mut ticked = names.contains(name);
                            if ui.checkbox(&mut ticked, label).changed() {
                                if ticked {
                                    names.insert(name.clone());
                                } else {
                                    names.remove(name);
                                }
                            }
                            if let Some(info) = catalog.plugins.get(name) {
                                show_agy_plugin_details(ui, name, info);
                            }
                        }
                    });
            }
        }
    });
    ui.add_space(6.0);
    ui.separator();
}

fn show_agy_plugin_details(ui: &mut egui::Ui, plugin: &str, info: &crate::model::AgyPluginInfo) {
    let mut parts = Vec::new();
    if !info.skills.is_empty() {
        let items: Vec<&str> = info.skills.iter().map(String::as_str).collect();
        parts.push(format!("Skills: {}", items.join(", ")));
    }
    if !info.mcp_servers.is_empty() {
        let items: Vec<&str> = info.mcp_servers.iter().map(String::as_str).collect();
        parts.push(format!("MCP: {}", items.join(", ")));
    }
    if !info.hooks.is_empty() {
        let items: Vec<&str> = info.hooks.iter().map(String::as_str).collect();
        parts.push(format!("Hooks: {}", items.join(", ")));
    }
    if !info.rules.is_empty() {
        let items: Vec<&str> = info.rules.iter().map(String::as_str).collect();
        parts.push(format!("Rules: {}", items.join(", ")));
    }
    if parts.is_empty() {
        return;
    }
    ui.indent(plugin, |ui| {
        ui.label(
            RichText::new(parts.join(" · "))
                .size(11.0)
                .color(theme::palette().text_muted),
        );
    });
}

struct Section<'a> {
    title: &'a str,
    note: &'a str,
    known: &'a BTreeSet<String>,
    rules: &'a BTreeSet<String>,
    plugins_of: Option<&'a CapabilityCatalog>,
}

impl Section<'_> {
    fn show(&self, ui: &mut egui::Ui, selection: &mut Selection, search: &mut String) {
        let pal = theme::palette();
        ui.push_id(self.title, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.title).strong());
                let all = matches!(selection, Selection::All);
                if ui.radio(all, "All").clicked() {
                    *selection = Selection::All;
                }
                if ui.radio(!all, "Only selected").clicked() && all {
                    *selection = Selection::Only(self.known.clone());
                }
                if let Selection::Only(names) = selection {
                    let ticked = self.known.intersection(names).count();
                    ui.label(
                        RichText::new(format!("{ticked} of {}", self.known.len()))
                            .color(pal.text_muted),
                    );
                }
            });
            if !self.note.is_empty() {
                ui.label(RichText::new(self.note).size(11.0).color(pal.text_muted));
            }
            if let Selection::Only(names) = selection {
                self.show_items(ui, names, search);
            }
        });
        ui.add_space(6.0);
        ui.separator();
    }

    fn show_items(&self, ui: &mut egui::Ui, names: &mut BTreeSet<String>, search: &mut String) {
        let query = search.trim().to_lowercase();
        let rows: Vec<String> = self
            .known
            .union(names)
            .filter(|name| name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(search)
                    .desired_width(180.0)
                    .hint_text("Search"),
            );
            if ui
                .small_button("Select all")
                .on_hover_text("Ticks every item in the list below")
                .clicked()
            {
                names.extend(rows.iter().cloned());
            }
            if ui
                .small_button("Clear")
                .on_hover_text("Unticks every item in the list below")
                .clicked()
            {
                names.retain(|name| !rows.contains(name));
            }
        });
        if rows.is_empty() {
            let text = if self.known.is_empty() {
                "Nothing discovered yet. Names appear after a scan or a Claude turn."
            } else {
                "No match."
            };
            ui.label(RichText::new(text).color(theme::palette().text_muted));
            return;
        }
        let list = egui::ScrollArea::vertical()
            .id_salt("items")
            .max_height(ITEM_LIST_HEIGHT)
            .auto_shrink([false, true]);
        match self.plugins_of {
            Some(catalog) => {
                list.show(ui, |ui| {
                    for name in &rows {
                        self.show_row(ui, name, names);
                        show_plugin_skills(ui, catalog, name);
                    }
                });
            }
            None => {
                let row_h = ui.spacing().interact_size.y;
                list.show_rows(ui, row_h, rows.len(), |ui, range| {
                    for name in &rows[range] {
                        self.show_row(ui, name, names);
                    }
                });
            }
        }
    }

    fn show_row(&self, ui: &mut egui::Ui, name: &str, names: &mut BTreeSet<String>) {
        let label = if self.rules.contains(name) {
            format!("{name} (used by your rules)")
        } else if !self.known.contains(name) {
            format!("{name} (not found)")
        } else {
            name.to_string()
        };
        let mut ticked = names.contains(name);
        if ui.checkbox(&mut ticked, label).changed() {
            if ticked {
                names.insert(name.to_string());
            } else {
                names.remove(name);
            }
        }
    }
}

fn show_plugin_skills(ui: &mut egui::Ui, catalog: &CapabilityCatalog, plugin: &str) {
    let skills: Vec<&str> = catalog
        .skills
        .iter()
        .filter(|skill| catalog.plugin_of_skill(skill) == Some(plugin))
        .map(String::as_str)
        .collect();
    if skills.is_empty() {
        return;
    }
    ui.indent(plugin, |ui| {
        ui.label(
            RichText::new(format!("Skills: {}", skills.join(", ")))
                .size(11.0)
                .color(theme::palette().text_muted),
        );
    });
}

fn count_usage(agents: &[AgentConfig], profile_id: &str) -> usize {
    agents
        .iter()
        .filter(|a| a.capability_profile_id.as_deref() == Some(profile_id))
        .count()
}
