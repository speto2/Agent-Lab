//! Overseer: knowledge pack, snapshots, action protocol, executor and auto-watch.

use agent_lab::model::{
    AgentConfig, AgentStatus, ChatMessage, Lab, LabLink, LinkKind, MessageRole, Provider, Workflow,
};
use agent_lab::overseer::knowledge::{
    compose_overseer_prompt, effective_system_prompt, write_command_lab_files, ENV_OVERSEER_PACK,
    LAB_OVERSEER_PACK, MEMORY_FILE,
};
use agent_lab::overseer::snapshot::{
    build_env_snapshot, build_lab_snapshot, SnapshotInput, SNAPSHOT_MAX_BYTES, TRUNCATION_MARKER,
};
use std::collections::HashMap;
use std::path::PathBuf;
use uuid::Uuid;

struct World {
    labs: Vec<Lab>,
    agents: Vec<AgentConfig>,
    statuses: HashMap<Uuid, AgentStatus>,
    links: Vec<LabLink>,
    workflows: Vec<Workflow>,
    messages: HashMap<Uuid, Vec<ChatMessage>>,
}

impl World {
    fn input(&self) -> SnapshotInput<'_> {
        SnapshotInput {
            labs: &self.labs,
            agents: &self.agents,
            statuses: &self.statuses,
            links: &self.links,
            workflows: &self.workflows,
            messages: &self.messages,
            scheduler_enabled: true,
            theme_name: "Phosphor CRT",
            auto_watch_default: true,
            memory: "- user likes short answers",
        }
    }
}

fn world() -> World {
    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [0.0, 0.0]);
    let a = Lab::new("Backend", PathBuf::from("/tmp/backend"), [600.0, 0.0]);
    let mut b = Lab::new("Frontend", PathBuf::from("/tmp/frontend"), [1200.0, 0.0]);
    b.auto_watch = Some(false);
    let eo = AgentConfig::new_env_overseer(cmd.id, Provider::Claude);
    let lo_a = AgentConfig::new_lab_overseer(a.id, Provider::Claude);
    let builder = AgentConfig::new(a.id, "Builder", "Code", Provider::Claude);
    let designer = AgentConfig::new(b.id, "Designer", "UI", Provider::Agy);
    let mut statuses = HashMap::new();
    statuses.insert(builder.id, AgentStatus::Thinking);
    statuses.insert(designer.id, AgentStatus::Error("boom".into()));
    let mut messages = HashMap::new();
    messages.insert(
        builder.id,
        vec![ChatMessage::new(
            builder.id,
            MessageRole::Assistant,
            "Refactored the parser module",
        )],
    );
    let link = LabLink::new(b.id, a.id, LinkKind::Manual, "API", true);
    let mut wf = Workflow::new("Nightly");
    wf.lab_id = Some(a.id);
    World {
        labs: vec![cmd, a, b],
        agents: vec![eo, lo_a, builder, designer],
        statuses,
        links: vec![link],
        workflows: vec![wf],
        messages,
    }
}

// --- Phase 2: knowledge pack and snapshots ---

#[test]
fn env_snapshot_lists_labs_agents_links_workflows_and_settings() {
    let w = world();
    let s = build_env_snapshot(&w.input());
    for needle in [
        "Command Lab",
        "Backend",
        "Frontend",
        "Builder",
        "Designer",
        "lab_overseer",
        "env_overseer",
        "claude",
        "agy",
        "Thinking",
        "Error",
        "Frontend -> Backend",
        "Nightly",
        "Scheduler: on",
        "Theme: Phosphor CRT",
        "Auto-watch default: on",
        "auto-watch off",
        "user likes short answers",
    ] {
        assert!(s.contains(needle), "snapshot is missing {needle:?}:\n{s}");
    }
    assert!(s.contains(&w.agents[2].id.to_string()), "ids are listed");
}

#[test]
fn lab_snapshot_shows_only_its_own_lab_with_worker_status_and_last_message() {
    let w = world();
    let backend = w.labs[1].id;
    let s = build_lab_snapshot(backend, &w.input());
    assert!(s.contains("Backend"));
    assert!(s.contains("Builder"));
    assert!(s.contains("Thinking"));
    assert!(s.contains("Refactored the parser module"));
    for other in ["Frontend", "Designer", "Command Lab", "Nightly"] {
        assert!(!s.contains(other), "LO snapshot leaks {other:?}:\n{s}");
    }
}

#[test]
fn snapshots_are_capped_with_a_truncation_marker() {
    let mut w = world();
    let backend = w.labs[1].id;
    for i in 0..400 {
        w.agents.push(AgentConfig::new(
            backend,
            format!("Worker number {i} with a long name"),
            "role",
            Provider::Agy,
        ));
    }
    for s in [
        build_env_snapshot(&w.input()),
        build_lab_snapshot(backend, &w.input()),
    ] {
        assert!(s.len() <= SNAPSHOT_MAX_BYTES, "len {}", s.len());
        assert!(s.ends_with(TRUNCATION_MARKER));
    }
    // Multi-byte text is cut on a char boundary (would panic otherwise).
    let mut w = world();
    w.messages.insert(
        w.agents[2].id,
        vec![ChatMessage::new(w.agents[2].id, MessageRole::Assistant, "é".repeat(9000))],
    );
    let _ = build_lab_snapshot(backend, &w.input());
}

#[test]
fn command_lab_files_are_written_and_memory_is_never_overwritten() {
    let root = std::env::temp_dir().join(format!("agent-lab-pack-{}", Uuid::new_v4()));
    write_command_lab_files(&root).unwrap();
    let claude_md = std::fs::read_to_string(root.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("Environment Overseer"));
    assert!(claude_md.contains("agentlab-actions"));
    let skill = std::fs::read_to_string(root.join(".claude/skills/agent-lab/SKILL.md")).unwrap();
    assert!(skill.starts_with("---\nname: agent-lab\n"));
    assert!(skill.contains("SendTask"));
    assert_eq!(std::fs::read_to_string(root.join(MEMORY_FILE)).unwrap(), "");

    // Generated files are refreshed; memory is kept.
    std::fs::write(root.join("CLAUDE.md"), "stale").unwrap();
    std::fs::write(root.join(MEMORY_FILE), "- keep me\n").unwrap();
    write_command_lab_files(&root).unwrap();
    assert_ne!(std::fs::read_to_string(root.join("CLAUDE.md")).unwrap(), "stale");
    assert_eq!(
        std::fs::read_to_string(root.join(MEMORY_FILE)).unwrap(),
        "- keep me\n"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn system_prompt_carries_the_pack_by_kind_and_provider() {
    let lab = Uuid::new_v4();
    let mut worker = AgentConfig::new(lab, "W", "r", Provider::Claude);
    worker.system_prompt = "Be terse.".into();
    assert_eq!(effective_system_prompt(&worker), "Be terse.");

    let mut lo = AgentConfig::new_lab_overseer(lab, Provider::Agy);
    lo.system_prompt = "Be terse.".into();
    let p = effective_system_prompt(&lo);
    assert!(p.starts_with(LAB_OVERSEER_PACK.trim()));
    assert!(p.contains("agentlab-actions"));
    assert!(p.ends_with("Be terse."));

    // A claude EO reads the pack from CLAUDE.md / SKILL.md in its folder.
    let eo_claude = AgentConfig::new_env_overseer(lab, Provider::Claude);
    assert_eq!(effective_system_prompt(&eo_claude), "");
    // agy has no project memory file: the pack rides on the system prompt.
    let eo_agy = AgentConfig::new_env_overseer(lab, Provider::Agy);
    assert!(effective_system_prompt(&eo_agy).starts_with(ENV_OVERSEER_PACK.trim()));
}

#[test]
fn overseer_prompt_puts_feedback_and_snapshot_before_the_request() {
    let p = compose_overseer_prompt("SendTask applied", "Labs: ...", "Build it");
    let f = p.find("[Agent Lab feedback]").unwrap();
    let s = p.find("[Agent Lab snapshot]").unwrap();
    let r = p.find("[Request]").unwrap();
    assert!(f < s && s < r);
    assert!(p.ends_with("Build it"));
    let no_feedback = compose_overseer_prompt("", "Labs", "Hi");
    assert!(!no_feedback.contains("[Agent Lab feedback]"));
}
