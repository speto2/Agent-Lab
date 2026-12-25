use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::db::Store;
use crate::model::{backtick_names, CapabilityCatalog, CapabilityState};
use crate::runtime::slash::{dir_paths, parse_frontmatter, read_definition, scan_claude_commands};

const UNMANAGED_PLUGIN_SOURCES: [&str; 2] = ["@builtin", "@inline"];

pub fn catalog_from_init(init: &Value) -> CapabilityCatalog {
    let items = |key: &str| {
        init.get(key)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    };
    let field = |key: &str, name: &str| -> BTreeSet<String> {
        items(key)
            .iter()
            .filter_map(|item| item.get(name)?.as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    };
    let strings = |key: &str| -> BTreeSet<String> {
        items(key)
            .iter()
            .filter_map(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    };
    CapabilityCatalog {
        skills: strings("skills"),
        plugins: field("plugins", "source")
            .into_iter()
            .filter(|id| !UNMANAGED_PLUGIN_SOURCES.iter().any(|s| id.ends_with(s)))
            .collect(),
        subagents: strings("agents")
            .into_iter()
            .filter(|name| is_deniable_agent(name))
            .collect(),
        mcp_servers: field("mcp_servers", "name"),
        rule_referenced: BTreeSet::new(),
    }
}

pub fn scan_capabilities(user_claude_dir: &Path, lab_roots: &[PathBuf]) -> CapabilityCatalog {
    let user_only = [user_claude_dir.to_path_buf()];
    let roots = if lab_roots.is_empty() {
        &user_only[..]
    } else {
        lab_roots
    };
    let skills = roots
        .iter()
        .flat_map(|root| scan_claude_commands(user_claude_dir, root))
        .map(|command| command.name)
        .collect();
    let mut subagents = scan_agent_names(&user_claude_dir.join("agents"));
    for root in lab_roots {
        subagents.extend(scan_agent_names(&root.join(".claude/agents")));
    }
    CapabilityCatalog {
        skills,
        subagents,
        ..CapabilityCatalog::default()
    }
}

pub fn read_rule_mentions(user_claude_dir: &Path) -> Option<BTreeSet<String>> {
    let path = user_claude_dir.join("CLAUDE.md");
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(backtick_names(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(BTreeSet::new()),
        Err(e) => {
            tracing::warn!("Cannot read {}: {e}", path.display());
            None
        }
    }
}

pub fn load_capability_state(store: &Store) -> CapabilityState {
    let mut load_problems = Vec::new();
    let profiles = store.load_capability_profiles().unwrap_or_else(|e| {
        tracing::error!("Failed to load capability profiles; agents load everything: {e}");
        load_problems.push(format!(
            "The saved profiles cannot be loaded, so every agent loads everything: {e}"
        ));
        Vec::new()
    });
    let catalog = store.load_capability_catalog().unwrap_or_else(|e| {
        tracing::error!("Failed to load the capability catalog; starting empty: {e}");
        load_problems.push(format!(
            "The saved list of known items could not be read. Scans and Claude turns fill it \
             again; until then, profiles leave out less: {e}"
        ));
        CapabilityCatalog::default()
    });
    CapabilityState {
        profiles,
        catalog,
        load_problems,
        save_problem: None,
    }
}

fn scan_agent_names(dir: &Path) -> BTreeSet<String> {
    dir_paths(dir)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .filter_map(|path| parse_frontmatter(&read_definition(&path)?).name)
        .filter(|name| is_deniable_agent(name))
        .collect()
}

fn is_deniable_agent(name: &str) -> bool {
    !name.is_empty() && !name.contains(['(', ')'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CapabilityProfile;
    use std::path::PathBuf;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    struct TempTree(PathBuf);

    impl TempTree {
        fn new(files: &[(&str, &str)]) -> Self {
            let root =
                std::env::temp_dir().join(format!("agent-lab-caps-{}", uuid::Uuid::new_v4()));
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self(root)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn init_lists_skills_agents_servers_and_marketplace_plugins() {
        let init = serde_json::json!({
            "skills": ["caveman", "ecc:plan"],
            "slash_commands": ["compact"],
            "agents": ["Explore", "git-preflight", "", "odd(name)"],
            "mcp_servers": [
                {"name": "claude.ai Gmail", "status": "needs-auth"},
                {"name": "context7", "status": "connected"},
                {"status": "nameless"}
            ],
            "plugins": [
                {"name": "ecc", "path": "/p", "source": "ecc@ecc"},
                {"name": "core", "path": "/p", "source": "core@builtin"},
                {"name": "local", "path": "/p", "source": "local@inline"},
                {"name": "old", "path": "/p"}
            ]
        });
        let found = catalog_from_init(&init);
        assert_eq!(found.skills, set(&["caveman", "ecc:plan"]));
        assert_eq!(found.subagents, set(&["Explore", "git-preflight"]));
        assert_eq!(found.mcp_servers, set(&["claude.ai Gmail", "context7"]));
        assert_eq!(found.plugins, set(&["ecc@ecc"]));
        assert!(catalog_from_init(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn scan_reads_skills_commands_and_agent_names_from_user_and_labs() {
        let tree = TempTree::new(&[
            ("home/skills/caveman/SKILL.md", "---\nname: caveman\n---\n"),
            ("home/commands/pr.md", "Open a PR"),
            ("home/agents/file-a.md", "---\nname: git-preflight\n---\n"),
            ("home/agents/no-name.md", "Just text"),
            ("home/agents/notes.txt", "---\nname: not-markdown\n---\n"),
            ("lab/.claude/agents/b.md", "---\nname: \"lab-agent\"\n---\n"),
            (
                "lab/.claude/skills/lab-skill/SKILL.md",
                "---\nname: lab-skill\n---\n",
            ),
        ]);
        std::fs::write(tree.0.join("home/agents/broken.md"), [0xff, 0xfe, 0x00]).unwrap();

        let found = scan_capabilities(&tree.0.join("home"), &[tree.0.join("lab")]);

        assert_eq!(found.skills, set(&["caveman", "lab-skill", "pr"]));
        assert_eq!(found.subagents, set(&["git-preflight", "lab-agent"]));
        assert!(found.plugins.is_empty() && found.mcp_servers.is_empty());
    }

    #[test]
    fn scan_of_missing_folders_finds_nothing() {
        let nowhere = std::env::temp_dir().join("agent-lab-caps-missing");
        assert!(scan_capabilities(&nowhere, &[nowhere.join("lab")]).is_empty());
        assert_eq!(read_rule_mentions(&nowhere), Some(BTreeSet::new()));
    }

    #[test]
    fn rule_mentions_come_from_the_global_claude_md() {
        let tree = TempTree::new(&[("CLAUDE.md", "Invoke the `caveman` skill, then `/pr`.")]);
        assert_eq!(read_rule_mentions(&tree.0), Some(set(&["caveman", "pr"])));
    }

    #[test]
    fn an_unreadable_claude_md_is_not_the_same_as_no_mentions() {
        let tree = TempTree::new(&[("CLAUDE.md/keep", "")]);
        assert_eq!(read_rule_mentions(&tree.0), None);
    }

    #[test]
    fn a_broken_catalog_setting_loads_as_an_empty_catalog_with_the_profiles() {
        let store = Store::open_in_memory().unwrap();
        let profile = CapabilityProfile::new("Lean");
        store.upsert_capability_profile(&profile).unwrap();
        store
            .set_setting(crate::db::CAPABILITY_CATALOG_KEY, "{oops")
            .unwrap();
        let state = load_capability_state(&store);
        assert_eq!(state.profiles, vec![profile]);
        assert!(state.catalog.is_empty());
        assert_eq!(state.load_problems.len(), 1, "{:?}", state.load_problems);
        assert!(state.load_problems[0].contains("known items"));
    }

    #[test]
    fn profiles_that_cannot_be_loaded_are_reported() {
        let dir = TempTree::new(&[("keep", "")]);
        let db_path = dir.0.join("agent_lab.db");
        let store = Store::open(&db_path).unwrap();
        assert!(load_capability_state(&store).load_problems.is_empty());
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .execute("DROP TABLE capability_profiles", [])
            .unwrap();
        let state = load_capability_state(&store);
        assert_eq!(state.load_problems.len(), 1, "{:?}", state.load_problems);
        assert!(state.load_problems[0].contains("profiles"));
    }

    #[derive(Clone, Default)]
    struct LogBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn logs_of_a_scan(user_claude_dir: &Path) -> String {
        let buffer = LogBuffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || scan_capabilities(user_claude_dir, &[]));
        let bytes = buffer.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_folder_that_cannot_be_scanned_is_logged_but_a_missing_one_is_not() {
        let broken = TempTree::new(&[("skills", ""), ("commands", ""), ("agents", "")]);
        let logs = logs_of_a_scan(&broken.0);
        for folder in ["skills", "commands", "agents"] {
            let path = broken.0.join(folder);
            assert!(
                logs.contains(&format!("Cannot scan {}", path.display())),
                "{logs}"
            );
        }
        assert_eq!(logs_of_a_scan(&broken.0.join("missing")), "");
    }
}
