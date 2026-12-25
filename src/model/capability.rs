//! Capability profiles: which skills, plugins, sub-agents and MCP servers an
//! agent may load. Provider-neutral; `runtime::claude` turns the limits into
//! CLI settings (ADR 0009).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{AgentConfig, Provider, BROWSER_MCP_NAME};

/// Prefix of the display names of the account's claude.ai connectors.
const CLAUDE_AI_CONNECTOR_PREFIX: &str = "claude.ai ";

/// What a profile keeps of one kind of capability.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    #[default]
    All,
    Only(BTreeSet<String>),
}

impl Selection {
    pub fn includes(&self, name: &str) -> bool {
        match self {
            Selection::All => true,
            Selection::Only(names) => names.contains(name),
        }
    }

    fn left_out<'a>(&self, known: impl IntoIterator<Item = &'a String>) -> BTreeSet<String> {
        known
            .into_iter()
            .filter(|name| !self.includes(name))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityProfile {
    pub id: String,
    pub name: String,
    pub skills: Selection,
    pub plugins: Selection,
    pub subagents: Selection,
    pub mcp_servers: Selection,
    pub created_at: DateTime<Utc>,
}

impl CapabilityProfile {
    /// A profile that keeps everything.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: format!("profile:{}", Uuid::new_v4()),
            name: name.into(),
            skills: Selection::All,
            plugins: Selection::All,
            subagents: Selection::All,
            mcp_servers: Selection::All,
            created_at: Utc::now(),
        }
    }

    /// A lean starting point: only what the user's rules mention, and every
    /// plugin, because a disabled plugin also takes its hooks with it.
    pub fn new_lean(name: impl Into<String>, catalog: &CapabilityCatalog) -> Self {
        let mentioned = |known: &BTreeSet<String>| {
            Selection::Only(
                known
                    .intersection(&catalog.rule_referenced)
                    .cloned()
                    .collect(),
            )
        };
        Self {
            skills: mentioned(&catalog.skills),
            subagents: mentioned(&catalog.subagents),
            mcp_servers: mentioned(&catalog.mcp_servers),
            ..Self::new(name)
        }
    }

    /// The names to switch off: everything known minus the selection.
    pub fn limits(&self, catalog: &CapabilityCatalog) -> CapabilityLimits {
        let skills = catalog
            .skills
            .iter()
            .filter(|name| catalog.plugin_of_skill(name).is_none());
        let servers = || {
            catalog
                .mcp_servers
                .iter()
                .filter(|name| is_profile_mcp_server(name))
        };
        let mcp_servers = self.mcp_servers.left_out(servers());
        let mut connectors = servers()
            .filter(|name| is_claude_ai_connector(name))
            .peekable();
        let all_claude_ai_connectors =
            connectors.peek().is_some() && connectors.all(|name| mcp_servers.contains(name));
        CapabilityLimits {
            skills: self.skills.left_out(skills),
            plugins: self.plugins.left_out(&catalog.plugins),
            subagents: self.subagents.left_out(&catalog.subagents),
            mcp_servers,
            all_claude_ai_connectors,
        }
    }

    /// Known items that `text` mentions in backticks but this profile removes.
    pub fn left_out_mentions(&self, catalog: &CapabilityCatalog, text: &str) -> BTreeSet<String> {
        let limits = self.limits(catalog);
        backtick_names(text)
            .into_iter()
            .filter(|name| limits.contains(name))
            .collect()
    }
}

/// Everything known to exist, whether or not an agent uses it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapabilityCatalog {
    pub skills: BTreeSet<String>,
    /// Plugin ids, `name@marketplace`.
    pub plugins: BTreeSet<String>,
    pub subagents: BTreeSet<String>,
    pub mcp_servers: BTreeSet<String>,
    /// Known names that the user's global CLAUDE.md mentions in backticks.
    pub rule_referenced: BTreeSet<String>,
}

impl CapabilityCatalog {
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
            && self.plugins.is_empty()
            && self.subagents.is_empty()
            && self.mcp_servers.is_empty()
    }

    /// Adds the names in `incoming`. Names are never removed: a lean agent
    /// reports less than what exists, and a stale name in a deny list is
    /// harmless. Rule references are left to [`Self::with_rule_references`].
    pub fn merged(&self, incoming: &CapabilityCatalog) -> Self {
        Self {
            skills: &self.skills | &incoming.skills,
            plugins: &self.plugins | &incoming.plugins,
            subagents: &self.subagents | &incoming.subagents,
            mcp_servers: self
                .mcp_servers
                .union(&incoming.mcp_servers)
                .filter(|name| is_profile_mcp_server(name))
                .cloned()
                .collect(),
            rule_referenced: self.rule_referenced.clone(),
        }
    }

    /// Replaces the rule references with the known names among `mentions`.
    pub fn with_rule_references(&self, mentions: &BTreeSet<String>) -> Self {
        let known = |name: &String| {
            [
                &self.skills,
                &self.plugins,
                &self.subagents,
                &self.mcp_servers,
            ]
            .iter()
            .any(|names| names.contains(name))
        };
        Self {
            rule_referenced: mentions.iter().filter(|n| known(n)).cloned().collect(),
            ..self.clone()
        }
    }

    /// The known plugin that a `plugin:skill` name belongs to. Such a skill is
    /// switched off only together with its plugin.
    pub fn plugin_of_skill(&self, skill: &str) -> Option<&str> {
        let (prefix, _) = skill.split_once(':')?;
        self.plugins
            .iter()
            .map(String::as_str)
            .find(|id| id.split('@').next() == Some(prefix))
    }
}

/// Names to switch off for one turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityLimits {
    pub skills: BTreeSet<String>,
    pub plugins: BTreeSet<String>,
    pub subagents: BTreeSet<String>,
    pub mcp_servers: BTreeSet<String>,
    /// Every known claude.ai connector is in `mcp_servers`.
    pub all_claude_ai_connectors: bool,
}

impl CapabilityLimits {
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
            && self.plugins.is_empty()
            && self.subagents.is_empty()
            && self.mcp_servers.is_empty()
    }

    fn contains(&self, name: &str) -> bool {
        [
            &self.skills,
            &self.plugins,
            &self.subagents,
            &self.mcp_servers,
        ]
        .iter()
        .any(|names| names.contains(name))
    }
}

/// The saved profiles and the catalog they are subtracted from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityState {
    pub profiles: Vec<CapabilityProfile>,
    pub catalog: CapabilityCatalog,
}

impl CapabilityState {
    pub fn profile(&self, id: &str) -> Option<&CapabilityProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// The limits for one turn of `agent`, or `None` when it gets everything:
    /// no profile, a profile that no longer exists, or an `agy` agent.
    pub fn limits_for(&self, agent: &AgentConfig) -> Option<CapabilityLimits> {
        if agent.provider != Provider::Claude {
            return None;
        }
        let id = agent.capability_profile_id.as_deref()?;
        let Some(profile) = self.profile(id) else {
            tracing::warn!(agent = %agent.name, profile = id, "Unknown capability profile; using Full");
            return None;
        };
        Some(profile.limits(&self.catalog))
    }
}

pub fn is_claude_ai_connector(server: &str) -> bool {
    server.starts_with(CLAUDE_AI_CONNECTOR_PREFIX)
}

/// Whether a profile controls this server. Browser Access controls
/// `labbrowser`, and a plugin's own servers (`plugin:<plugin>:<server>`, which
/// `claude mcp list` parses to `plugin`) follow their plugin.
fn is_profile_mcp_server(name: &str) -> bool {
    name != BROWSER_MCP_NAME && name != "plugin" && !name.starts_with("plugin:")
}

/// The inline code spans of a Markdown text, without a leading `/`. Fenced
/// code blocks are skipped.
pub fn backtick_names(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let line = line.replace("``", "`");
        let parts: Vec<&str> = line.split('`').collect();
        // Odd parts are inside backticks; the last part has no closing one.
        let closed = parts.len().saturating_sub(1);
        for span in parts[..closed].iter().skip(1).step_by(2) {
            let name = span.trim().trim_start_matches('/');
            if !name.is_empty() {
                names.insert(name.to_string());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentConfig, Provider};
    use uuid::Uuid;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn catalog() -> CapabilityCatalog {
        CapabilityCatalog {
            skills: set(&[
                "caveman",
                "vue-review",
                "anthropic-skills:learn",
                "ecc:plan",
            ]),
            plugins: set(&["ecc@ecc", "kotlin-lsp@official"]),
            subagents: set(&["git-preflight", "vue-reviewer"]),
            mcp_servers: set(&["context7", "claude.ai Gmail", "claude.ai Slack"]),
            rule_referenced: BTreeSet::new(),
        }
    }

    fn profile() -> CapabilityProfile {
        CapabilityProfile::new("Lean")
    }

    #[test]
    fn all_selections_give_no_limits() {
        let limits = profile().limits(&catalog());
        assert!(limits.is_empty(), "{limits:?}");
    }

    #[test]
    fn only_limits_the_catalog_minus_the_selection() {
        let profile = CapabilityProfile {
            skills: Selection::Only(set(&["caveman"])),
            plugins: Selection::Only(set(&["ecc@ecc"])),
            subagents: Selection::Only(set(&["git-preflight"])),
            mcp_servers: Selection::Only(set(&["context7", "claude.ai Slack"])),
            ..profile()
        };
        let limits = profile.limits(&catalog());
        assert_eq!(
            limits.skills,
            set(&["vue-review", "anthropic-skills:learn"])
        );
        assert_eq!(limits.plugins, set(&["kotlin-lsp@official"]));
        assert_eq!(limits.subagents, set(&["vue-reviewer"]));
        assert_eq!(limits.mcp_servers, set(&["claude.ai Gmail"]));
        assert!(!limits.all_claude_ai_connectors);
    }

    #[test]
    fn an_empty_only_limits_the_whole_catalog() {
        let profile = CapabilityProfile {
            subagents: Selection::Only(BTreeSet::new()),
            mcp_servers: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        let limits = profile.limits(&catalog());
        assert_eq!(limits.subagents, catalog().subagents);
        assert_eq!(limits.mcp_servers, catalog().mcp_servers);
        assert!(limits.all_claude_ai_connectors);
        assert!(limits.skills.is_empty() && limits.plugins.is_empty());
    }

    #[test]
    fn the_connector_switch_needs_at_least_one_known_connector() {
        let known = CapabilityCatalog {
            mcp_servers: set(&["context7"]),
            ..catalog()
        };
        let profile = CapabilityProfile {
            mcp_servers: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        assert!(!profile.limits(&known).all_claude_ai_connectors);
    }

    #[test]
    fn a_selected_name_missing_from_the_catalog_is_ignored() {
        let profile = CapabilityProfile {
            subagents: Selection::Only(set(&["git-preflight", "gone"])),
            ..profile()
        };
        assert_eq!(profile.limits(&catalog()).subagents, set(&["vue-reviewer"]));
    }

    #[test]
    fn labbrowser_is_never_limited_or_listed() {
        let discovered = CapabilityCatalog {
            mcp_servers: set(&[BROWSER_MCP_NAME, "context7"]),
            ..CapabilityCatalog::default()
        };
        let profile = CapabilityProfile {
            mcp_servers: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        assert_eq!(profile.limits(&discovered).mcp_servers, set(&["context7"]));
        let merged = CapabilityCatalog::default().merged(&discovered);
        assert_eq!(merged.mcp_servers, set(&["context7"]));
    }

    #[test]
    fn plugin_skills_are_not_in_the_skill_limits() {
        let profile = CapabilityProfile {
            skills: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        let limits = profile.limits(&catalog());
        assert!(!limits.skills.contains("ecc:plan"));
        assert!(limits.skills.contains("anthropic-skills:learn"));
        assert_eq!(catalog().plugin_of_skill("ecc:plan"), Some("ecc@ecc"));
        assert_eq!(catalog().plugin_of_skill("anthropic-skills:learn"), None);
        assert_eq!(catalog().plugin_of_skill("ecc"), None);
    }

    #[test]
    fn merging_a_lean_catalog_never_removes_names() {
        let lean = CapabilityCatalog {
            subagents: set(&["new-agent"]),
            ..CapabilityCatalog::default()
        };
        let merged = catalog().merged(&lean);
        assert_eq!(merged.skills, catalog().skills);
        assert_eq!(merged.plugins, catalog().plugins);
        assert_eq!(merged.mcp_servers, catalog().mcp_servers);
        assert_eq!(
            merged.subagents,
            set(&["git-preflight", "new-agent", "vue-reviewer"])
        );
    }

    /// Servers of a plugin come and go with the plugin.
    #[test]
    fn merging_leaves_out_mcp_servers_that_belong_to_a_plugin() {
        let incoming = CapabilityCatalog {
            mcp_servers: set(&["plugin", "plugin:docs:docs", "context7"]),
            ..CapabilityCatalog::default()
        };
        let merged = CapabilityCatalog::default().merged(&incoming);
        assert_eq!(merged.mcp_servers, set(&["context7"]));
    }

    #[test]
    fn rule_references_keep_only_known_names_and_replace_the_old_ones() {
        let known = catalog().with_rule_references(&set(&["caveman", "git push"]));
        assert_eq!(known.rule_referenced, set(&["caveman"]));
        let later = known.with_rule_references(&set(&["git-preflight"]));
        assert_eq!(later.rule_referenced, set(&["git-preflight"]));
    }

    #[test]
    fn backtick_names_reads_inline_code_and_skips_fenced_blocks() {
        let text = "Use `caveman` and `/pr`, not caveman2.\n\
                    ```sh\nrun `hidden`\n```\n\
                    Then ``double`` and `git push` and an open ` tick";
        assert_eq!(
            backtick_names(text),
            set(&["caveman", "double", "git push", "pr"])
        );
    }

    #[test]
    fn a_new_lean_profile_keeps_plugins_and_ticks_what_the_rules_mention() {
        let known = catalog().with_rule_references(&set(&["caveman", "git-preflight", "context7"]));
        let lean = CapabilityProfile::new_lean("Lean", &known);
        assert_eq!(lean.plugins, Selection::All);
        assert_eq!(lean.skills, Selection::Only(set(&["caveman"])));
        assert_eq!(lean.subagents, Selection::Only(set(&["git-preflight"])));
        assert_eq!(lean.mcp_servers, Selection::Only(set(&["context7"])));
        assert!(lean.id.starts_with("profile:"));
    }

    #[test]
    fn left_out_mentions_lists_known_items_the_profile_removes() {
        let known = catalog();
        let lean = CapabilityProfile {
            skills: Selection::Only(set(&["caveman"])),
            subagents: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        let text = "Use `caveman`, `vue-review`, `git-preflight` and `unknown`.";
        assert_eq!(
            lean.left_out_mentions(&known, text),
            set(&["git-preflight", "vue-review"])
        );
    }

    #[test]
    fn limits_for_agent_needs_a_claude_agent_with_a_known_profile() {
        let lean = CapabilityProfile {
            skills: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        let state = CapabilityState {
            profiles: vec![lean.clone()],
            catalog: catalog(),
        };
        let mut agent = AgentConfig::new(Uuid::new_v4(), "A", "R", Provider::Claude);
        assert_eq!(state.limits_for(&agent), None);

        agent.capability_profile_id = Some(lean.id.clone());
        assert_eq!(state.limits_for(&agent), Some(lean.limits(&state.catalog)));

        agent.provider = Provider::Agy;
        assert_eq!(state.limits_for(&agent), None);

        agent.provider = Provider::Claude;
        agent.capability_profile_id = Some("profile:gone".to_string());
        assert_eq!(state.limits_for(&agent), None);
    }

    #[test]
    fn selection_json_is_readable_and_defaults_to_all() {
        assert_eq!(serde_json::to_string(&Selection::All).unwrap(), "\"all\"");
        assert_eq!(
            serde_json::to_string(&Selection::Only(set(&["a"]))).unwrap(),
            "{\"only\":[\"a\"]}"
        );
        assert_eq!(Selection::default(), Selection::All);
    }
}
