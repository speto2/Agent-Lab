use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{AgentConfig, Provider, BROWSER_MCP_NAME};

const CLAUDE_AI_CONNECTOR_PREFIX: &str = "claude.ai ";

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

    fn keeps_a_claude_ai_connector(&self) -> bool {
        match self {
            Selection::All => true,
            Selection::Only(names) => names.iter().any(|name| is_claude_ai_connector(name)),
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgySelections {
    pub skills: Selection,
    pub excluded_plugins: BTreeSet<String>,
    pub mcp_servers: Selection,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgyPluginInfo {
    pub skills: BTreeSet<String>,
    pub rules: BTreeSet<String>,
    pub hooks: BTreeSet<String>,
    pub mcp_servers: BTreeSet<String>,
}

impl AgyPluginInfo {
    pub fn has_hooks_or_rules(&self) -> bool {
        !self.hooks.is_empty() || !self.rules.is_empty()
    }

    pub fn merged(&self, incoming: &Self) -> Self {
        Self {
            skills: &self.skills | &incoming.skills,
            rules: &self.rules | &incoming.rules,
            hooks: &self.hooks | &incoming.hooks,
            mcp_servers: &self.mcp_servers | &incoming.mcp_servers,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgyCapabilityCatalog {
    pub skills: BTreeSet<String>,
    pub plugins: BTreeMap<String, AgyPluginInfo>,
    pub mcp_servers: BTreeSet<String>,
}

impl AgyCapabilityCatalog {
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.plugins.is_empty() && self.mcp_servers.is_empty()
    }

    pub fn merged(&self, incoming: &Self) -> Self {
        let mut plugins = self.plugins.clone();
        for (name, info) in &incoming.plugins {
            plugins
                .entry(name.clone())
                .and_modify(|existing| *existing = existing.merged(info))
                .or_insert_with(|| info.clone());
        }
        Self {
            skills: &self.skills | &incoming.skills,
            plugins,
            mcp_servers: self
                .mcp_servers
                .union(&incoming.mcp_servers)
                .filter(|name| is_profile_agy_mcp_server(name))
                .cloned()
                .collect(),
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.mcp_servers
            .retain(|name| is_profile_agy_mcp_server(name) && name != "No");
        self
    }

    pub fn qualified_plugin_mcp(plugin: &str, server: &str) -> String {
        format!("{plugin}_{server}")
    }

    pub fn plugin_of_skill(&self, skill: &str) -> Option<&str> {
        self.plugins
            .iter()
            .find(|(_, info)| info.skills.contains(skill))
            .map(|(name, _)| name.as_str())
    }

    pub fn standalone_skills(&self) -> BTreeSet<String> {
        self.skills.clone()
    }

    pub fn all_mcp_servers(&self) -> BTreeMap<String, Option<String>> {
        let mut out = BTreeMap::new();
        for server in &self.mcp_servers {
            if is_profile_agy_mcp_server(server) {
                out.insert(server.clone(), None);
            }
        }
        for (plugin, info) in &self.plugins {
            for server in &info.mcp_servers {
                let qualified = Self::qualified_plugin_mcp(plugin, server);
                if is_profile_agy_mcp_server(&qualified) {
                    out.insert(qualified, Some(plugin.clone()));
                }
            }
        }
        out
    }

    pub fn all_mcp_server_names(&self) -> BTreeSet<String> {
        self.all_mcp_servers().into_keys().collect()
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
    pub agy: AgySelections,
    pub created_at: DateTime<Utc>,
    pub unreadable: bool,
}

impl CapabilityProfile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: format!("profile:{}", Uuid::new_v4()),
            name: name.into(),
            skills: Selection::All,
            plugins: Selection::All,
            subagents: Selection::All,
            mcp_servers: Selection::All,
            agy: AgySelections::default(),
            created_at: Utc::now(),
            unreadable: false,
        }
    }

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
        let all_claude_ai_connectors = !self.mcp_servers.keeps_a_claude_ai_connector()
            && servers().any(|name| is_claude_ai_connector(name));
        CapabilityLimits {
            skills: self.skills.left_out(skills),
            plugins: self.plugins.left_out(&catalog.plugins),
            subagents: self.subagents.left_out(&catalog.subagents),
            mcp_servers,
            all_claude_ai_connectors,
        }
    }

    pub fn left_out_mentions(&self, catalog: &CapabilityCatalog, text: &str) -> BTreeSet<String> {
        let limits = self.limits(catalog);
        let plugin_left_out = |name: &String| {
            catalog
                .plugin_of_skill(name)
                .is_some_and(|plugin| limits.plugins.contains(plugin))
        };
        backtick_names(text)
            .into_iter()
            .filter(|name| limits.contains(name) || plugin_left_out(name))
            .collect()
    }

    pub fn agy_limits(&self, catalog: &AgyCapabilityCatalog) -> CapabilityLimits {
        let standalone = catalog.standalone_skills();
        let all_mcps = catalog.all_mcp_server_names();
        CapabilityLimits {
            skills: self.agy.skills.left_out(&standalone),
            plugins: self.agy.excluded_plugins.clone(),
            subagents: BTreeSet::new(),
            mcp_servers: self.agy.mcp_servers.left_out(&all_mcps),
            all_claude_ai_connectors: false,
        }
    }

    pub fn agy_left_out_mentions(
        &self,
        catalog: &AgyCapabilityCatalog,
        text: &str,
    ) -> BTreeSet<String> {
        let limits = self.agy_limits(catalog);
        let plugin_left_out = |name: &String| {
            catalog
                .plugin_of_skill(name)
                .is_some_and(|plugin| limits.plugins.contains(plugin))
        };
        backtick_names(text)
            .into_iter()
            .filter(|name| limits.contains(name) || plugin_left_out(name))
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapabilityCatalog {
    pub skills: BTreeSet<String>,
    pub plugins: BTreeSet<String>,
    pub subagents: BTreeSet<String>,
    pub mcp_servers: BTreeSet<String>,
    pub rule_referenced: BTreeSet<String>,
}

impl CapabilityCatalog {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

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

    pub fn plugin_of_skill(&self, skill: &str) -> Option<&str> {
        let (prefix, _) = skill.split_once(':')?;
        self.plugins
            .iter()
            .map(String::as_str)
            .find(|id| id.split('@').next() == Some(prefix))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityLimits {
    pub skills: BTreeSet<String>,
    pub plugins: BTreeSet<String>,
    pub subagents: BTreeSet<String>,
    pub mcp_servers: BTreeSet<String>,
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityState {
    pub profiles: Vec<CapabilityProfile>,
    pub catalog: CapabilityCatalog,
    pub agy_catalog: AgyCapabilityCatalog,
    pub load_problems: Vec<String>,
    pub save_problem: Option<String>,
}

impl CapabilityState {
    pub fn profile(&self, id: &str) -> Option<&CapabilityProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn limits_for(&self, agent: &AgentConfig) -> Option<CapabilityLimits> {
        let id = agent.capability_profile_id.as_deref()?;
        let Some(profile) = self.profile(id) else {
            tracing::warn!(agent = %agent.name, profile = id, "Unknown capability profile; using Full");
            return None;
        };
        match agent.provider {
            Provider::Claude => Some(profile.limits(&self.catalog)),
            Provider::Agy => Some(profile.agy_limits(&self.agy_catalog)),
            Provider::Hermes | Provider::Unsupported => None,
        }
    }
}

pub fn is_claude_ai_connector(server: &str) -> bool {
    server.starts_with(CLAUDE_AI_CONNECTOR_PREFIX)
}

fn is_profile_mcp_server(name: &str) -> bool {
    name != BROWSER_MCP_NAME && name != "plugin" && !name.starts_with("plugin:")
}

pub fn is_valid_agy_mcp_server_name(name: &str) -> bool {
    !name.is_empty()
        && !name.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    '*' | '(' | ')' | '/' | '\\' | '"' | '\'' | ',' | '?' | '[' | ']'
                )
        })
}

fn is_profile_agy_mcp_server(name: &str) -> bool {
    name != BROWSER_MCP_NAME && is_valid_agy_mcp_server_name(name)
}
pub fn rule_names(text: &str) -> BTreeSet<String> {
    let mut names = backtick_names(text);
    for line in unfenced_lines(text) {
        let (_, prose) = split_code_spans(line);
        let parts: Vec<&str> = prose.split("**").collect();
        let inner = parts.iter().skip(1).take(parts.len().saturating_sub(2));
        names.extend(
            inner
                .map(|part| part.trim_matches(['*', '`']))
                .filter(|part| !part.is_empty() && part.trim() == *part)
                .map(str::to_string),
        );
    }
    names
}

pub fn backtick_names(text: &str) -> BTreeSet<String> {
    unfenced_lines(text)
        .flat_map(|line| split_code_spans(line).0)
        .map(|span| span.trim().trim_start_matches('/').to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

fn unfenced_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut in_fence = false;
    text.lines().filter(move |line| {
        let is_fence = line.trim_start().starts_with("```");
        in_fence ^= is_fence;
        !in_fence && !is_fence
    })
}
fn split_code_spans(line: &str) -> (Vec<String>, String) {
    let line = line.replace("``", "`");
    let parts: Vec<&str> = line.split('`').collect();
    let last = parts.len() - 1;
    let mut code = Vec::new();
    let mut prose = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i % 2 == 1 && i < last {
            code.push(part.to_string());
        } else {
            prose.push(part);
        }
    }
    (code, prose.join("`"))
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
    fn a_selected_connector_the_catalog_does_not_know_keeps_the_switch_off() {
        let profile = CapabilityProfile {
            mcp_servers: Selection::Only(set(&["claude.ai Linear"])),
            ..profile()
        };
        let limits = profile.limits(&catalog());
        assert_eq!(limits.mcp_servers, catalog().mcp_servers);
        assert!(!limits.all_claude_ai_connectors);
    }

    #[test]
    fn a_catalog_is_empty_only_when_every_field_is() {
        assert!(CapabilityCatalog::default().is_empty());
        let rules_only = CapabilityCatalog {
            rule_referenced: set(&["caveman"]),
            ..CapabilityCatalog::default()
        };
        assert!(!rules_only.is_empty());
        assert!(!catalog().is_empty());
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
    fn rule_names_reads_bold_and_backtick_names_outside_fenced_blocks() {
        let text = "Use **code-reviewer** or `caveman`; | **tdd-guide** | **`pr`** |\n\
                    ```md\n**hidden**\n```\n\
                    For `**/*.rs` use ***rust-reviewer***, 2 ** 3 and an open ` **last** tick";
        assert_eq!(
            rule_names(text),
            set(&[
                "**/*.rs",
                "caveman",
                "code-reviewer",
                "last",
                "pr",
                "rust-reviewer",
                "tdd-guide",
            ])
        );
        assert!(!backtick_names(text).contains("code-reviewer"));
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
    fn left_out_mentions_include_the_skills_of_a_left_out_plugin() {
        let text = "Run `/ecc:plan`, then `other:plan`.";
        let without = CapabilityProfile {
            plugins: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        assert_eq!(
            without.left_out_mentions(&catalog(), text),
            set(&["ecc:plan"])
        );
        assert!(profile().left_out_mentions(&catalog(), text).is_empty());
    }

    #[test]
    fn limits_for_agent_uses_the_provider_catalog_and_selections() {
        let lean = CapabilityProfile {
            skills: Selection::Only(BTreeSet::new()),
            agy: AgySelections {
                skills: Selection::Only(set(&["keep-skill"])),
                excluded_plugins: set(&["context-mode"]),
                mcp_servers: Selection::Only(set(&["agy-fast_fast"])),
            },
            ..profile()
        };
        let mut agy_plugins = BTreeMap::new();
        agy_plugins.insert(
            "agy-fast".to_string(),
            AgyPluginInfo {
                skills: set(&["fast-skill"]),
                rules: set(&["AGENTS.md"]),
                hooks: set(&["agy-fast-snapshot"]),
                mcp_servers: set(&["fast"]),
            },
        );
        agy_plugins.insert(
            "context-mode".to_string(),
            AgyPluginInfo {
                skills: set(&["ctx-stats"]),
                rules: BTreeSet::new(),
                hooks: set(&["hooks"]),
                mcp_servers: set(&["context-mode"]),
            },
        );
        let agy_catalog = AgyCapabilityCatalog {
            skills: set(&["keep-skill", "drop-skill"]),
            plugins: agy_plugins,
            mcp_servers: set(&["context7", BROWSER_MCP_NAME]),
        };
        let state = CapabilityState {
            profiles: vec![lean.clone()],
            catalog: catalog(),
            agy_catalog,
            ..CapabilityState::default()
        };
        let mut agent = AgentConfig::new(Uuid::new_v4(), "A", "R", Provider::Claude);
        assert_eq!(state.limits_for(&agent), None);

        agent.capability_profile_id = Some(lean.id.clone());
        assert_eq!(state.limits_for(&agent), Some(lean.limits(&state.catalog)));

        agent.provider = Provider::Agy;
        let agy_limits = state.limits_for(&agent).expect("agy limits");
        assert_eq!(agy_limits.skills, set(&["drop-skill"]));
        assert_eq!(agy_limits.plugins, set(&["context-mode"]));
        assert!(agy_limits.subagents.is_empty());
        assert_eq!(
            agy_limits.mcp_servers,
            set(&["context7", "context-mode_context-mode"])
        );
        assert!(!agy_limits.all_claude_ai_connectors);

        let mut expanded_catalog = state.agy_catalog.clone();
        expanded_catalog
            .plugins
            .insert("new-safety-plugin".to_string(), AgyPluginInfo::default());
        assert_eq!(
            lean.agy_limits(&expanded_catalog).plugins,
            set(&["context-mode"])
        );

        agent.provider = Provider::Claude;
        agent.capability_profile_id = Some("profile:gone".to_string());
        assert_eq!(state.limits_for(&agent), None);
    }

    #[test]
    fn claude_only_profile_leaves_agy_at_all_with_no_limits() {
        let claude_lean = CapabilityProfile {
            skills: Selection::Only(BTreeSet::new()),
            plugins: Selection::Only(BTreeSet::new()),
            subagents: Selection::Only(BTreeSet::new()),
            mcp_servers: Selection::Only(BTreeSet::new()),
            ..profile()
        };
        let mut plugins = BTreeMap::new();
        plugins.insert(
            "ponytail".to_string(),
            AgyPluginInfo {
                skills: set(&["ponytail"]),
                ..AgyPluginInfo::default()
            },
        );
        let agy_catalog = AgyCapabilityCatalog {
            skills: set(&["icm-architect"]),
            plugins,
            mcp_servers: set(&["context7"]),
        };
        assert!(claude_lean.agy_limits(&agy_catalog).is_empty());
    }

    #[test]
    fn agy_catalog_merge_only_grows_and_excludes_labbrowser() {
        let mut p1 = BTreeMap::new();
        p1.insert(
            "agy-fast".to_string(),
            AgyPluginInfo {
                rules: set(&["AGENTS.md"]),
                ..AgyPluginInfo::default()
            },
        );
        let first = AgyCapabilityCatalog {
            skills: set(&["a"]),
            plugins: p1,
            mcp_servers: set(&["context7", BROWSER_MCP_NAME]),
        };
        let mut p2 = BTreeMap::new();
        p2.insert(
            "agy-fast".to_string(),
            AgyPluginInfo {
                hooks: set(&["agy-fast-snapshot"]),
                mcp_servers: set(&["fast"]),
                ..AgyPluginInfo::default()
            },
        );
        let second = AgyCapabilityCatalog {
            skills: set(&["b"]),
            plugins: p2,
            mcp_servers: set(&["blender", BROWSER_MCP_NAME]),
        };
        let merged = first.merged(&second);
        assert_eq!(merged.skills, set(&["a", "b"]));
        assert_eq!(merged.mcp_servers, set(&["blender", "context7"]));
        let fast = &merged.plugins["agy-fast"];
        assert_eq!(fast.rules, set(&["AGENTS.md"]));
        assert_eq!(fast.hooks, set(&["agy-fast-snapshot"]));
        assert_eq!(fast.mcp_servers, set(&["fast"]));
        assert!(fast.has_hooks_or_rules());
        assert_eq!(
            merged.all_mcp_servers(),
            BTreeMap::from([
                ("agy-fast_fast".to_string(), Some("agy-fast".to_string())),
                ("blender".to_string(), None),
                ("context7".to_string(), None),
            ])
        );
    }

    #[test]
    fn standalone_agy_skill_with_same_name_as_plugin_skill_can_be_excluded() {
        let mut plugins = BTreeMap::new();
        plugins.insert(
            "ponytail".to_string(),
            AgyPluginInfo {
                skills: set(&["review"]),
                ..AgyPluginInfo::default()
            },
        );
        let agy_catalog = AgyCapabilityCatalog {
            skills: set(&["review"]),
            plugins,
            mcp_servers: BTreeSet::new(),
        };
        let lean = CapabilityProfile {
            agy: AgySelections {
                skills: Selection::Only(BTreeSet::new()),
                ..AgySelections::default()
            },
            ..profile()
        };
        assert_eq!(lean.agy_limits(&agy_catalog).skills, set(&["review"]));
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
