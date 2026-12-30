use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use eframe::egui;
use uuid::Uuid;

use super::AgentLabApp;
use crate::db::DbError;
use crate::model::{AgentConfig, AgyCapabilityCatalog, CapabilityCatalog, CapabilityProfile};
use crate::runtime::RuntimeCommand;
use crate::ui::profile_dialog::{show_profile_dialog, ProfileDialogAction, ProfileDialogState};

impl AgentLabApp {
    pub(super) fn request_capability_scan(&self) {
        self.runtime.send(RuntimeCommand::ScanCapabilities {
            lab_roots: self.labs.iter().map(|l| l.root_path.clone()).collect(),
        });
    }

    pub(super) fn merge_capabilities(
        &mut self,
        found: &CapabilityCatalog,
        agy_found: &AgyCapabilityCatalog,
        rule_mentions: Option<&BTreeSet<String>>,
    ) {
        let merged = self.capabilities.catalog.merged(found);
        let catalog = match rule_mentions {
            Some(mentions) => merged.with_rule_references(mentions),
            None => merged,
        };
        let agy_catalog = self.capabilities.agy_catalog.merged(agy_found);
        let claude_changed = catalog != self.capabilities.catalog;
        let agy_changed = agy_catalog != self.capabilities.agy_catalog;
        if !claude_changed && !agy_changed && self.capabilities.save_problem.is_none() {
            return;
        }
        let mut save_err = None;
        if claude_changed || self.capabilities.save_problem.is_some() {
            if let Err(e) = self.store.save_capability_catalog(&catalog) {
                tracing::error!("Failed to save capability catalog: {e}");
                save_err = Some(format!(
                    "The list of known items could not be saved. Agent Lab will try again: {e}"
                ));
            }
        }
        if agy_changed || (save_err.is_none() && self.capabilities.save_problem.is_some()) {
            if let Err(e) = self.store.save_agy_capability_catalog(&agy_catalog) {
                tracing::error!("Failed to save agy capability catalog: {e}");
                save_err = Some(format!(
                    "The list of known agy items could not be saved. Agent Lab will try again: {e}"
                ));
            }
        }
        let state = Arc::make_mut(&mut self.capabilities);
        state.catalog = catalog;
        state.agy_catalog = agy_catalog;
        state.save_problem = save_err;
    }

    pub(super) fn open_profile_manager(&mut self) {
        self.request_capability_scan();
        self.profile_dialog.get_or_insert_default();
    }

    pub(super) fn show_profile_manager(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.profile_dialog.take() else {
            return;
        };
        match show_profile_dialog(ctx, &mut dialog, &self.capabilities, &self.agents) {
            Some(ProfileDialogAction::SaveProfile(profile)) => {
                let profile = *profile;
                let id = profile.id.clone();
                if let Err(e) = self.save_profile(profile) {
                    tracing::error!("Failed to save capability profile: {e}");
                    dialog.is_new_draft = self.capabilities.profile(&id).is_none();
                    dialog.error = Some(format!("Failed to save the profile: {e}"));
                }
            }
            Some(ProfileDialogAction::DeleteProfile(id)) => match self.delete_profile(&id) {
                Ok(()) => dialog = ProfileDialogState::default(),
                Err(e) => {
                    tracing::error!("Failed to delete capability profile: {e}");
                    dialog.confirm_delete = false;
                    dialog.error = Some(format!("Failed to delete the profile: {e}"));
                }
            },
            Some(ProfileDialogAction::Close) => return,
            None => {}
        }
        self.profile_dialog = Some(dialog);
    }

    pub(super) fn save_profile(&mut self, profile: CapabilityProfile) -> Result<(), DbError> {
        self.store.upsert_capability_profile(&profile)?;
        let profiles = &mut Arc::make_mut(&mut self.capabilities).profiles;
        profiles.retain(|p| p.id != profile.id);
        profiles.push(profile);
        profiles.sort_by_key(|p| p.name.to_lowercase());
        Ok(())
    }

    pub(super) fn delete_profile(&mut self, id: &str) -> Result<(), DbError> {
        self.store.delete_capability_profile(id)?;
        Arc::make_mut(&mut self.capabilities)
            .profiles
            .retain(|p| p.id != id);
        let cleared_agents: Vec<Uuid> = self
            .agents
            .iter()
            .filter(|a| a.capability_profile_id.as_deref() == Some(id))
            .map(|a| a.id)
            .collect();
        let drafts = self
            .agent_window_states
            .values_mut()
            .flat_map(|w| [w.config_draft.as_mut(), w.config_baseline.as_mut()])
            .flatten();
        let new_agent = self.add_agent_dialog.as_mut().map(|d| &mut d.agent);
        let configs = self.agents.iter_mut().chain(drafts).chain(new_agent);
        for config in configs {
            clear_profile(config, id);
        }
        for agent_id in cleared_agents {
            self.maybe_cleanup_agy_profile_dir(agent_id);
        }
        Ok(())
    }

    pub(super) fn maybe_cleanup_agy_profile_dir(&self, agent_id: Uuid) {
        if self.terminal_live(agent_id) {
            return;
        }
        let needs_cleanup = self
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .is_none_or(|a| {
                a.provider != crate::model::Provider::Agy || a.capability_profile_id.is_none()
            });
        let wait_pid = self
            .terminals
            .get(&agent_id)
            .filter(|t| !t.child_exited())
            .map(|t| t.child_pid());
        if needs_cleanup {
            self.runtime
                .send(RuntimeCommand::CleanupAgyProfile { agent_id, wait_pid });
        }
    }

    pub(super) fn start_fresh_session(&mut self, agent_id: Uuid) {
        if self.turn_is_running(agent_id) || self.terminal_live(agent_id) {
            self.push_system_message(
                agent_id,
                "No fresh session: wait until the agent is idle and its terminal is closed."
                    .to_string(),
            );
            return;
        }
        if self.waits_for_approval(agent_id) {
            self.push_system_message(
                agent_id,
                "No fresh session: a request waits for your approval. \
                 Approve or dismiss it first."
                    .to_string(),
            );
            return;
        }
        self.close_terminal(agent_id);
        self.reset_session(agent_id);
        self.push_system_message(
            agent_id,
            "The next message starts a fresh session. The agent does not remember this chat."
                .to_string(),
        );
    }
}

fn clear_profile(config: &mut AgentConfig, id: &str) {
    if config.capability_profile_id.as_deref() == Some(id) {
        config.capability_profile_id = None;
    }
}

pub(super) fn visible_slash_commands<'a>(
    catalog: Option<&'a crate::runtime::slash::SlashCatalog>,
    capabilities: &crate::model::CapabilityState,
    agent: &AgentConfig,
) -> Cow<'a, [crate::runtime::slash::SlashCommandInfo]> {
    let Some(catalog) = catalog else {
        return Cow::Borrowed(&[]);
    };
    if agent.provider != crate::model::Provider::Agy {
        return Cow::Borrowed(catalog.commands.as_slice());
    }
    let Some(limits) = capabilities.limits_for(agent) else {
        return Cow::Borrowed(catalog.commands.as_slice());
    };
    if limits.skills.is_empty() && limits.plugins.is_empty() {
        return Cow::Borrowed(catalog.commands.as_slice());
    }
    Cow::Owned(
        catalog
            .commands
            .iter()
            .filter(|cmd| {
                if !cmd.is_skill {
                    return true;
                }
                if limits.skills.contains(&cmd.name) {
                    return false;
                }
                if capabilities.agy_catalog.skills.contains(&cmd.name) {
                    return true;
                }
                let mut providers = capabilities
                    .agy_catalog
                    .plugins
                    .iter()
                    .filter(|(_, info)| info.skills.contains(&cmd.name))
                    .peekable();
                if providers.peek().is_none() {
                    return true;
                }
                providers.any(|(plugin, _)| !limits.plugins.contains(plugin))
            })
            .cloned()
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Store, CAPABILITY_CATALOG_KEY};
    use crate::model::{CapabilityLimits, DiscoveredMcp, Lab, McpStatus, Provider, Selection};
    use crate::runtime::terminal::{GridSize, TerminalSession};
    use crate::runtime::{RuntimeEvent, RuntimeHandle};
    use crate::ui::lab_dialog::AddAgentDialogState;
    use std::path::PathBuf;
    use tokio::sync::mpsc;

    type Events = mpsc::UnboundedSender<RuntimeEvent>;
    type Commands = mpsc::UnboundedReceiver<RuntimeCommand>;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn app_with(store: Store) -> (AgentLabApp, Events, Commands) {
        let (runtime, events, commands) = RuntimeHandle::for_test_with_commands();
        let app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/profiles-test"));
        (app, events, commands)
    }

    fn skills(names: &[&str]) -> CapabilityCatalog {
        CapabilityCatalog {
            skills: set(names),
            ..CapabilityCatalog::default()
        }
    }

    #[test]
    fn discovered_names_are_merged_and_saved_and_never_shrink() {
        let store = Store::open_in_memory().unwrap();
        let (mut app, events, _commands) = app_with(store.clone());
        for found in [skills(&["caveman", "pr"]), skills(&["caveman", "new"])] {
            events
                .send(RuntimeEvent::CapabilitiesDiscovered {
                    found,
                    agy_found: AgyCapabilityCatalog::default(),
                    rule_mentions: None,
                })
                .unwrap();
        }
        app.drain_runtime_events();
        let all = set(&["caveman", "new", "pr"]);
        assert_eq!(app.capabilities.catalog.skills, all);
        assert_eq!(store.load_capability_catalog().unwrap().skills, all);
    }

    #[test]
    fn the_catalog_is_saved_only_when_it_changed() {
        let store = Store::open_in_memory().unwrap();
        let (mut app, _events, _commands) = app_with(store.clone());
        app.merge_capabilities(
            &skills(&["caveman"]),
            &AgyCapabilityCatalog::default(),
            None,
        );
        store
            .set_setting(CAPABILITY_CATALOG_KEY, "untouched")
            .unwrap();
        app.merge_capabilities(
            &skills(&["caveman"]),
            &AgyCapabilityCatalog::default(),
            None,
        );
        assert_eq!(
            store.get_setting(CAPABILITY_CATALOG_KEY).unwrap().unwrap(),
            "untouched"
        );
    }

    #[test]
    fn a_scan_marks_the_items_that_the_rules_mention() {
        let (mut app, events, _commands) = app_with(Store::open_in_memory().unwrap());
        events
            .send(RuntimeEvent::CapabilitiesDiscovered {
                found: skills(&["caveman", "pr"]),
                agy_found: AgyCapabilityCatalog::default(),
                rule_mentions: Some(set(&["caveman", "git push"])),
            })
            .unwrap();
        events
            .send(RuntimeEvent::CapabilitiesDiscovered {
                found: skills(&["other"]),
                agy_found: AgyCapabilityCatalog::default(),
                rule_mentions: None,
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(app.capabilities.catalog.rule_referenced, set(&["caveman"]));
    }

    #[test]
    fn mcp_discovery_feeds_each_providers_catalog() {
        let (mut app, events, _commands) = app_with(Store::open_in_memory().unwrap());
        let mcp = |name: &str, provider, transport: &str| DiscoveredMcp {
            name: name.to_string(),
            provider,
            transport: transport.to_string(),
            status: McpStatus::Connected,
            endpoint: String::new(),
        };
        events
            .send(RuntimeEvent::DiscoveryUpdated {
                agy_quota: None,
                agy_models: Vec::new(),
                mcps: vec![
                    mcp("claude.ai Gmail", Provider::Claude, "stdio"),
                    mcp("agy-only", Provider::Agy, "stdio"),
                    mcp("agy-fast_fast", Provider::Agy, "plugin"),
                ],
                claude_stats: None,
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(
            app.capabilities.catalog.mcp_servers,
            set(&["claude.ai Gmail"])
        );
        assert_eq!(app.capabilities.agy_catalog.mcp_servers, set(&["agy-only"]));
    }

    fn limits_of_a_chat_turn(provider: Provider) -> Option<CapabilityLimits> {
        let store = Store::open_in_memory().unwrap();
        store
            .save_capability_catalog(&skills(&["caveman", "vue-review"]))
            .unwrap();
        store
            .save_agy_capability_catalog(&AgyCapabilityCatalog {
                skills: set(&["keep-agy", "drop-agy"]),
                ..AgyCapabilityCatalog::default()
            })
            .unwrap();
        let lean = CapabilityProfile {
            skills: Selection::Only(set(&["caveman"])),
            agy: crate::model::AgySelections {
                skills: Selection::Only(set(&["keep-agy"])),
                ..crate::model::AgySelections::default()
            },
            ..CapabilityProfile::new("Lean")
        };
        store.upsert_capability_profile(&lean).unwrap();
        let lab = Lab::new("Lab", PathBuf::from("/tmp/caps-lab"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", provider);
        agent.capability_profile_id = Some(lean.id);
        store.upsert_agent(&agent).unwrap();

        let (mut app, _events, mut commands) = app_with(store);
        app.send_prompt_to_agent(agent.id, "go".to_string());
        while let Ok(command) = commands.try_recv() {
            if let RuntimeCommand::SendPrompt { req } = command {
                return req.capability_limits;
            }
        }
        panic!("no turn was sent");
    }

    #[test]
    fn a_chat_turn_carries_the_limits_of_the_agents_profile() {
        let limits = limits_of_a_chat_turn(Provider::Claude).expect("limits");
        assert_eq!(limits.skills, set(&["vue-review"]));
        let agy_limits = limits_of_a_chat_turn(Provider::Agy).expect("agy limits");
        assert_eq!(agy_limits.skills, set(&["drop-agy"]));
    }

    #[test]
    fn saving_the_config_keeps_the_live_profile_unless_the_user_changed_it() {
        use crate::app::merge_saved_agent;

        let baseline = AgentConfig::new(uuid::Uuid::new_v4(), "A", "Eng", Provider::Claude);
        let with = |profile: Option<&str>, name: &str| AgentConfig {
            name: name.to_string(),
            capability_profile_id: profile.map(str::to_string),
            ..baseline.clone()
        };
        let live = with(Some("profile:live"), "A");

        let renamed = merge_saved_agent(&live, with(None, "B"), Some(&baseline), &[]);
        assert_eq!(renamed.name, "B");
        assert_eq!(renamed.capability_profile_id, live.capability_profile_id);

        let picked = merge_saved_agent(&live, with(Some("profile:new"), "A"), Some(&baseline), &[]);
        assert_eq!(picked.capability_profile_id.as_deref(), Some("profile:new"));

        let cleared = merge_saved_agent(&live, with(None, "A"), Some(&live), &[]);
        assert_eq!(cleared.capability_profile_id, None);
    }

    fn app_with_a_profile() -> (AgentLabApp, Commands, CapabilityProfile, AgentConfig) {
        let store = Store::open_in_memory().unwrap();
        let profile = CapabilityProfile::new("Lean");
        store.upsert_capability_profile(&profile).unwrap();
        let lab = Lab::new("Lab", PathBuf::from("/tmp/caps-lab"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Claude);
        agent.capability_profile_id = Some(profile.id.clone());
        agent.session_id = Some("sess-1".to_string());
        store.upsert_agent(&agent).unwrap();
        let (app, _events, commands) = app_with(store);
        (app, commands, profile, agent)
    }

    #[test]
    fn deleting_a_profile_clears_it_everywhere() {
        let (mut app, _commands, profile, agent) = app_with_a_profile();
        let window = app.agent_window_states.entry(agent.id).or_default();
        window.config_draft = Some(agent.clone());
        window.config_baseline = Some(agent.clone());
        let mut add = AddAgentDialogState::new(agent.lab_id);
        add.agent.capability_profile_id = Some(profile.id.clone());
        app.add_agent_dialog = Some(add);

        app.delete_profile(&profile.id).unwrap();

        assert!(app.capabilities.profiles.is_empty());
        assert_eq!(app.agents[0].capability_profile_id, None);
        let window = &app.agent_window_states[&agent.id];
        for config in [&window.config_draft, &window.config_baseline] {
            assert_eq!(config.as_ref().unwrap().capability_profile_id, None);
        }
        let add = app.add_agent_dialog.as_ref().unwrap();
        assert_eq!(add.agent.capability_profile_id, None);
        let stored = app.store.load_all_agents().unwrap();
        assert_eq!(stored[0].capability_profile_id, None);
    }

    #[test]
    fn saving_a_profile_adds_it_or_updates_it_in_place() {
        let (mut app, _commands, mut profile, _agent) = app_with_a_profile();
        profile.name = "Zeta".to_string();
        app.save_profile(profile.clone()).unwrap();
        let other = CapabilityProfile::new("alpha");
        app.save_profile(other.clone()).unwrap();
        assert_eq!(app.capabilities.profiles, [other, profile]);
        assert_eq!(
            app.store.load_capability_profiles().unwrap(),
            app.capabilities.profiles
        );
    }

    #[test]
    fn a_fresh_session_keeps_the_chat_and_is_refused_while_a_turn_runs() {
        let (mut app, _commands, _profile, agent) = app_with_a_profile();
        app.send_prompt_to_agent(agent.id, "go".to_string());
        app.start_fresh_session(agent.id);
        assert_eq!(app.agents[0].session_id.as_deref(), Some("sess-1"));
        assert!(app.turn_is_running(agent.id));

        app.end_turn(agent.id);
        app.start_fresh_session(agent.id);
        assert_eq!(app.agents[0].session_id, None);
        assert_eq!(app.store.load_all_agents().unwrap()[0].session_id, None);
        assert!(app.messages[&agent.id].iter().any(|m| m.content == "go"));
    }

    #[test]
    fn a_fresh_session_is_refused_while_the_terminal_is_open() {
        let (mut app, _commands, _profile, agent) = app_with_a_profile();
        let terminal = TerminalSession::spawn(
            "sleep",
            &["30".into()],
            std::path::Path::new("/"),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        app.terminals.insert(agent.id, terminal);
        app.start_fresh_session(agent.id);
        assert_eq!(app.agents[0].session_id.as_deref(), Some("sess-1"));
        assert!(app.terminals.contains_key(&agent.id));
        let last = app.messages[&agent.id].last().unwrap();
        assert!(last.content.contains("No fresh session"));
    }

    #[test]
    fn a_catalog_that_cannot_be_saved_is_reported_and_saved_again_later() {
        let dir = std::env::temp_dir().join(format!("agent-lab-catalog-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("agent_lab.db");
        let store = Store::open(&db_path).unwrap();
        let (mut app, _events, _commands) = app_with(store.clone());
        let other = rusqlite::Connection::open(&db_path).unwrap();
        other
            .execute_batch(&format!(
                "CREATE TRIGGER full BEFORE INSERT ON app_settings
                 WHEN NEW.key = '{CAPABILITY_CATALOG_KEY}'
                 BEGIN SELECT RAISE(FAIL, 'disk full'); END;"
            ))
            .unwrap();

        app.merge_capabilities(
            &skills(&["caveman"]),
            &AgyCapabilityCatalog::default(),
            None,
        );
        assert_eq!(app.capabilities.catalog.skills, set(&["caveman"]));
        let problem = app.capabilities.save_problem.clone().expect("a problem");
        assert!(problem.contains("disk full"), "{problem}");

        other.execute_batch("DROP TRIGGER full;").unwrap();
        app.merge_capabilities(
            &skills(&["caveman"]),
            &AgyCapabilityCatalog::default(),
            None,
        );
        assert_eq!(app.capabilities.save_problem, None);
        let saved = store.load_capability_catalog().unwrap();
        assert_eq!(saved.skills, set(&["caveman"]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_the_profile_manager_scans_again() {
        let (mut app, mut commands, _profile, _agent) = app_with_a_profile();
        while commands.try_recv().is_ok() {}
        app.open_profile_manager();
        assert!(app.profile_dialog.is_some());
        assert!(matches!(
            commands.try_recv(),
            Ok(RuntimeCommand::ScanCapabilities { .. })
        ));
    }

    #[test]
    fn startup_asks_for_a_capability_scan() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Lab", PathBuf::from("/tmp/caps-lab"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let (_app, _events, mut commands) = app_with(store);
        let mut scans = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let RuntimeCommand::ScanCapabilities { lab_roots } = command {
                scans.push(lab_roots);
            }
        }
        assert_eq!(scans, vec![vec![lab.root_path]]);
    }

    #[test]
    fn agy_slash_popup_hides_excluded_skills_and_plugin_skills() {
        use crate::model::{AgyPluginInfo, AgySelections};
        use crate::runtime::slash::{SlashCatalog, SlashCommandInfo};
        use std::collections::BTreeMap;

        let store = Store::open_in_memory().unwrap();
        let mut plugins = BTreeMap::new();
        plugins.insert(
            "ponytail".to_string(),
            AgyPluginInfo {
                skills: set(&["ponytail-review"]),
                ..AgyPluginInfo::default()
            },
        );
        store
            .save_agy_capability_catalog(&AgyCapabilityCatalog {
                skills: set(&["keep-skill", "drop-skill"]),
                plugins,
                mcp_servers: BTreeSet::new(),
            })
            .unwrap();
        let lean = CapabilityProfile {
            agy: AgySelections {
                skills: Selection::Only(set(&["keep-skill"])),
                excluded_plugins: set(&["ponytail"]),
                mcp_servers: Selection::All,
            },
            ..CapabilityProfile::new("Lean")
        };
        store.upsert_capability_profile(&lean).unwrap();
        let lab = Lab::new("Lab", PathBuf::from("/tmp/caps-lab"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        agent.capability_profile_id = Some(lean.id);
        store.upsert_agent(&agent).unwrap();

        let (mut app, _events, _commands) = app_with(store);
        app.slash_catalogs.insert(
            agent.id,
            SlashCatalog {
                commands: vec![
                    SlashCommandInfo::new("keep-skill", true),
                    SlashCommandInfo::new("drop-skill", true),
                    SlashCommandInfo::new("ponytail-review", true),
                    SlashCommandInfo::new("compact", false),
                ],
                from_cli: false,
            },
        );
        let visible: Vec<String> =
            visible_slash_commands(app.slash_catalogs.get(&agent.id), &app.capabilities, &agent)
                .iter()
                .map(|c| c.name.clone())
                .collect();
        assert_eq!(visible, vec!["keep-skill", "compact"]);
    }

    #[test]
    fn deleting_a_running_agent_requests_runtime_cleanup_and_does_not_delete_directly() {
        let dir = std::env::temp_dir().join(format!("agent-lab-cancel-del-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        store.upsert_agent(&agent).unwrap();

        let (runtime, events, mut commands) = RuntimeHandle::for_test_with_commands();
        let mut app = AgentLabApp::new(store, runtime, false, dir.join("overseer"));
        let profile_dir = app.agy_profile_root.join(agent.id.to_string());
        std::fs::create_dir_all(profile_dir.join(".agents")).unwrap();

        app.send_prompt_to_agent(agent.id, "go".to_string());
        assert!(app.turn_is_running(agent.id));
        while commands.try_recv().is_ok() {}
        app.forget_agent(agent.id);
        assert!(profile_dir.exists());

        let mut saw_cleanup = false;
        while let Ok(cmd) = commands.try_recv() {
            if matches!(
                cmd,
                RuntimeCommand::CleanupAgyProfile {
                    agent_id,
                    wait_pid: None
                } if agent_id == agent.id
            ) {
                saw_cleanup = true;
            }
        }
        assert!(saw_cleanup);

        events
            .send(RuntimeEvent::TurnFailed {
                agent_id: agent.id,
                turn_id: crate::runtime::TurnId::fresh(),
                error: "Turn cancelled by user".to_string(),
                cli_started: true,
            })
            .unwrap();
        app.drain_runtime_events();
        assert!(profile_dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_terminal_prepares_agy_profile_dir_and_warns_on_failure() {
        let dir = std::env::temp_dir().join(format!("agent-lab-term-prof-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut plugins = std::collections::BTreeMap::new();
        plugins.insert(
            "ponytail".to_string(),
            crate::model::AgyPluginInfo::default(),
        );
        store
            .save_agy_capability_catalog(&AgyCapabilityCatalog {
                plugins,
                ..AgyCapabilityCatalog::default()
            })
            .unwrap();
        let lean = CapabilityProfile {
            agy: crate::model::AgySelections {
                excluded_plugins: set(&["ponytail"]),
                ..crate::model::AgySelections::default()
            },
            ..CapabilityProfile::new("Lean")
        };
        store.upsert_capability_profile(&lean).unwrap();
        let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        agent.capability_profile_id = Some(lean.id);
        store.upsert_agent(&agent).unwrap();

        let (runtime, _events, _commands) = RuntimeHandle::for_test_with_commands();
        let mut app = AgentLabApp::new(store, runtime, false, dir.join("overseer"));

        let prepared = app.prepare_terminal(agent.id).expect("prepared terminal");
        let expected_dir = app.agy_profile_root.join(agent.id.to_string());
        assert_eq!(prepared.program, "agy");
        assert!(expected_dir.join(".agents/plugins.json").is_file());
        assert!(
            prepared
                .args
                .windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == expected_dir.as_os_str()),
            "{:?}",
            prepared.args
        );
        assert!(!app
            .messages
            .get(&agent.id)
            .into_iter()
            .flatten()
            .any(|m| m.content.contains("Could not write agy profile folder")));

        std::fs::remove_dir_all(&app.agy_profile_root).unwrap();
        std::fs::write(&app.agy_profile_root, "not a directory").unwrap();
        let fallback = app.prepare_terminal(agent.id).expect("prepared terminal");
        assert_eq!(fallback.program, "agy");
        assert!(!fallback.args.iter().any(|a| a == "--add-dir"));
        assert!(app.messages[&agent.id]
            .iter()
            .any(|m| m.content.contains("Could not write agy profile folder")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_agent_with_live_terminal_waits_for_terminal_pid_before_cleanup() {
        let dir = std::env::temp_dir().join(format!("agent-lab-live-term-del-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        store.upsert_agent(&agent).unwrap();

        let (runtime, _events, mut commands) = RuntimeHandle::for_test_with_commands();
        let mut app = AgentLabApp::new(store, runtime, false, dir.join("overseer"));
        let profile_dir = app.agy_profile_root.join(agent.id.to_string());
        std::fs::create_dir_all(profile_dir.join(".agents")).unwrap();

        let terminal = TerminalSession::spawn(
            "sleep",
            &["30".into()],
            std::path::Path::new("/"),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        let pid = terminal.child_pid();
        app.terminals.insert(agent.id, terminal);
        while commands.try_recv().is_ok() {}

        app.forget_agent(agent.id);
        assert!(profile_dir.exists());
        let mut saw_wait = false;
        while let Ok(cmd) = commands.try_recv() {
            if matches!(
                cmd,
                RuntimeCommand::CleanupAgyProfile {
                    agent_id,
                    wait_pid: Some(p)
                } if agent_id == agent.id && p == pid
            ) {
                saw_wait = true;
            }
        }
        assert!(saw_wait);

        crate::runtime::capabilities::sweep_agy_profile_dirs(
            &app.agy_profile_root,
            &std::collections::HashSet::new(),
        );
        assert!(!profile_dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_slash_popup_keeps_standalone_skill_when_excluded_plugin_shares_name() {
        use crate::model::{AgyPluginInfo, AgySelections};
        use crate::runtime::slash::{SlashCatalog, SlashCommandInfo};
        use std::collections::BTreeMap;

        let store = Store::open_in_memory().unwrap();
        let mut plugins = BTreeMap::new();
        plugins.insert(
            "ponytail".to_string(),
            AgyPluginInfo {
                skills: set(&["review", "ponytail-only"]),
                ..AgyPluginInfo::default()
            },
        );
        store
            .save_agy_capability_catalog(&AgyCapabilityCatalog {
                skills: set(&["review"]),
                plugins,
                mcp_servers: BTreeSet::new(),
            })
            .unwrap();
        let keep_standalone = CapabilityProfile {
            agy: AgySelections {
                skills: Selection::All,
                excluded_plugins: set(&["ponytail"]),
                mcp_servers: Selection::All,
            },
            ..CapabilityProfile::new("KeepStandalone")
        };
        let drop_standalone = CapabilityProfile {
            agy: AgySelections {
                skills: Selection::Only(BTreeSet::new()),
                excluded_plugins: set(&["ponytail"]),
                mcp_servers: Selection::All,
            },
            ..CapabilityProfile::new("DropStandalone")
        };
        store.upsert_capability_profile(&keep_standalone).unwrap();
        store.upsert_capability_profile(&drop_standalone).unwrap();
        let lab = Lab::new("Lab", PathBuf::from("/tmp/caps-lab"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        agent.capability_profile_id = Some(keep_standalone.id.clone());
        store.upsert_agent(&agent).unwrap();

        let (app, _events, _commands) = app_with(store);
        let catalog = SlashCatalog {
            commands: vec![
                SlashCommandInfo::new("review", true),
                SlashCommandInfo::new("ponytail-only", true),
                SlashCommandInfo::new("compact", false),
            ],
            from_cli: false,
        };
        let visible: Vec<String> =
            visible_slash_commands(Some(&catalog), &app.capabilities, &agent)
                .iter()
                .map(|c| c.name.clone())
                .collect();
        assert_eq!(visible, vec!["review", "compact"]);

        agent.capability_profile_id = Some(drop_standalone.id);
        let visible_after: Vec<String> =
            visible_slash_commands(Some(&catalog), &app.capabilities, &agent)
                .iter()
                .map(|c| c.name.clone())
                .collect();
        assert_eq!(visible_after, vec!["compact"]);
    }

    #[test]
    fn stop_terminal_and_reset_session_wait_for_child_pid_before_cleanup() {
        let dir = std::env::temp_dir().join(format!("agent-lab-term-cleanup-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        store.upsert_agent(&agent).unwrap();

        let (runtime, _events, mut commands) = RuntimeHandle::for_test_with_commands();
        let mut app = AgentLabApp::new(store, runtime, false, dir.join("overseer"));
        let profile_dir = app.agy_profile_root.join(agent.id.to_string());
        std::fs::create_dir_all(profile_dir.join(".agents")).unwrap();

        let drain_cleanups = |rx: &mut Commands| -> Vec<Option<u32>> {
            let mut out = Vec::new();
            while let Ok(cmd) = rx.try_recv() {
                if let RuntimeCommand::CleanupAgyProfile { agent_id, wait_pid } = cmd {
                    if agent_id == agent.id {
                        out.push(wait_pid);
                    }
                }
            }
            out
        };

        let live_term = TerminalSession::spawn(
            "sleep",
            &["30".into()],
            std::path::Path::new("/"),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        let stop_pid = live_term.child_pid();
        app.terminals.insert(agent.id, live_term);
        let _ = drain_cleanups(&mut commands);

        app.terminals.get(&agent.id).unwrap().kill();
        assert!(app.terminals[&agent.id].has_exited());
        assert!(!app.terminals[&agent.id].child_exited());
        app.poll_terminal_exits();
        assert_eq!(drain_cleanups(&mut commands), vec![Some(stop_pid)]);
        assert!(profile_dir.exists());

        app.close_terminal(agent.id);
        assert_eq!(drain_cleanups(&mut commands), vec![Some(stop_pid)]);

        let reset_term = TerminalSession::spawn(
            "sleep",
            &["30".into()],
            std::path::Path::new("/"),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        let reset_pid = reset_term.child_pid();
        app.terminals.insert(agent.id, reset_term);
        let _ = drain_cleanups(&mut commands);
        app.close_terminal(agent.id);
        assert_eq!(drain_cleanups(&mut commands), vec![Some(reset_pid)]);

        let exited_term = TerminalSession::spawn(
            "true",
            &[],
            std::path::Path::new("/"),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !exited_term.child_exited() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(exited_term.child_exited());
        app.terminals.insert(agent.id, exited_term);
        let _ = drain_cleanups(&mut commands);
        app.poll_terminal_exits();
        assert_eq!(drain_cleanups(&mut commands), vec![None]);

        app.close_terminal(agent.id);
        assert_eq!(drain_cleanups(&mut commands), vec![None]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_full_right_after_stop_passes_terminal_pid_to_cleanup() {
        let dir = std::env::temp_dir().join(format!("agent-lab-stop-full-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        let profile = CapabilityProfile::new("Lean");
        store.upsert_capability_profile(&profile).unwrap();
        let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
        agent.capability_profile_id = Some(profile.id.clone());
        store.upsert_agent(&agent).unwrap();

        let (runtime, _events, mut commands) = RuntimeHandle::for_test_with_commands();
        let mut app = AgentLabApp::new(store, runtime, false, dir.join("overseer"));

        let drain_cleanups = |rx: &mut Commands| -> Vec<Option<u32>> {
            let mut out = Vec::new();
            while let Ok(cmd) = rx.try_recv() {
                if let RuntimeCommand::CleanupAgyProfile { agent_id, wait_pid } = cmd {
                    if agent_id == agent.id {
                        out.push(wait_pid);
                    }
                }
            }
            out
        };

        let term = TerminalSession::spawn(
            "sleep",
            &["30".into()],
            std::path::Path::new("/"),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        let pid = term.child_pid();
        app.terminals.insert(agent.id, term);
        let _ = drain_cleanups(&mut commands);

        app.terminals.get(&agent.id).unwrap().kill();
        assert!(!app.terminal_live(agent.id));
        assert!(!app.terminals[&agent.id].child_exited());

        app.agents
            .iter_mut()
            .find(|a| a.id == agent.id)
            .unwrap()
            .capability_profile_id = None;
        app.maybe_cleanup_agy_profile_dir(agent.id);
        assert_eq!(drain_cleanups(&mut commands), vec![Some(pid)]);

        app.terminals.remove(&agent.id);
        app.maybe_cleanup_agy_profile_dir(agent.id);
        assert_eq!(drain_cleanups(&mut commands), vec![None]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_without_home_dir_uses_same_agy_profile_root_as_default() {
        let store = Store::open_in_memory().unwrap();
        let (runtime, _events, _commands) = RuntimeHandle::for_test_with_commands();
        let app = AgentLabApp::new(store, runtime, false, PathBuf::from(".agent_lab_overseer"));
        assert_eq!(
            app.agy_profile_root,
            crate::runtime::capabilities::default_agy_profile_root_from(None)
        );
    }

    #[test]
    fn terminals_are_refused_with_a_reason_for_hermes_and_unsupported_agents() {
        for provider in [Provider::Hermes, Provider::Unsupported] {
            let store = Store::open_in_memory().unwrap();
            let lab = Lab::new("Lab", PathBuf::from("/tmp/caps-lab"), [0.0, 0.0]);
            store.upsert_lab(&lab).unwrap();
            let agent = AgentConfig::new(lab.id, "Worker", "Eng", provider);
            store.upsert_agent(&agent).unwrap();
            let (mut app, _events, _commands) = app_with(store);

            assert!(app.prepare_terminal(agent.id).is_none());

            let last = app.messages[&agent.id].last().unwrap();
            assert_eq!(last.content, provider.terminal_blocker().unwrap());
        }
    }
}
