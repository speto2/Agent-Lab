//! Capability profiles in the app: the discovered catalog and its scans.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::{log_db, AgentLabApp};
use crate::model::CapabilityCatalog;
use crate::runtime::RuntimeCommand;

impl AgentLabApp {
    /// Reads the skill and sub-agent folders of the user and of every Lab in
    /// the background; answers with `RuntimeEvent::CapabilitiesDiscovered`.
    pub(super) fn request_capability_scan(&self) {
        self.runtime.send(RuntimeCommand::ScanCapabilities {
            lab_roots: self.labs.iter().map(|l| l.root_path.clone()).collect(),
        });
    }

    /// Adds newly discovered names to the catalog and saves it if it changed.
    pub(super) fn merge_capabilities(
        &mut self,
        found: &CapabilityCatalog,
        rule_mentions: Option<&BTreeSet<String>>,
    ) {
        let merged = self.capabilities.catalog.merged(found);
        let catalog = match rule_mentions {
            Some(mentions) => merged.with_rule_references(mentions),
            None => merged,
        };
        if catalog == self.capabilities.catalog {
            return;
        }
        log_db(
            "save capability catalog",
            self.store.save_capability_catalog(&catalog),
        );
        Arc::make_mut(&mut self.capabilities).catalog = catalog;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Store, CAPABILITY_CATALOG_KEY};
    use crate::model::{
        AgentConfig, CapabilityLimits, CapabilityProfile, DiscoveredMcp, Lab, McpStatus, Provider,
        Selection,
    };
    use crate::runtime::{RuntimeEvent, RuntimeHandle};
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
        app.merge_capabilities(&skills(&["caveman"]), None);
        store
            .set_setting(CAPABILITY_CATALOG_KEY, "untouched")
            .unwrap();
        app.merge_capabilities(&skills(&["caveman"]), None);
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
                rule_mentions: Some(set(&["caveman", "git push"])),
            })
            .unwrap();
        // A CLI init line says nothing about the rules.
        events
            .send(RuntimeEvent::CapabilitiesDiscovered {
                found: skills(&["other"]),
                rule_mentions: None,
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(app.capabilities.catalog.rule_referenced, set(&["caveman"]));
    }

    #[test]
    fn claude_mcp_discovery_feeds_the_catalog() {
        let (mut app, events, _commands) = app_with(Store::open_in_memory().unwrap());
        let mcp = |name: &str, provider| DiscoveredMcp {
            name: name.to_string(),
            provider,
            transport: "stdio".to_string(),
            status: McpStatus::Connected,
            endpoint: String::new(),
        };
        events
            .send(RuntimeEvent::DiscoveryUpdated {
                agy_quota: None,
                agy_models: Vec::new(),
                mcps: vec![
                    mcp("claude.ai Gmail", Provider::Claude),
                    mcp("agy-only", Provider::Agy),
                ],
                claude_stats: None,
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(
            app.capabilities.catalog.mcp_servers,
            set(&["claude.ai Gmail"])
        );
    }

    /// The limits of the turn that a chat prompt to this agent sends.
    fn limits_of_a_chat_turn(provider: Provider) -> Option<CapabilityLimits> {
        let store = Store::open_in_memory().unwrap();
        store
            .save_capability_catalog(&skills(&["caveman", "vue-review"]))
            .unwrap();
        let lean = CapabilityProfile {
            skills: Selection::Only(set(&["caveman"])),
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
        assert_eq!(limits_of_a_chat_turn(Provider::Agy), None);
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
}
