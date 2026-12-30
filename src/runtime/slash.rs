//! Slash commands and skills for Claude and agy agents' chat panels.
//!
//! Both `claude -p` and `agy -p` expand `/name args` themselves when the prompt
//! starts with the command, so the app only has to (1) know which names exist,
//! for the composer's suggestion list, and (2) send such a prompt unchanged,
//! without the feedback, snapshot, or persona/reminder headers it normally puts
//! in front of a prompt.
//!
//! For Claude, names come from two places: the `system/init` line of every
//! `claude` stream (`slash_commands` + `skills`, authoritative) and a scan of
//! the skill and command folders (`~/.claude` and the Lab's `.claude`), which
//! is available before the first turn and supplies descriptions.
//!
//! For `agy`, names and descriptions come from scanning workspace customization
//! folders (`.agents`, `.agent`, `_agents`, `_agent` in the Lab) and global
//! `~/.gemini/config` (`skills/` and enabled `plugins/*/skills/`), plus any
//! `init` stream command list if the CLI provides one.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::model::Provider;

/// Longest description kept per command (characters).
const MAX_DESCRIPTION_CHARS: usize = 240;
/// Skill or command files larger than this are skipped by the folder scan.
const MAX_DEFINITION_BYTES: u64 = 256 * 1024;

/// One command the composer can suggest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandInfo {
    /// Name without the leading `/` (plugin ones are prefixed, e.g. `plugin:skill`).
    pub name: String,
    pub description: Option<String>,
    pub is_skill: bool,
}

impl SlashCommandInfo {
    pub fn new(name: impl Into<String>, is_skill: bool) -> Self {
        Self {
            name: name.into(),
            description: None,
            is_skill,
        }
    }
}

/// The commands known for one agent, and whether the list came from the CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashCatalog {
    pub commands: Vec<SlashCommandInfo>,
    /// `true` once a `system/init` line supplied the names.
    pub from_cli: bool,
}

impl SlashCatalog {
    /// Returns the catalog after `incoming` arrives. A CLI list replaces the
    /// names (keeping known descriptions); a folder scan replaces a catalog that
    /// has no CLI list yet, and otherwise only fills in missing descriptions.
    pub fn merged(&self, incoming: &[SlashCommandInfo], incoming_from_cli: bool) -> Self {
        let description_of = |name: &str, list: &[SlashCommandInfo]| {
            list.iter()
                .find(|c| c.name == name)
                .and_then(|c| c.description.clone())
        };
        if incoming_from_cli || !self.from_cli {
            let commands = incoming
                .iter()
                .map(|c| SlashCommandInfo {
                    description: c
                        .description
                        .clone()
                        .or_else(|| description_of(&c.name, &self.commands)),
                    ..c.clone()
                })
                .collect();
            return Self {
                commands,
                from_cli: incoming_from_cli || self.from_cli,
            };
        }
        let commands = self
            .commands
            .iter()
            .map(|c| SlashCommandInfo {
                description: c
                    .description
                    .clone()
                    .or_else(|| description_of(&c.name, incoming)),
                ..c.clone()
            })
            .collect();
        Self {
            commands,
            from_cli: true,
        }
    }
}

/// Built-in commands each CLI expands in print mode (`-p`). A folder scan
/// cannot see these, so they count as commands before the CLI's own list
/// arrives. Not exhaustive: the CLI list replaces this after the first turn.
pub fn builtin_slash_commands(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude => &[
            "compact",
            "context",
            "cost",
            "init",
            "pr-comments",
            "release-notes",
            "review",
            "security-review",
        ],
        Provider::Agy => &[
            "clear",
            "compact",
            "config",
            "credits",
            "model",
            "permissions",
            "plan",
            "plugin",
            "settings",
            "skills",
            "usage",
        ],
        Provider::Hermes | Provider::Unsupported => &[],
    }
}

/// The command name when `prompt` invokes a slash command, else `None`.
///
/// The first word must start with `/`. With a known list, the name must be in
/// it; with an empty list (nothing discovered yet) it must look like a command
/// name, so a path such as `/home/me/file` stays plain text.
pub fn slash_invocation<'a>(prompt: &'a str, known: &[SlashCommandInfo]) -> Option<&'a str> {
    let first = prompt.split_whitespace().next()?;
    let name = first.strip_prefix('/')?;
    if known.is_empty() {
        return is_command_name(name).then_some(name);
    }
    known.iter().any(|c| c.name == name).then_some(name)
}

fn is_command_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

/// The text after `/` while the user is still typing a command name: the draft
/// starts with `/` and has no whitespace yet.
pub fn composer_query(draft: &str) -> Option<&str> {
    let rest = draft.strip_prefix('/')?;
    (!rest.chars().any(char::is_whitespace)).then_some(rest)
}

/// Commands matching `query` (case-insensitive), best first, at most `limit`.
/// Names starting with the query rank first, then names whose part after a
/// `plugin:` prefix starts with it, then names containing it.
pub fn filter_commands<'a>(
    commands: &'a [SlashCommandInfo],
    query: &str,
    limit: usize,
) -> Vec<&'a SlashCommandInfo> {
    let q = query.to_ascii_lowercase();
    let rank = |name: &str| -> Option<u8> {
        let lower = name.to_ascii_lowercase();
        let after_prefix = lower.rsplit(':').next().unwrap_or(&lower);
        if lower.starts_with(&q) {
            Some(0)
        } else if after_prefix.starts_with(&q) {
            Some(1)
        } else if lower.contains(&q) {
            Some(2)
        } else {
            None
        }
    };
    let mut ranked: Vec<(u8, &SlashCommandInfo)> = commands
        .iter()
        .filter_map(|c| rank(&c.name).map(|r| (r, c)))
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    ranked.into_iter().take(limit).map(|(_, c)| c).collect()
}

/// Commands listed by a `claude` `system/init` stream line: `slash_commands`
/// plus `skills` (deduplicated), minus `terminal_slash_commands`.
pub fn commands_from_init(init: &serde_json::Value) -> Vec<SlashCommandInfo> {
    let names = |key: &str| -> Vec<String> {
        init.get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .map(|s| s.trim_start_matches('/').to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let skills = names("skills");
    let terminal_only = names("terminal_slash_commands");
    let mut out: Vec<SlashCommandInfo> = Vec::new();
    for name in names("slash_commands")
        .into_iter()
        .chain(skills.iter().cloned())
    {
        if terminal_only.contains(&name) || out.iter().any(|c| c.name == name) {
            continue;
        }
        let is_skill = skills.contains(&name);
        out.push(SlashCommandInfo::new(name, is_skill));
    }
    out
}

/// Scans `<lab_root>/.claude` and `user_claude_dir` (`~/.claude`) for skills
/// (`skills/<dir>/SKILL.md`) and commands (`commands/*.md`). The Lab's entries
/// win over the user's on a name clash. Unreadable folders are skipped.
pub fn scan_claude_commands(user_claude_dir: &Path, lab_root: &Path) -> Vec<SlashCommandInfo> {
    let mut out: Vec<SlashCommandInfo> = Vec::new();
    for base in [lab_root.join(".claude"), user_claude_dir.to_path_buf()] {
        for found in scan_skills(&base.join("skills"))
            .into_iter()
            .chain(scan_commands(&base.join("commands")))
        {
            if !out.iter().any(|c| c.name == found.name) {
                out.push(found);
            }
        }
    }
    out
}

/// Scans `agy` skills and workflows, highest precedence first:
/// - Lab workspace roots (`.agents`, `.agent`, `_agents`, `_agent`):
///   `skills/<dir>/SKILL.md`, enabled `plugins/*/skills/<dir>/SKILL.md`, and
///   deprecated `workflows/*.md`;
/// - `<home>/.gemini/config`: the same, plus `global_workflows/*.md`;
/// - `<home>/.agents/skills` (cross-tool user skills, below `~/.gemini`).
///
/// The first entry wins on a name clash. Unreadable folders are skipped.
pub fn scan_agy_commands(home: &Path, lab_root: &Path) -> Vec<SlashCommandInfo> {
    let gemini_config = home.join(".gemini/config");
    let mut overrides = read_agy_plugin_overrides(&gemini_config.join("settings.json"));
    // config.json takes precedence over settings.json if both specify a plugin.
    overrides.extend(read_agy_plugin_overrides(
        &gemini_config.join("config.json"),
    ));

    let mut found: Vec<SlashCommandInfo> = Vec::new();
    for root in [".agents", ".agent", "_agents", "_agent"] {
        let base = lab_root.join(root);
        found.extend(scan_skills(&base.join("skills")));
        found.extend(scan_agy_plugin_skills(&base.join("plugins"), &overrides));
        found.extend(scan_commands(&base.join("workflows")));
    }
    found.extend(scan_skills(&gemini_config.join("skills")));
    found.extend(scan_agy_plugin_skills(
        &gemini_config.join("plugins"),
        &overrides,
    ));
    found.extend(scan_commands(&gemini_config.join("global_workflows")));
    found.extend(scan_commands(&gemini_config.join("workflows")));
    found.extend(scan_skills(&home.join(".agents/skills")));

    let mut out: Vec<SlashCommandInfo> = Vec::new();
    for cmd in found {
        if !out.iter().any(|c| c.name == cmd.name) {
            out.push(cmd);
        }
    }
    out
}

fn read_agy_plugin_overrides(config_path: &Path) -> HashMap<String, bool> {
    let Some(text) = read_definition(config_path) else {
        return HashMap::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return HashMap::new();
    };
    let Some(plugins) = val.get("plugins").and_then(|v| v.as_object()) else {
        return HashMap::new();
    };
    plugins
        .iter()
        .filter_map(|(name, cfg)| {
            cfg.get("enabled")
                .and_then(|b| b.as_bool())
                .map(|enabled| (name.clone(), enabled))
        })
        .collect()
}

fn read_agy_plugin_manifest(plugin_dir: &Path) -> Option<serde_json::Value> {
    for rel in [
        "plugin.json",
        ".antigravity-plugin/plugin.json",
        ".gemini-plugin/plugin.json",
    ] {
        if let Some(text) = read_definition(&plugin_dir.join(rel)) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                return Some(val);
            }
        }
    }
    None
}

fn is_agy_plugin_enabled(
    plugin_dir: &Path,
    dir_name: &str,
    overrides: &HashMap<String, bool>,
) -> bool {
    if let Some(&enabled) = overrides.get(dir_name) {
        return enabled;
    }
    if let Some(manifest) = read_agy_plugin_manifest(plugin_dir) {
        if let Some(name) = manifest.get("name").and_then(|n| n.as_str()) {
            if let Some(&enabled) = overrides.get(name) {
                return enabled;
            }
        }
        if manifest.get("disabled").and_then(|b| b.as_bool()) == Some(true) {
            return false;
        }
    }
    true
}

fn scan_agy_plugin_skills(
    plugins_dir: &Path,
    overrides: &HashMap<String, bool>,
) -> Vec<SlashCommandInfo> {
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, std::path::PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            Some((name, path))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = Vec::new();
    for (dir_name, path) in dirs {
        if !is_agy_plugin_enabled(&path, &dir_name, overrides) {
            continue;
        }
        out.extend(scan_skills(&path.join("skills")));
    }
    out
}

pub(super) fn dir_paths(dir: &Path) -> Vec<PathBuf> {
    let log = |e: std::io::Error| tracing::warn!("Cannot scan {}: {e}", dir.display());
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.map_err(log).ok())
            .map(|entry| entry.path())
            .collect(),
        Err(e) => {
            if e.kind() != ErrorKind::NotFound {
                log(e);
            }
            Vec::new()
        }
    }
}

pub(super) fn scan_skills(dir: &Path) -> Vec<SlashCommandInfo> {
    let mut dirs: Vec<(String, PathBuf)> = dir_paths(dir)
        .into_iter()
        .filter_map(|path| Some((path.file_name()?.to_string_lossy().to_string(), path)))
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    dirs.into_iter()
        .filter_map(|(dir_name, path)| {
            let file = path.join("SKILL.md");
            let text = read_definition(&file)?;
            let front = parse_frontmatter(&text);
            let name = front
                .name
                .filter(|n| is_command_name(n))
                .or_else(|| is_command_name(&dir_name).then_some(dir_name))?;
            Some(SlashCommandInfo {
                name,
                description: front.description,
                is_skill: true,
            })
        })
        .collect()
}

fn scan_commands(dir: &Path) -> Vec<SlashCommandInfo> {
    let mut files: Vec<(String, PathBuf)> = dir_paths(dir)
        .into_iter()
        .filter_map(|path| {
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                return None;
            }
            let name = path.file_stem()?.to_string_lossy().to_string();
            is_command_name(&name).then_some((name, path))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
        .into_iter()
        .filter_map(|(name, path)| {
            let text = read_definition(&path)?;
            Some(SlashCommandInfo {
                name,
                description: parse_frontmatter(&text).description,
                is_skill: false,
            })
        })
        .collect()
}

pub(super) fn read_definition(path: &Path) -> Option<String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) => {
            if e.kind() != ErrorKind::NotFound {
                tracing::warn!("Cannot read {}: {e}", path.display());
            }
            return None;
        }
    };
    if !meta.is_file() || meta.len() > MAX_DEFINITION_BYTES {
        return None;
    }
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) => {
            tracing::debug!("Skipping unreadable command file {}: {e}", path.display());
            None
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Frontmatter {
    pub(super) name: Option<String>,
    description: Option<String>,
}

/// Reads `name` and `description` from a leading `---` YAML block (a UTF-8
/// BOM before it is allowed). Handles plain (also multi-line), quoted and
/// block (`>` / `|`) scalars; anything else is ignored.
pub(super) fn parse_frontmatter(text: &str) -> Frontmatter {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim) != Some("---") {
        return Frontmatter::default();
    }
    let block: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
    let value_of = |key: &str| -> Option<String> {
        let prefix = format!("{key}:");
        let idx = block.iter().position(|l| l.starts_with(&prefix))?;
        let raw = block[idx][prefix.len()..].trim();
        let continuation = || {
            block[idx + 1..]
                .iter()
                .take_while(|l| l.starts_with(' ') || l.starts_with('\t') || l.is_empty())
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
        };
        let value = if raw.is_empty() || raw.starts_with('>') || raw.starts_with('|') {
            continuation().join(" ")
        } else if raw.starts_with('"') || raw.starts_with('\'') {
            unquote(raw).to_string()
        } else {
            // A plain scalar may continue on more-indented lines.
            std::iter::once(raw)
                .chain(continuation())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let value: String = value.chars().take(MAX_DESCRIPTION_CHARS).collect();
        (!value.is_empty()).then_some(value)
    };
    Frontmatter {
        name: value_of("name"),
        description: value_of("description"),
    }
}

fn unquote(s: &str) -> &str {
    for q in ['"', '\''] {
        if let Some(inner) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmds(names: &[&str]) -> Vec<SlashCommandInfo> {
        names
            .iter()
            .map(|n| SlashCommandInfo::new(*n, true))
            .collect()
    }

    #[test]
    fn detects_known_command_with_arguments() {
        let known = cmds(&["review", "plan"]);
        assert_eq!(
            slash_invocation("/review src/app.rs", &known),
            Some("review")
        );
        assert_eq!(slash_invocation("  /plan", &known), Some("plan"));
    }

    #[test]
    fn unknown_name_is_plain_text_when_list_is_known() {
        let known = cmds(&["review"]);
        assert_eq!(slash_invocation("/reviews now", &known), None);
        assert_eq!(slash_invocation("please /review", &known), None);
    }

    #[test]
    fn paths_are_plain_text_when_list_is_empty() {
        assert_eq!(slash_invocation("/home/ty/x is broken", &[]), None);
        assert_eq!(slash_invocation("/ alone", &[]), None);
        assert_eq!(
            slash_invocation("/plugin:skill go", &[]),
            Some("plugin:skill")
        );
    }

    #[test]
    fn composer_query_stops_at_whitespace() {
        assert_eq!(composer_query("/rev"), Some("rev"));
        assert_eq!(composer_query("/"), Some(""));
        assert_eq!(composer_query("/review src"), None);
        assert_eq!(composer_query("hi /x"), None);
    }

    #[test]
    fn filter_ranks_prefix_then_plugin_suffix_then_substring() {
        let all = cmds(&["code-review", "review-pr", "acme:review", "plan"]);
        let names: Vec<&str> = filter_commands(&all, "Rev", 8)
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, vec!["review-pr", "acme:review", "code-review"]);
        assert_eq!(filter_commands(&all, "", 2).len(), 2);
    }

    #[test]
    fn init_line_lists_commands_and_skills_without_terminal_ones() {
        let init = serde_json::json!({
            "slash_commands": ["compact", "review", "doctor"],
            "skills": ["review", "acme:greet"],
            "terminal_slash_commands": ["doctor"]
        });
        let got = commands_from_init(&init);
        let names: Vec<(&str, bool)> = got.iter().map(|c| (c.name.as_str(), c.is_skill)).collect();
        assert_eq!(
            names,
            vec![("compact", false), ("review", true), ("acme:greet", true)]
        );
    }

    #[test]
    fn cli_list_replaces_names_and_keeps_scanned_descriptions() {
        let mut scanned = SlashCommandInfo::new("review", true);
        scanned.description = Some("Review code".into());
        let catalog = SlashCatalog::default().merged(&[scanned.clone()], false);
        let merged = catalog.merged(&cmds(&["review", "compact"]), true);
        assert!(merged.from_cli);
        assert_eq!(merged.commands.len(), 2);
        assert_eq!(
            merged.commands[0].description.as_deref(),
            Some("Review code")
        );
    }

    #[test]
    fn scan_after_cli_list_only_fills_descriptions() {
        let catalog = SlashCatalog::default().merged(&cmds(&["review"]), true);
        let mut scanned = SlashCommandInfo::new("review", true);
        scanned.description = Some("Review code".into());
        let extra = SlashCommandInfo::new("stale", true);
        let merged = catalog.merged(&[scanned, extra], false);
        assert_eq!(merged.commands.len(), 1);
        assert_eq!(
            merged.commands[0].description.as_deref(),
            Some("Review code")
        );
    }

    #[test]
    fn frontmatter_reads_plain_quoted_and_block_values() {
        let plain = "---\nname: greet\ndescription: Says hi\n---\nbody";
        assert_eq!(
            parse_frontmatter(plain),
            Frontmatter {
                name: Some("greet".into()),
                description: Some("Says hi".into())
            }
        );
        let quoted = "---\ndescription: \"Quoted: text\"\n---\n";
        assert_eq!(
            parse_frontmatter(quoted).description.as_deref(),
            Some("Quoted: text")
        );
        let block = "---\ndescription: >\n  First line\n  second line\nname: x\n---\n";
        assert_eq!(
            parse_frontmatter(block).description.as_deref(),
            Some("First line second line")
        );
        assert_eq!(parse_frontmatter("no frontmatter"), Frontmatter::default());
    }

    #[test]
    fn scan_reads_lab_and_user_folders_with_lab_first() {
        let root = std::env::temp_dir().join(format!("agentlab-slash-{}", uuid::Uuid::new_v4()));
        let user = root.join("user");
        let lab = root.join("lab");
        let write = |p: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        write(
            user.join("skills/greet/SKILL.md"),
            "---\ndescription: user greet\n---\n",
        );
        write(
            user.join("commands/deploy.md"),
            "---\ndescription: Deploy it\n---\n",
        );
        write(user.join("commands/notes.txt"), "ignored");
        write(
            lab.join(".claude/skills/greet/SKILL.md"),
            "---\ndescription: lab greet\n---\n",
        );

        let mut got = scan_claude_commands(&user, &lab);
        got.sort_by(|a, b| a.name.cmp(&b.name));
        std::fs::remove_dir_all(&root).ok();

        assert_eq!(got.len(), 2);
        assert_eq!(got[0].name, "deploy");
        assert!(!got[0].is_skill);
        assert_eq!(got[1].name, "greet");
        assert_eq!(got[1].description.as_deref(), Some("lab greet"));
    }

    #[test]
    fn scan_agy_reads_workspace_global_and_enabled_plugin_skills() {
        let root =
            std::env::temp_dir().join(format!("agentlab-agy-slash-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        let user = home.join(".gemini/config");
        let lab = root.join("lab");
        let write = |p: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };

        // Global skill + plugins (one enabled, one disabled via plugin.json,
        // one disabled via config.json, one re-enabled via config.json).
        write(
            user.join("skills/shared/SKILL.md"),
            "---\ndescription: global shared\n---\n",
        );
        write(
            user.join("skills/global-only/SKILL.md"),
            "---\nname: global-only\ndescription: >-\n  Global\n  skill\n---\n",
        );
        write(
            user.join("plugins/alpha/plugin.json"),
            r#"{"name":"alpha"}"#,
        );
        write(
            user.join("plugins/alpha/skills/alpha-skill/SKILL.md"),
            "---\ndescription: Alpha skill\n---\n",
        );
        write(
            user.join("plugins/beta/plugin.json"),
            r#"{"name":"beta","disabled":true}"#,
        );
        write(
            user.join("plugins/beta/skills/beta-skill/SKILL.md"),
            "---\ndescription: Disabled by manifest\n---\n",
        );
        write(
            user.join("plugins/gamma/plugin.json"),
            r#"{"name":"gamma"}"#,
        );
        write(
            user.join("plugins/gamma/skills/gamma-skill/SKILL.md"),
            "---\ndescription: Disabled by config\n---\n",
        );
        write(
            user.join("plugins/delta/plugin.json"),
            r#"{"name":"delta","disabled":true}"#,
        );
        write(
            user.join("plugins/delta/skills/delta-skill/SKILL.md"),
            "---\ndescription: Re-enabled by config\n---\n",
        );
        write(
            user.join("plugins/epsilon/.antigravity-plugin/plugin.json"),
            r#"{"name":"epsilon","disabled":true}"#,
        );
        write(
            user.join("plugins/epsilon/skills/epsilon-skill/SKILL.md"),
            "---\ndescription: Disabled via .antigravity-plugin manifest\n---\n",
        );
        write(
            user.join("config.json"),
            r#"{"plugins":{"gamma":{"enabled":false},"delta":{"enabled":true}}}"#,
        );

        #[cfg(unix)]
        {
            let target = root.join("external-skill");
            write(
                target.join("SKILL.md"),
                "---\ndescription: Linked skill\n---\n",
            );
            std::os::unix::fs::symlink(&target, user.join("skills/linked-skill")).unwrap();
        }

        // Workspace .agent skill overrides global skill of the same name.
        write(
            lab.join(".agent/skills/shared/SKILL.md"),
            "---\ndescription: workspace shared\n---\n",
        );
        // Workspace .agents skill wins over .agent on a clash.
        write(
            lab.join(".agents/skills/ws-only/SKILL.md"),
            "---\ndescription: from .agents\n---\n",
        );
        write(
            lab.join(".agent/skills/ws-only/SKILL.md"),
            "---\ndescription: from .agent\n---\n",
        );

        // Deprecated workflows and cross-tool `~/.agents/skills` also count;
        // `~/.gemini` wins over `~/.agents` on a clash.
        write(
            lab.join(".agents/workflows/ship.md"),
            "---\ndescription: Ship it\n---\n",
        );
        write(
            user.join("global_workflows/tidy.md"),
            "---\ndescription: Tidy up\n---\n",
        );
        write(
            home.join(".agents/skills/cross/SKILL.md"),
            "---\ndescription: Cross-tool\n---\n",
        );
        write(
            home.join(".agents/skills/shared/SKILL.md"),
            "---\ndescription: loses to gemini\n---\n",
        );

        let mut got = scan_agy_commands(&home, &lab);
        got.sort_by(|a, b| a.name.cmp(&b.name));
        std::fs::remove_dir_all(&root).ok();

        let summary: Vec<(&str, Option<&str>)> = got
            .iter()
            .map(|c| (c.name.as_str(), c.description.as_deref()))
            .collect();
        let mut expected = vec![
            ("alpha-skill", Some("Alpha skill")),
            ("cross", Some("Cross-tool")),
            ("delta-skill", Some("Re-enabled by config")),
            ("global-only", Some("Global skill")),
            ("shared", Some("workspace shared")),
            ("ship", Some("Ship it")),
            ("tidy", Some("Tidy up")),
            ("ws-only", Some("from .agents")),
        ];
        #[cfg(unix)]
        {
            expected.push(("linked-skill", Some("Linked skill")));
            expected.sort_by_key(|(name, _)| *name);
        }
        assert_eq!(summary, expected);
        let workflows: Vec<&str> = got
            .iter()
            .filter(|c| !c.is_skill)
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(workflows, vec!["ship", "tidy"]);
    }

    #[test]
    fn frontmatter_skips_bom_and_joins_multiline_plain_scalars() {
        let bom = "\u{feff}---\nname: greet\ndescription: Says hi\n---\n";
        assert_eq!(parse_frontmatter(bom).name.as_deref(), Some("greet"));
        let multi = "---\ndescription: Runs checks\n  across files\nname: x\n---\n";
        assert_eq!(
            parse_frontmatter(multi).description.as_deref(),
            Some("Runs checks across files")
        );
        let colon = "---\ndescription: Runs checks: formatters and linters.\n---\n";
        assert_eq!(
            parse_frontmatter(colon).description.as_deref(),
            Some("Runs checks: formatters and linters.")
        );
    }

    #[test]
    fn command_files_with_invalid_names_are_skipped() {
        let root = std::env::temp_dir().join(format!("agentlab-cmd-{}", uuid::Uuid::new_v4()));
        let dir = root.join("commands");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["ok-name.md", "has space.md", ".hidden.md", "-dash.md"] {
            std::fs::write(dir.join(name), "body").unwrap();
        }
        let got = scan_commands(&dir);
        std::fs::remove_dir_all(&root).ok();
        let names: Vec<&str> = got.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["ok-name"]);
    }
}
