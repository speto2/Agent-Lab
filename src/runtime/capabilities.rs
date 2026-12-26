mod rule_mentions;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::db::Store;
use crate::model::{
    AgyCapabilityCatalog, AgyPluginInfo, CapabilityCatalog, CapabilityLimits, CapabilityState,
};
use crate::runtime::slash::{
    dir_paths, parse_frontmatter, read_definition, scan_claude_commands, scan_skills,
};

pub use rule_mentions::read_rule_mentions;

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

pub fn scan_agy_standalone_skills(home: &Path, lab_roots: &[PathBuf]) -> BTreeSet<String> {
    let mut skills = BTreeSet::new();
    for lab_root in lab_roots {
        for root in [".agents", ".agent", "_agents", "_agent"] {
            skills.extend(
                scan_skills(&lab_root.join(root).join("skills"))
                    .into_iter()
                    .map(|c| c.name),
            );
        }
    }
    skills.extend(
        scan_skills(&home.join(".gemini/config/skills"))
            .into_iter()
            .map(|c| c.name),
    );
    skills.extend(
        scan_skills(&home.join(".agents/skills"))
            .into_iter()
            .map(|c| c.name),
    );
    skills
}

pub fn parse_agy_plugin_list_json(raw: &str) -> BTreeMap<String, AgyPluginInfo> {
    let items = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(items)) => items,
        Ok(_) => {
            tracing::warn!("Unexpected non-array JSON from `agy plugin list --json`");
            return BTreeMap::new();
        }
        Err(e) => {
            tracing::warn!("Failed to parse `agy plugin list --json`: {e}");
            return BTreeMap::new();
        }
    };
    let strings = |obj: &Value, key: &str| -> BTreeSet<String> {
        obj.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut plugins = BTreeMap::new();
    for item in items {
        if item.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        plugins.insert(
            name.to_string(),
            AgyPluginInfo {
                skills: strings(&item, "skills"),
                rules: strings(&item, "rules"),
                hooks: strings(&item, "hooks"),
                mcp_servers: strings(&item, "mcpServers"),
            },
        );
    }
    plugins
}

pub fn default_agy_profile_root_from(data_dir: Option<&Path>) -> PathBuf {
    data_dir
        .map(|d| d.join("agy-profiles"))
        .unwrap_or_else(|| PathBuf::from(".agent_lab_agy_profiles"))
}

pub fn default_agy_profile_root() -> PathBuf {
    let dirs = ProjectDirs::from("dev", "agent-lab", "AgentLab");
    default_agy_profile_root_from(dirs.as_ref().map(|d| d.data_local_dir()))
}

pub fn agy_profile_root_for(overseer_root: &Path) -> PathBuf {
    match overseer_root.file_name().and_then(|n| n.to_str()) {
        Some("overseer") => overseer_root.with_file_name("agy-profiles"),
        Some(".agent_lab_overseer") => overseer_root.with_file_name(".agent_lab_agy_profiles"),
        _ => overseer_root.join("agy-profiles"),
    }
}

pub fn agy_profile_dir_path(root: &Path, agent_id: Uuid) -> PathBuf {
    root.join(agent_id.to_string())
}

fn reject_if_symlink(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            tracing::warn!(
                path = %path.display(),
                "Refusing to follow or delete symlinked agy profile path"
            );
            Err(format!("Refusing symlinked path {}", path.display()))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to inspect {}: {e}", path.display())),
    }
}

pub fn remove_agy_profile_dir(root: &Path, agent_id: Uuid) {
    if reject_if_symlink(root).is_err() {
        return;
    }
    let dir = agy_profile_dir_path(root, agent_id);
    if reject_if_symlink(&dir).is_err() {
        return;
    }
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(
            agent_id = %agent_id,
            path = %dir.display(),
            "Failed to remove agy profile folder: {e}"
        ),
    }
}

pub fn prepare_agy_profile_dir(
    root: &Path,
    agent_id: Uuid,
    limits: &CapabilityLimits,
) -> Result<Option<PathBuf>, String> {
    if limits.plugins.is_empty() && limits.skills.is_empty() {
        remove_agy_profile_dir(root, agent_id);
        return Ok(None);
    }
    reject_if_symlink(root)?;
    let dir = agy_profile_dir_path(root, agent_id);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            std::fs::remove_file(&dir)
                .map_err(|e| format!("Failed to unlink {}: {e}", dir.display()))?;
        }
        Ok(meta) if meta.is_dir() => {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| format!("Failed to reset {}: {e}", dir.display()))?;
        }
        Ok(_) => {
            std::fs::remove_file(&dir)
                .map_err(|e| format!("Failed to remove {}: {e}", dir.display()))?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Failed to inspect {}: {e}", dir.display())),
    }
    let agents_dir = dir.join(".agents");
    if let Err(e) = std::fs::create_dir_all(&agents_dir) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("Failed to create {}: {e}", agents_dir.display()));
    }
    if !limits.plugins.is_empty() {
        let path = agents_dir.join("plugins.json");
        let body = json!({ "exclude": limits.plugins }).to_string();
        if let Err(e) = std::fs::write(&path, body) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("Failed to write {}: {e}", path.display()));
        }
    }
    if !limits.skills.is_empty() {
        let path = agents_dir.join("skills.json");
        let body = json!({ "exclude": limits.skills }).to_string();
        if let Err(e) = std::fs::write(&path, body) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("Failed to write {}: {e}", path.display()));
        }
    }
    Ok(Some(dir))
}

pub fn sweep_agy_profile_dirs(root: &Path, keep_agent_ids: &HashSet<Uuid>) {
    if reject_if_symlink(root).is_err() {
        return;
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(e) => {
            tracing::warn!(path = %root.display(), "Failed to sweep agy profile folders: {e}");
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let keep = name
            .to_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .is_some_and(|id| keep_agent_ids.contains(&id));
        if keep {
            continue;
        }
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    "Failed to inspect agy profile entry during sweep: {e}"
                );
                continue;
            }
        };
        if file_type.is_symlink() {
            tracing::warn!(
                path = %path.display(),
                "Refusing to delete symlinked entry in agy profile folder"
            );
            continue;
        }
        let res = if file_type.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = res {
            tracing::warn!(
                path = %path.display(),
                "Failed to remove leftover agy profile entry: {e}"
            );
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
    let agy_catalog = store.load_agy_capability_catalog().unwrap_or_else(|e| {
        tracing::error!("Failed to load the agy capability catalog; starting empty: {e}");
        load_problems.push(format!(
            "The saved list of known agy items could not be read. Scans fill it again; \
             until then, agy profiles leave out less: {e}"
        ));
        AgyCapabilityCatalog::default()
    });
    CapabilityState {
        profiles,
        catalog,
        agy_catalog,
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

    pub(super) fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    pub(super) struct TempTree(pub(super) PathBuf);

    impl TempTree {
        pub(super) fn new(files: &[(&str, &str)]) -> Self {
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

    pub(super) fn logs_of(action: impl FnOnce()) -> String {
        let buffer = LogBuffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, action);
        let bytes = buffer.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    fn logs_of_a_scan(user_claude_dir: &Path) -> String {
        logs_of(|| {
            scan_capabilities(user_claude_dir, &[]);
        })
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

    #[test]
    fn parse_agy_plugin_list_reads_enabled_plugins_and_skips_disabled() {
        let raw = r#"[
            {
                "name": "agy-fast",
                "enabled": true,
                "rules": ["AGENTS.md"],
                "mcpServers": ["fast"],
                "hooks": ["agy-fast-snapshot"]
            },
            {
                "name": "disabled-one",
                "enabled": false,
                "skills": ["should-not-appear"]
            },
            {
                "name": "ponytail",
                "enabled": true,
                "skills": ["ponytail", "ponytail-review"]
            }
        ]"#;
        let plugins = parse_agy_plugin_list_json(raw);
        assert_eq!(plugins.len(), 2);
        assert!(!plugins.contains_key("disabled-one"));
        let fast = &plugins["agy-fast"];
        assert_eq!(fast.rules, set(&["AGENTS.md"]));
        assert_eq!(fast.mcp_servers, set(&["fast"]));
        assert_eq!(fast.hooks, set(&["agy-fast-snapshot"]));
        assert_eq!(
            plugins["ponytail"].skills,
            set(&["ponytail", "ponytail-review"])
        );
        assert!(parse_agy_plugin_list_json("not json").is_empty());
        let bad_logs = logs_of(|| {
            assert!(parse_agy_plugin_list_json("not json").is_empty());
        });
        assert!(
            bad_logs.contains("Failed to parse `agy plugin list --json`"),
            "{bad_logs}"
        );
    }

    #[test]
    fn prepare_agy_profile_dir_resets_folder_and_writes_excludes() {
        let tree = TempTree::new(&[("keep", "")]);
        let root = tree.0.join("profiles");
        let agent_id = Uuid::new_v4();
        let limits = CapabilityLimits {
            skills: set(&["icm-architect"]),
            plugins: set(&["ponytail"]),
            ..CapabilityLimits::default()
        };

        let dir = prepare_agy_profile_dir(&root, agent_id, &limits)
            .unwrap()
            .expect("profile dir");
        assert!(dir.join(".agents/plugins.json").is_file());
        assert!(dir.join(".agents/skills.json").is_file());

        std::fs::write(dir.join("agent-wrote-this.txt"), "hi").unwrap();
        std::fs::create_dir_all(dir.join("subdir")).unwrap();
        std::fs::write(dir.join("subdir/nested.txt"), "nested").unwrap();
        std::fs::write(dir.join(".agents/extra.json"), "{}").unwrap();

        let dir2 = prepare_agy_profile_dir(&root, agent_id, &limits)
            .unwrap()
            .expect("profile dir");
        assert_eq!(dir, dir2);
        assert!(!dir.join("agent-wrote-this.txt").exists());
        assert!(!dir.join("subdir").exists());
        assert!(!dir.join(".agents/extra.json").exists());
        let plugins_json: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join(".agents/plugins.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(plugins_json, json!({ "exclude": ["ponytail"] }));
        let skills_json: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join(".agents/skills.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(skills_json, json!({ "exclude": ["icm-architect"] }));

        let mcp_only = CapabilityLimits {
            mcp_servers: set(&["context7"]),
            ..CapabilityLimits::default()
        };
        assert_eq!(
            prepare_agy_profile_dir(&root, agent_id, &mcp_only).unwrap(),
            None
        );
        assert!(!dir.exists());
    }

    #[test]
    fn sweep_agy_profile_dirs_keeps_only_active_agents() {
        let tree = TempTree::new(&[("keep", "")]);
        let root = tree.0.join("profiles");
        let keep_id = Uuid::new_v4();
        let drop_id = Uuid::new_v4();
        std::fs::create_dir_all(root.join(keep_id.to_string())).unwrap();
        std::fs::create_dir_all(root.join(drop_id.to_string())).unwrap();
        std::fs::create_dir_all(root.join("stray-dir")).unwrap();

        let keep: HashSet<Uuid> = [keep_id].into_iter().collect();
        sweep_agy_profile_dirs(&root, &keep);

        assert!(root.join(keep_id.to_string()).exists());
        assert!(!root.join(drop_id.to_string()).exists());
        assert!(!root.join("stray-dir").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_profile_root_and_entries_are_refused_without_deleting_targets() {
        let tree = TempTree::new(&[
            ("real_target/keep.txt", "do not delete"),
            ("entry_target/keep.txt", "do not delete"),
        ]);
        let real_target = tree.0.join("real_target");
        let entry_target = tree.0.join("entry_target");
        let symlink_root = tree.0.join("symlink_root");
        std::os::unix::fs::symlink(&real_target, &symlink_root).unwrap();

        sweep_agy_profile_dirs(&symlink_root, &HashSet::new());
        assert!(real_target.join("keep.txt").exists());

        let agent_id = Uuid::new_v4();
        let limits = CapabilityLimits {
            plugins: set(&["ponytail"]),
            ..CapabilityLimits::default()
        };
        assert!(prepare_agy_profile_dir(&symlink_root, agent_id, &limits).is_err());
        assert!(real_target.join("keep.txt").exists());

        let real_root = tree.0.join("real_root");
        std::fs::create_dir_all(&real_root).unwrap();
        let linked_entry = real_root.join(agent_id.to_string());
        std::os::unix::fs::symlink(&entry_target, &linked_entry).unwrap();

        sweep_agy_profile_dirs(&real_root, &HashSet::new());
        assert!(entry_target.join("keep.txt").exists());
        assert!(linked_entry.symlink_metadata().is_ok());

        remove_agy_profile_dir(&real_root, agent_id);
        assert!(entry_target.join("keep.txt").exists());
        assert!(linked_entry.symlink_metadata().is_ok());

        let mcp_only = CapabilityLimits {
            mcp_servers: set(&["context7"]),
            ..CapabilityLimits::default()
        };
        assert_eq!(
            prepare_agy_profile_dir(&symlink_root, agent_id, &mcp_only).unwrap(),
            None
        );
        assert!(real_target.join("keep.txt").exists());
        assert_eq!(
            prepare_agy_profile_dir(&real_root, agent_id, &mcp_only).unwrap(),
            None
        );
        assert!(entry_target.join("keep.txt").exists());

        let rebuilt = prepare_agy_profile_dir(&real_root, agent_id, &limits)
            .unwrap()
            .expect("rebuilt profile dir");
        assert_eq!(rebuilt, linked_entry);
        assert!(!rebuilt.symlink_metadata().unwrap().file_type().is_symlink());
        assert!(rebuilt.join(".agents/plugins.json").is_file());
        assert!(entry_target.join("keep.txt").exists());
    }

    #[test]
    fn agy_profile_root_matches_default_with_and_without_home_dir() {
        let data = Path::new("/tmp/agent-lab-fake-data");
        assert_eq!(
            agy_profile_root_for(&data.join("overseer")),
            default_agy_profile_root_from(Some(data))
        );
        assert_eq!(
            agy_profile_root_for(Path::new(".agent_lab_overseer")),
            default_agy_profile_root_from(None)
        );
        assert_eq!(
            agy_profile_root_for(Path::new("/tmp/custom-test-root")),
            PathBuf::from("/tmp/custom-test-root/agy-profiles")
        );
    }
}
