//! Slash commands and skills for Claude agents' chat panels.
//!
//! `claude -p` expands `/name args` itself when the prompt starts with the
//! command, so the app only has to (1) know which names exist, for the
//! composer's suggestion list, and (2) send such a prompt unchanged, without
//! the feedback or snapshot headers it normally puts in front of a prompt.
//!
//! Names come from two places: the `system/init` line of every `claude`
//! stream (`slash_commands` + `skills`, authoritative) and a scan of the skill
//! and command folders (`~/.claude` and the Lab's `.claude`), which is
//! available before the first turn and supplies descriptions.

use std::path::Path;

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

fn scan_skills(dir: &Path) -> Vec<SlashCommandInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file = entry.path().join("SKILL.md");
            let text = read_definition(&file)?;
            let front = parse_frontmatter(&text);
            let dir_name = entry.file_name().to_string_lossy().to_string();
            let name = front
                .name
                .filter(|n| is_command_name(n))
                .unwrap_or(dir_name);
            Some(SlashCommandInfo {
                name,
                description: front.description,
                is_skill: true,
            })
        })
        .collect()
}

fn scan_commands(dir: &Path) -> Vec<SlashCommandInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                return None;
            }
            let name = path.file_stem()?.to_string_lossy().to_string();
            let text = read_definition(&path)?;
            Some(SlashCommandInfo {
                name,
                description: parse_frontmatter(&text).description,
                is_skill: false,
            })
        })
        .collect()
}

fn read_definition(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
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
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
}

/// Reads `name` and `description` from a leading `---` YAML block. Handles
/// plain, quoted and block (`>` / `|`) scalars; anything else is ignored.
fn parse_frontmatter(text: &str) -> Frontmatter {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Frontmatter::default();
    }
    let block: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
    let value_of = |key: &str| -> Option<String> {
        let prefix = format!("{key}:");
        let idx = block.iter().position(|l| l.starts_with(&prefix))?;
        let raw = block[idx][prefix.len()..].trim();
        let value = if raw.is_empty() || raw.starts_with('>') || raw.starts_with('|') {
            block[idx + 1..]
                .iter()
                .take_while(|l| l.starts_with(' ') || l.starts_with('\t') || l.is_empty())
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            unquote(raw).to_string()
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
}
