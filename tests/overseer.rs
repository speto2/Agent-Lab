//! Overseer: knowledge pack, snapshots, action protocol, executor and auto-watch.

use agent_lab::model::{
    AgentConfig, AgentStatus, AgentUsageStats, CapabilityProfile, ChatMessage, Lab, LabLink,
    LinkKind, MemoryEntry, MemorySource, MessageRole, Provider, Workflow,
};
use agent_lab::overseer::knowledge::{
    compose_overseer_prompt, effective_system_prompt, worker_reminder, write_command_lab_files,
    WorkerContext, ENV_OVERSEER_PACK, LAB_MEMORY_DIR, LAB_OVERSEER_PACK, MEMORY_FILE, WORKER_PACK,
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
    usage_stats: HashMap<Uuid, AgentUsageStats>,
    links: Vec<LabLink>,
    workflows: Vec<Workflow>,
    messages: HashMap<Uuid, Vec<ChatMessage>>,
    memory: Vec<MemoryEntry>,
    profiles: Vec<CapabilityProfile>,
}

impl World {
    fn input(&self) -> SnapshotInput<'_> {
        SnapshotInput {
            labs: &self.labs,
            agents: &self.agents,
            statuses: &self.statuses,
            usage_stats: &self.usage_stats,
            links: &self.links,
            workflows: &self.workflows,
            messages: &self.messages,
            scheduler_enabled: true,
            theme_name: "Phosphor CRT",
            auto_watch_default: true,
            custom_presets: &[],
            profiles: &self.profiles,
            memory: &self.memory,
            memory_auto_prune: true,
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
    let eo_id = eo.id;
    let now = chrono::Utc::now();
    World {
        labs: vec![cmd, a, b],
        agents: vec![eo, lo_a, builder, designer],
        statuses,
        usage_stats: HashMap::new(),
        links: vec![link],
        workflows: vec![wf],
        messages,
        memory: vec![MemoryEntry {
            id: 1,
            agent_id: eo_id,
            note: "user likes short answers".into(),
            locked: false,
            source: MemorySource::Overseer,
            created_at: now,
            updated_at: now,
        }],
        profiles: Vec::new(),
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
    let mut w = world();
    let backend = w.labs[1].id;
    let frontend = w.labs[2].id;
    let mut fe_wf = Workflow::new("FrontendDeploy");
    fe_wf.lab_id = Some(frontend);
    let global_wf = Workflow::new("GlobalCleanup");
    w.workflows.push(fe_wf);
    w.workflows.push(global_wf);

    let s = build_lab_snapshot(backend, &w.input());
    assert!(s.contains("Backend"));
    assert!(s.contains("Builder"));
    assert!(s.contains("Thinking"));
    assert!(s.contains("Refactored the parser module"));
    assert!(s.contains("Workflows:"));
    assert!(s.contains("Nightly"));
    for other in [
        "Frontend",
        "Designer",
        "Command Lab",
        "FrontendDeploy",
        "GlobalCleanup",
    ] {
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
        // Memory is emitted before large agent lists so truncation never drops it.
        assert!(s.contains("Memory 1/25 notes"), "memory dropped:\n{s}");
        assert!(s.contains("user likes short answers"), "note dropped:\n{s}");
    }
    // Multi-byte text is cut on a char boundary (would panic otherwise).
    let mut w = world();
    w.messages.insert(
        w.agents[2].id,
        vec![ChatMessage::new(
            w.agents[2].id,
            MessageRole::Assistant,
            "é".repeat(9000),
        )],
    );
    let _ = build_lab_snapshot(backend, &w.input());
}

#[test]
fn command_lab_files_are_written_without_creating_legacy_memory_files() {
    let root = std::env::temp_dir().join(format!("agent-lab-pack-{}", Uuid::new_v4()));
    write_command_lab_files(&root).unwrap();
    let claude_md = std::fs::read_to_string(root.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("Environment Overseer"));
    assert!(claude_md.contains("agentlab-actions"));
    let skill = std::fs::read_to_string(root.join(".claude/skills/agent-lab/SKILL.md")).unwrap();
    assert!(skill.starts_with("---\nname: agent-lab\n"));
    assert!(skill.contains("SendTask"));
    assert!(!root.join(MEMORY_FILE).exists());
    assert!(!root.join(LAB_MEMORY_DIR).exists());

    // Generated files are refreshed on start.
    std::fs::write(root.join("CLAUDE.md"), "stale").unwrap();
    write_command_lab_files(&root).unwrap();
    assert_ne!(
        std::fs::read_to_string(root.join("CLAUDE.md")).unwrap(),
        "stale"
    );
    assert!(!root.join(MEMORY_FILE).exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn knowledge_packs_document_forget_and_replace_memory() {
    let eo = agent_lab::overseer::knowledge::env_pack();
    let lo = agent_lab::overseer::knowledge::lab_pack();
    for pack in [eo, lo] {
        assert!(pack.contains("ForgetMemory"));
        assert!(pack.contains("ReplaceMemory"));
        assert!(pack.contains("MAINTENANCE REQUIRED"));
    }
}

#[test]
fn system_prompt_carries_the_pack_by_kind_and_provider() {
    let lab = Uuid::new_v4();
    let mut worker = AgentConfig::new(lab, "W", "r", Provider::Claude);
    worker.system_prompt = "Be terse.".into();
    assert_eq!(
        effective_system_prompt(&worker, &[], None, &[]),
        "Be terse."
    );

    let mut lo = AgentConfig::new_lab_overseer(lab, Provider::Agy);
    lo.system_prompt = "Be terse.".into();
    let p = effective_system_prompt(&lo, &[], None, &[]);
    assert!(p.starts_with(LAB_OVERSEER_PACK.trim()));
    assert!(p.contains("agentlab-actions"));
    assert!(p.contains("## Role: Coordinator"));
    assert!(p.contains("## Personality: Analytical"));
    assert!(p.ends_with("Be terse."));

    // A claude EO reads the pack from CLAUDE.md / SKILL.md in its folder,
    // while still receiving its Role & Personality via --append-system-prompt.
    let mut eo_claude = AgentConfig::new_env_overseer(lab, Provider::Claude);
    let eo_prompt = effective_system_prompt(&eo_claude, &[], None, &[]);
    assert!(!eo_prompt.contains(ENV_OVERSEER_PACK.trim()));
    assert!(eo_prompt.contains("## Role: Coordinator"));
    assert!(eo_prompt.contains("## Personality: Analytical"));
    eo_claude.role_id = None;
    eo_claude.personality_id = None;
    assert_eq!(effective_system_prompt(&eo_claude, &[], None, &[]), "");
    // agy has no project memory file: the pack rides on the system prompt.
    let eo_agy = AgentConfig::new_env_overseer(lab, Provider::Agy);
    assert!(effective_system_prompt(&eo_agy, &[], None, &[]).starts_with(ENV_OVERSEER_PACK.trim()));
}

#[test]
fn worker_prompt_names_its_lab_overseer_and_the_report_action() {
    let lab = Lab::new("Backend", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut worker = AgentConfig::new(lab.id, "W", "r", Provider::Claude);
    worker.system_prompt = "Be terse.".into();
    let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    let other_lab = Lab::new("Frontend", PathBuf::from("/tmp"), [0.0, 0.0]);
    let other_lo = AgentConfig::new_lab_overseer(other_lab.id, Provider::Claude);
    let labs = vec![lab.clone(), other_lab];
    let agents = vec![worker.clone(), other_lo, lo.clone()];

    let ctx = WorkerContext::for_agent(&worker, &labs, &agents).unwrap();
    assert_eq!(ctx.lab_name, "Backend");
    assert_eq!(ctx.lab_overseer.as_deref(), Some(lo.name.as_str()));
    let p = effective_system_prompt(&worker, &[], Some(&ctx), &[]);
    assert!(p.starts_with("Be terse."));
    assert!(p.contains(WORKER_PACK.trim()));
    assert!(p.contains("```agentlab-actions"));
    assert!(p.contains("ReportToOverseer"));
    assert!(p.contains(&format!("Your Lab Overseer is **{}**", lo.name)));
    assert!(worker_reminder(&ctx).contains(&lo.name));

    // Overseers get no worker context; a Lab without an LO says so.
    assert!(WorkerContext::for_agent(&lo, &labs, &agents).is_none());
    let lonely = WorkerContext::for_agent(&worker, &labs, &[worker.clone()]).unwrap();
    assert!(lonely.lab_overseer.is_none());
    assert!(effective_system_prompt(&worker, &[], Some(&lonely), &[]).contains("no Lab Overseer"));

    // A worker without its own prompt or presets gets just the pack.
    let mut bare = worker.clone();
    bare.system_prompt.clear();
    bare.role_id = None;
    bare.personality_id = None;
    assert!(effective_system_prompt(&bare, &[], Some(&ctx), &[]).starts_with(WORKER_PACK.trim()));

    // Phase D: user notes appear for workers (capped) and never for overseers.
    let now = chrono::Utc::now();
    let notes = vec![
        MemoryEntry {
            id: 1,
            agent_id: worker.id,
            note: "Always run cargo test".into(),
            locked: true,
            source: MemorySource::User,
            created_at: now,
            updated_at: now,
        },
        MemoryEntry {
            id: 2,
            agent_id: worker.id,
            note: "x".repeat(2500),
            locked: true,
            source: MemorySource::User,
            created_at: now - chrono::Duration::days(1),
            updated_at: now - chrono::Duration::days(1),
        },
    ];
    let with_notes = effective_system_prompt(&worker, &[], Some(&ctx), &notes);
    assert!(with_notes.contains("## Notes from the user (keep in mind)"));
    assert!(with_notes.contains("Always run cargo test"));
    assert!(!with_notes.contains(&"x".repeat(100)));
    let lo_with_notes = effective_system_prompt(&lo, &[], None, &notes);
    assert!(!lo_with_notes.contains("Notes from the user"));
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

// --- Phase 3: action protocol, validation and executor ---

use agent_lab::db::Store;
use agent_lab::model::{AgentKind, EffortLevel, PermissionMode};
use agent_lab::overseer::actions::{final_reply, parse_actions, OverseerAction};
use agent_lab::overseer::executor::{
    execute_action, process_reply, ActionOutcome, Effect, OverseerWorld,
};
use agent_lab::overseer::guard::{
    DispatchGuard, TaskOrigin, DEFAULT_MAX_CHAIN_DEPTH, MAX_TASKS_PER_MINUTE,
};
use agent_lab::ui::theme::ThemeConfig;
use std::collections::HashSet;
use std::time::{Duration, Instant};

struct Fx {
    store: Store,
    labs: Vec<Lab>,
    agents: Vec<AgentConfig>,
    links: Vec<LabLink>,
    workflows: Vec<Workflow>,
    statuses: HashMap<Uuid, AgentStatus>,
    terminals: HashSet<Uuid>,
    scheduler: bool,
    auto_watch: bool,
    theme: ThemeConfig,
    profiles: Vec<CapabilityProfile>,
    root: PathBuf,
    guard: DispatchGuard,
}

impl Fx {
    fn new() -> Self {
        let store = Store::open_in_memory().unwrap();
        let root = std::env::temp_dir().join(format!("agent-lab-exec-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let backend_dir = root.join("backend");
        let frontend_dir = root.join("frontend");
        std::fs::create_dir_all(&backend_dir).unwrap();
        std::fs::create_dir_all(&frontend_dir).unwrap();
        let a = Lab::new("Backend", backend_dir, [600.0, 0.0]);
        let b = Lab::new("Frontend", frontend_dir, [1200.0, 0.0]);
        store.upsert_lab(&a).unwrap();
        store.upsert_lab(&b).unwrap();
        let builder = AgentConfig::new(a.id, "Builder", "Code", Provider::Claude);
        let designer = AgentConfig::new(b.id, "Designer", "UI", Provider::Agy);
        store.upsert_agent(&builder).unwrap();
        store.upsert_agent(&designer).unwrap();
        store.ensure_overseers(&root.join("overseer")).unwrap();
        Fx {
            labs: store.load_all_labs().unwrap(),
            agents: store.load_all_agents().unwrap(),
            links: Vec::new(),
            workflows: Vec::new(),
            statuses: HashMap::new(),
            terminals: HashSet::new(),
            scheduler: false,
            auto_watch: true,
            theme: ThemeConfig::default(),
            profiles: Vec::new(),
            root: root.join("overseer"),
            guard: DispatchGuard::default(),
            store,
        }
    }

    fn world(&mut self) -> (OverseerWorld<'_>, &mut DispatchGuard) {
        (
            OverseerWorld {
                store: &self.store,
                labs: &mut self.labs,
                agents: &mut self.agents,
                links: &mut self.links,
                workflows: &mut self.workflows,
                statuses: &self.statuses,
                live_terminals: &self.terminals,
                scheduler_enabled: &mut self.scheduler,
                auto_watch_default: &mut self.auto_watch,
                theme: &mut self.theme,
                custom_presets: &[],
                profiles: &self.profiles,
            },
            &mut self.guard,
        )
    }

    fn id(&self, name: &str) -> Uuid {
        self.agents.iter().find(|a| a.name == name).unwrap().id
    }
    fn eo(&self) -> Uuid {
        self.agents
            .iter()
            .find(|a| a.kind == AgentKind::EnvOverseer)
            .unwrap()
            .id
    }
    fn lab(&self, name: &str) -> Uuid {
        self.labs.iter().find(|l| l.name == name).unwrap().id
    }
    fn lo(&self, lab: &str) -> Uuid {
        let lab = self.lab(lab);
        self.agents
            .iter()
            .find(|a| a.kind == AgentKind::LabOverseer && a.lab_id == lab)
            .unwrap()
            .id
    }

    fn run(&mut self, actor: Uuid, json: &str) -> (ActionOutcome, Vec<Effect>) {
        let action: OverseerAction = serde_json::from_str(json).unwrap();
        let (mut w, g) = self.world();
        execute_action(&mut w, g, actor, &action, false, Instant::now())
    }
}

fn rejected(o: &ActionOutcome) -> bool {
    matches!(o, ActionOutcome::Rejected(_))
}

#[test]
fn parse_reads_objects_arrays_and_multiple_blocks() {
    let text = "Plan done.\n```agentlab-actions\n{\"action\":\"SetScheduler\",\"enabled\":true}\n```\nand\n\
                ```agentlab-actions\n[{\"action\":\"Remember\",\"note\":\"a\"},{\"action\":\"SendTask\",\"target\":\"Builder\",\"prompt\":\"go\"}]\n```\n";
    let (actions, errors) = parse_actions(text);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(actions.len(), 3);
    assert_eq!(actions[0], OverseerAction::SetScheduler { enabled: true });
    assert!(matches!(&actions[2], OverseerAction::SendTask { target, .. } if target == "Builder"));
}

#[test]
fn parse_reports_malformed_and_unknown_actions_without_panicking() {
    for bad in [
        "```agentlab-actions\n{not json\n```",
        "```agentlab-actions\n{\"action\":\"Explode\"}\n```",
        "```agentlab-actions\n{\"action\":\"SendTask\"}\n```",
        "```agentlab-actions\n{\"action\":\"SetScheduler\",\"enabled\":true}\n",
        "```agentlab-actions\n42\n```",
    ] {
        let (actions, errors) = parse_actions(bad);
        assert!(actions.is_empty(), "{bad}");
        assert_eq!(errors.len(), 1, "{bad}: {errors:?}");
    }
    // One bad item does not drop the good ones in the same array.
    let (actions, errors) = parse_actions(
        "```agentlab-actions\n[{\"action\":\"Remember\",\"note\":\"x\"},{\"action\":\"Nope\"}]\n```",
    );
    assert_eq!(actions.len(), 1);
    assert_eq!(errors.len(), 1);
}

#[test]
fn parse_ignores_text_without_blocks_and_other_fences() {
    assert_eq!(parse_actions("no actions here").0.len(), 0);
    let (a, e) = parse_actions("```json\n{\"action\":\"SetScheduler\",\"enabled\":true}\n```");
    assert!(a.is_empty() && e.is_empty());
}

#[test]
fn only_the_final_reply_after_the_last_tool_call_is_parsed() {
    let early = "Example from the skill:\n```agentlab-actions\n{\"action\":\"SetScheduler\",\"enabled\":true}\n```\n";
    let late = "Done.\n```agentlab-actions\n{\"action\":\"Remember\",\"note\":\"x\"}\n```\n";
    let text = format!("{early}{late}");
    let (actions, _) = parse_actions(final_reply(&text, early.len()));
    assert_eq!(actions.len(), 1);
    assert!(matches!(actions[0], OverseerAction::Remember { .. }));
    // Offsets past the end or inside a multi-byte char never panic.
    assert_eq!(final_reply("é", 1), "");
    assert_eq!(final_reply("abc", 99), "");
}

#[test]
fn workers_can_only_report_to_their_own_lab_overseer() {
    let mut fx = Fx::new();
    let builder = fx.id("Builder");
    let backend_lo = fx.lo("Backend");
    let (mut w, g) = fx.world();
    let report = process_reply(
        &mut w,
        g,
        builder,
        "```agentlab-actions\n[{\"action\":\"SetScheduler\",\"enabled\":true},\
         {\"action\":\"ReportToOverseer\",\"summary\":\"Parser fixed\"}]\n```",
        Instant::now(),
    );
    assert_eq!(report.results.len(), 2);
    assert!(rejected(&report.results[0].1));
    assert!(matches!(report.results[1].1, ActionOutcome::Applied(_)));
    assert!(report.effects.iter().any(|x| matches!(
        x,
        Effect::Report { from, to, summary, .. }
            if *from == builder && *to == backend_lo && summary == "Parser fixed"
    )));
    assert!(!fx.scheduler);

    for json in [
        r#"{"action":"SendTask","target":"Designer","prompt":"hi"}"#,
        r#"{"action":"Remember","note":"x"}"#,
        r#"{"action":"EditAgent","agent":"Builder","name":"Y"}"#,
    ] {
        let (o, e) = fx.run(builder, json);
        assert!(rejected(&o), "{json} -> {o:?}");
        assert!(e.is_empty());
    }
}

#[test]
fn worker_report_carries_turn_depth_and_needs_a_lab_overseer() {
    let mut fx = Fx::new();
    let builder = fx.id("Builder");
    fx.guard.set_origin(
        builder,
        TaskOrigin {
            sender: Some(fx.lo("Backend")),
            depth: 2,
        },
    );
    let (o, e) = fx.run(builder, r#"{"action":"ReportToOverseer","summary":"done"}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(e
        .iter()
        .any(|x| matches!(x, Effect::Report { depth: 2, .. })));
    let backend = fx.lab("Backend");
    assert!(e.iter().any(
        |x| matches!(x, Effect::Packet { from_lab, to_lab, .. } if *from_lab == backend && *to_lab == backend)
    ));

    // Without a Lab Overseer the report is rejected with a clear reason.
    let lo = fx.lo("Backend");
    fx.agents.retain(|a| a.id != lo);
    let (o, e) = fx.run(builder, r#"{"action":"ReportToOverseer","summary":"done"}"#);
    match o {
        ActionOutcome::Rejected(m) => assert!(m.contains("no Lab Overseer"), "{m}"),
        other => panic!("expected rejection, got {other:?}"),
    }
    assert!(e.is_empty());
    let _ = std::fs::remove_dir_all(fx.root.parent().unwrap());
}

#[test]
fn lab_overseer_scope_is_enforced() {
    let mut fx = Fx::new();
    let lo = fx.lo("Backend");
    for json in [
        r#"{"action":"CreateLab","name":"X","root_path":"/tmp"}"#,
        r#"{"action":"SetScheduler","enabled":true}"#,
        r#"{"action":"SendTask","target":"Designer","prompt":"hi"}"#,
        r#"{"action":"EditAgent","agent":"Designer","name":"Y"}"#,
        r#"{"action":"EditAgent","agent":"Builder","permission_mode":"auto"}"#,
        r#"{"action":"EditAgent","agent":"Builder","profile":""}"#,
        r#"{"action":"DeleteAgent","agent":"Builder"}"#,
    ] {
        let (o, e) = fx.run(lo, json);
        assert!(rejected(&o), "{json} -> {o:?}");
        assert!(e.is_empty());
    }
    let (o, _) = fx.run(
        lo,
        r#"{"action":"EditAgent","agent":"Builder","role":"Tests"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(
        fx.agents.iter().find(|a| a.name == "Builder").unwrap().role,
        "Tests"
    );
    let (o, e) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"fix"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(e
        .iter()
        .any(|x| matches!(x, Effect::Dispatch { depth: 1, .. })));
    assert!(e
        .iter()
        .any(|x| matches!(x, Effect::Packet { from_lab, to_lab, .. } if from_lab == to_lab)));
}

#[test]
fn environment_overseer_cannot_touch_the_command_lab_or_itself() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    for json in [
        r#"{"action":"EditLab","lab":"Command Lab","name":"Mine"}"#,
        r#"{"action":"DeleteLab","lab":"Command Lab"}"#,
        r#"{"action":"CreateAgent","lab":"Command Lab","name":"Helper"}"#,
        r#"{"action":"EditAgent","agent":"Environment Overseer","permission_mode":"bypass"}"#,
        r#"{"action":"DeleteAgent","agent":"Environment Overseer"}"#,
        r#"{"action":"SendTask","target":"Environment Overseer","prompt":"loop"}"#,
        r#"{"action":"LinkLabs","from":"Backend","to":"Command Lab"}"#,
        r#"{"action":"ReportToOverseer","summary":"x"}"#,
    ] {
        let (o, _) = fx.run(eo, json);
        assert!(rejected(&o), "{json} -> {o:?}");
    }
}

#[test]
fn destructive_actions_are_queued_and_only_apply_when_approved() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    let frontend = fx.lab("Frontend");
    let a: OverseerAction =
        serde_json::from_str(r#"{"action":"DeleteLab","lab":"Frontend"}"#).unwrap();
    let (o, e) = {
        let (mut w, g) = fx.world();
        execute_action(&mut w, g, eo, &a, false, Instant::now())
    };
    assert!(matches!(o, ActionOutcome::Pending(_)), "{o:?}");
    assert!(e.is_empty());
    assert!(fx
        .store
        .load_all_labs()
        .unwrap()
        .iter()
        .any(|l| l.id == frontend));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"LinkLabs","from":"Frontend","to":"Backend"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"UnlinkLabs","from":"Frontend","to":"Builder"}"#
        )
        .0
    ));
    for json in [
        r#"{"action":"DeleteAgent","agent":"Builder"}"#,
        r#"{"action":"UnlinkLabs","from":"Frontend","to":"Backend"}"#,
        r#"{"action":"EditAgent","agent":"Builder","permission_mode":"bypass"}"#,
        r#"{"action":"CreateAgent","lab":"Backend","name":"Risky","permission_mode":"bypass"}"#,
    ] {
        let (o, _) = fx.run(eo, json);
        assert!(matches!(o, ActionOutcome::Pending(_)), "{json} -> {o:?}");
    }
    assert_eq!(
        fx.agents
            .iter()
            .find(|a| a.name == "Builder")
            .unwrap()
            .permission_mode,
        agent_lab::model::PermissionMode::AcceptEdits
    );
    assert!(!fx.agents.iter().any(|a| a.name == "Risky"));
    assert_eq!(fx.store.load_all_links().unwrap().len(), 1, "unlink waits");

    // Approval applies it (the app then forgets the Lab in memory).
    let (o, e) = {
        let (mut w, g) = fx.world();
        execute_action(&mut w, g, eo, &a, true, Instant::now())
    };
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(e.contains(&Effect::LabRemoved(frontend)));
    assert!(!fx
        .store
        .load_all_labs()
        .unwrap()
        .iter()
        .any(|l| l.id == frontend));
}

#[test]
fn chain_depth_and_rate_limit_stop_dispatch_loops() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    assert_eq!(DEFAULT_MAX_CHAIN_DEPTH, 10);
    assert_eq!(fx.guard.max_depth(), 10);
    // An LO already at the maximum depth cannot dispatch further.
    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: Some(eo),
            depth: DEFAULT_MAX_CHAIN_DEPTH,
        },
    );
    let (o, _) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"x"}"#,
    );
    assert!(rejected(&o), "{o:?}");

    // Lowering the limit rejects shallower chains and reports the active limit.
    fx.guard.set_max_depth(2);
    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: Some(eo),
            depth: 2,
        },
    );
    let (o, _) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"x"}"#,
    );
    assert!(
        matches!(&o, ActionOutcome::Rejected(msg) if msg.contains("max 2")),
        "{o:?}"
    );
    fx.guard.set_max_depth(0);
    assert_eq!(fx.guard.max_depth(), 1);
    fx.guard.set_max_depth(1);
    assert_eq!(fx.guard.max_depth(), 1);
    fx.guard.set_max_depth(50);
    assert_eq!(fx.guard.max_depth(), 50);
    fx.guard.set_max_depth(51);
    assert_eq!(fx.guard.max_depth(), 50);
    fx.guard.set_max_depth(255);
    assert_eq!(fx.guard.max_depth(), 50);
    fx.guard.set_max_depth(DEFAULT_MAX_CHAIN_DEPTH);

    // Never back to the sender.
    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: Some(eo),
            depth: 1,
        },
    );
    let (o, _) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"x"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");

    // Rate limit: at most N tasks per minute per overseer.
    let mut fx = Fx::new();
    let eo = fx.eo();
    let now = Instant::now();
    let a: OverseerAction =
        serde_json::from_str(r#"{"action":"SendTask","target":"Backend","prompt":"x"}"#).unwrap();
    let mut applied = 0;
    for _ in 0..(MAX_TASKS_PER_MINUTE + 3) {
        let (mut w, g) = fx.world();
        if matches!(
            execute_action(&mut w, g, eo, &a, false, now).0,
            ActionOutcome::Applied(_)
        ) {
            applied += 1;
        }
    }
    assert_eq!(applied, MAX_TASKS_PER_MINUTE);
    let later = now + Duration::from_secs(61);
    let (mut w, g) = fx.world();
    assert!(matches!(
        execute_action(&mut w, g, eo, &a, false, later).0,
        ActionOutcome::Applied(_)
    ));
}

#[test]
fn send_task_to_a_lab_reaches_its_overseer_and_busy_targets_are_refused() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    let (o, e) = fx.run(
        eo,
        r#"{"action":"SendTask","target":"Backend","prompt":"Ship it"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(e.iter().any(
        |x| matches!(x, Effect::Dispatch { to, depth: 1, from, .. } if *to == lo && *from == eo)
    ));
    let command = fx.labs.iter().find(|l| l.is_command()).unwrap().id;
    let backend = fx.lab("Backend");
    assert!(e.iter().any(|x| matches!(x,
        Effect::Packet { from_lab, to_lab, .. } if *from_lab == command && *to_lab == backend)));

    let builder = fx.id("Builder");
    fx.statuses.insert(builder, AgentStatus::Thinking);
    let (o, _) = fx.run(
        eo,
        r#"{"action":"SendTask","target":"Builder","prompt":"x"}"#,
    );
    assert!(rejected(&o), "busy");
    fx.statuses.insert(
        builder,
        AgentStatus::NeedsApproval {
            reason: "r".into(),
            pending_prompt: String::new(),
        },
    );
    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"SendTask","target":"Builder","prompt":"x"}"#
        )
        .0
    ));
    fx.statuses.insert(builder, AgentStatus::Idle);
    fx.terminals.insert(builder);
    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"SendTask","target":"Builder","prompt":"x"}"#
        )
        .0
    ));

    // A Lab whose LO was deleted cannot take Lab-level tasks.
    fx.agents.retain(|a| a.id != lo);
    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"SendTask","target":"Backend","prompt":"x"}"#
        )
        .0
    ));
}

#[test]
fn names_resolve_by_id_or_unique_name_and_bad_ones_are_rejected() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    let builder = fx.id("Builder");
    let (o, _) = fx.run(
        eo,
        &format!(r#"{{"action":"EditAgent","agent":"{builder}","role":"by id"}}"#),
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    let (o, _) = fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"builder","role":"by name"}"#,
    );
    assert!(
        matches!(o, ActionOutcome::Applied(_)),
        "case-insensitive: {o:?}"
    );
    match fx
        .run(eo, r#"{"action":"EditAgent","agent":"Nobody","role":"x"}"#)
        .0
    {
        ActionOutcome::Rejected(m) => assert!(m.contains("Nobody"), "{m}"),
        o => panic!("{o:?}"),
    }
    // Both Labs have an agent named "Overseer": ambiguous.
    match fx
        .run(
            eo,
            r#"{"action":"EditAgent","agent":"Overseer","role":"x"}"#,
        )
        .0
    {
        ActionOutcome::Rejected(m) => assert!(m.contains("ambiguous"), "{m}"),
        o => panic!("{o:?}"),
    }
}

#[test]
fn environment_overseer_can_build_and_configure_the_environment() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    let docs = fx.root.parent().unwrap().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let (o, e) = fx.run(
        eo,
        &format!(
            r#"{{"action":"CreateLab","name":"Docs","root_path":"{}","lo_provider":"agy"}}"#,
            docs.display()
        ),
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    let docs_id = fx.lab("Docs");
    assert!(e.contains(&Effect::LabCreated(docs_id)));
    let lo = fx
        .agents
        .iter()
        .find(|a| a.lab_id == docs_id && a.kind == AgentKind::LabOverseer)
        .expect("new Lab gets an LO");
    assert_eq!(lo.provider, Provider::Agy);
    assert!(fx
        .store
        .load_all_labs()
        .unwrap()
        .iter()
        .any(|l| l.id == docs_id));

    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"CreateLab","name":"Ghost","root_path":"/no/such/dir"}"#
        )
        .0
    ));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateAgent","lab":"Docs","name":"Writer","provider":"claude","effort":"high"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(fx
        .store
        .load_all_agents()
        .unwrap()
        .iter()
        .any(|a| a.name == "Writer"));
    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"CreateAgent","lab":"Docs","name":"X","provider":"gpt"}"#
        )
        .0
    ));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"LinkLabs","from":"Docs","to":"Backend","label":"API","share_workspace_dir":true}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(fx.store.load_all_links().unwrap().len(), 1);

    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateWorkflow","name":"Nightly","lab":"Docs","trigger":{"type":"cron","expression":"not cron"},"steps":[{"agent":"Writer","prompt":"x"}],"enabled":true}"#,
    );
    assert!(rejected(&o), "invalid schedule is rejected");
    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateWorkflow","name":"Nightly","lab":"Docs","trigger":{"type":"interval","minutes":30},"steps":[{"agent":"Writer","prompt":"x"}],"enabled":true}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert!(fx.workflows[0].next_run_at.is_some());
    assert_eq!(fx.store.load_all_workflows().unwrap().len(), 1);
    assert!(rejected(
        &fx.run(
            eo,
            r#"{"action":"CreateWorkflow","name":"W","steps":[{"agent":"Docs","prompt":"x"}]}"#
        )
        .0
    ));

    let (o, e) = fx.run(eo, r#"{"action":"TriggerWorkflow","workflow":"Nightly"}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(matches!(e[0], Effect::TriggerWorkflow { .. }));

    let (_, e) = fx.run(eo, r#"{"action":"SetScheduler","enabled":true}"#);
    assert!(fx.scheduler && e.contains(&Effect::SchedulerChanged(true)));
    assert_eq!(
        fx.store
            .get_setting("scheduler_enabled")
            .unwrap()
            .as_deref(),
        Some("true")
    );

    let (_, e) = fx.run(eo, r#"{"action":"SetTheme","preset":"classic blueprint"}"#);
    assert_eq!(fx.theme.preset_name, "Classic Blueprint");
    assert!(e.contains(&Effect::ThemeChanged));
    assert!(rejected(
        &fx.run(eo, r#"{"action":"SetTheme","preset":"Neon"}"#).0
    ));

    fx.run(eo, r#"{"action":"SetAutoWatch","value":false}"#);
    assert!(!fx.auto_watch && !fx.store.auto_watch_default());
    fx.run(eo, r#"{"action":"SetAutoWatch","lab":"Docs","value":true}"#);
    assert_eq!(
        fx.labs.iter().find(|l| l.id == docs_id).unwrap().auto_watch,
        Some(true)
    );
    assert!(rejected(
        &fx.run(eo, r#"{"action":"SetAutoWatch","value":null}"#).0
    ));

    let (o, _) = fx.run(eo, r#"{"action":"EditLab","lab":"Docs","notes":"manual"}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert_eq!(
        fx.store
            .load_all_labs()
            .unwrap()
            .iter()
            .find(|l| l.id == docs_id)
            .unwrap()
            .notes,
        "manual"
    );

    let (o, e) = fx.run(eo, r#"{"action":"Remember","note":"User likes claude"}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(e.contains(&Effect::MemoryChanged(eo)));
    let mem = fx.store.list_memories(eo).unwrap();
    assert_eq!(mem.len(), 1);
    assert_eq!(mem[0].note, "User likes claude");
    let _ = std::fs::remove_dir_all(fx.root.parent().unwrap());
}

#[test]
fn lab_overseer_reports_and_remembers_in_sqlite() {
    let mut fx = Fx::new();
    let lo = fx.lo("Backend");
    let eo = fx.eo();
    let (o, e) = fx.run(lo, r#"{"action":"ReportToOverseer","summary":"CI green"}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(e
        .iter()
        .any(|x| matches!(x, Effect::Report { to, .. } if *to == eo)));
    let command = fx.labs.iter().find(|l| l.is_command()).unwrap().id;
    assert!(e
        .iter()
        .any(|x| matches!(x, Effect::Packet { to_lab, .. } if *to_lab == command)));

    let (o, e) = fx.run(lo, r#"{"action":"Remember","note":"flaky test in parser"}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(e.contains(&Effect::MemoryChanged(lo)));
    assert_eq!(
        fx.store.list_memories(lo).unwrap()[0].note,
        "flaky test in parser"
    );
    assert!(fx.store.list_memories(eo).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(fx.root.parent().unwrap());
}

#[test]
fn memory_actions_enforce_locks_scope_duplicates_and_reply_limit() {
    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    let worker = fx.id("Builder");

    // Workers cannot use Remember / ForgetMemory / ReplaceMemory.
    let (o, _) = fx.run(worker, r#"{"action":"Remember","note":"sneaky"}"#);
    assert!(matches!(o, ActionOutcome::Rejected(_)));

    // Per-reply Remember limit: max 2 per reply.
    let reply = r#"```agentlab-actions
[
  {"action":"Remember","note":"fact alpha"},
  {"action":"Remember","note":"fact beta"},
  {"action":"Remember","note":"fact gamma"}
]
```"#;
    let (mut world, guard) = fx.world();
    let report = process_reply(&mut world, guard, eo, reply, Instant::now());
    assert!(matches!(report.results[0].1, ActionOutcome::Applied(_)));
    assert!(matches!(report.results[1].1, ActionOutcome::Applied(_)));
    assert!(matches!(report.results[2].1, ActionOutcome::Rejected(_)));

    // Duplicate rejected.
    let (o, _) = fx.run(
        eo,
        r#"{"action":"Remember","note":"2026-12-18 FACT ALPHA"}"#,
    );
    assert!(matches!(o, ActionOutcome::Rejected(ref m) if m.contains("duplicate")));

    // Cross-agent id rejected.
    let eo_notes = fx.store.list_memories(eo).unwrap();
    let eo_id = eo_notes[0].id;
    let (o, _) = fx.run(
        lo,
        &format!(r#"{{"action":"ForgetMemory","ids":[{eo_id}]}}"#),
    );
    assert!(matches!(o, ActionOutcome::Rejected(_)));

    // Locked note rejected for both ReplaceMemory and ForgetMemory.
    let locked = fx
        .store
        .add_memory(eo, "user rule", true, MemorySource::User)
        .unwrap();
    let (o, _) = fx.run(
        eo,
        &format!(r#"{{"action":"ForgetMemory","ids":[{}]}}"#, locked.id),
    );
    assert!(matches!(o, ActionOutcome::Rejected(ref m) if m.contains("locked")));
    let (o, _) = fx.run(
        eo,
        &format!(
            r#"{{"action":"ReplaceMemory","id":{},"note":"nope"}}"#,
            locked.id
        ),
    );
    assert!(matches!(o, ActionOutcome::Rejected(ref m) if m.contains("locked")));

    // Negative / unknown id rejected.
    let (o, _) = fx.run(eo, r#"{"action":"ForgetMemory","ids":[-1]}"#);
    assert!(matches!(o, ActionOutcome::Rejected(_)));

    // Valid ReplaceMemory + ForgetMemory apply immediately and emit MemoryChanged.
    let (o, e) = fx.run(
        eo,
        &format!(r#"{{"action":"ReplaceMemory","id":{eo_id},"note":"updated fact"}}"#),
    );
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(e.contains(&Effect::MemoryChanged(eo)));
    assert_eq!(
        fx.store.get_memory(eo_id).unwrap().unwrap().note,
        "updated fact"
    );

    let (o, e) = fx.run(
        eo,
        &format!(r#"{{"action":"ForgetMemory","ids":[{eo_id}]}}"#),
    );
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(e.contains(&Effect::MemoryChanged(eo)));
    assert!(fx.store.get_memory(eo_id).unwrap().is_none());

    // EditAgent by EO on an LO preserves memory_auto_prune.
    let lo_idx = fx.agents.iter().position(|a| a.id == lo).unwrap();
    fx.agents[lo_idx].memory_auto_prune = false;
    fx.store.upsert_agent(&fx.agents[lo_idx]).unwrap();
    let (o, _) = fx.run(
        eo,
        &format!(r#"{{"action":"EditAgent","agent":"{lo}","role":"Coordinator"}}"#),
    );
    assert!(matches!(o, ActionOutcome::Applied(_)));
    assert!(
        !fx.store
            .load_all_agents()
            .unwrap()
            .iter()
            .find(|a| a.id == lo)
            .unwrap()
            .memory_auto_prune
    );

    let _ = std::fs::remove_dir_all(fx.root.parent().unwrap());
}

// --- Phase 7: Lab Overseer auto-watch loop ---

mod auto_watch {
    use agent_lab::model::{AgentConfig, Lab, Provider};
    use agent_lab::overseer::watch::{
        compose_watch_prompt, should_watch, AutoWatch, Readiness, WatchEvent, WatchKind,
        AUTO_WATCH_DEBOUNCE, MAX_EVENTS_PER_BATCH,
    };
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use uuid::Uuid;

    fn ev(agent: Uuid, kind: WatchKind, depth: u8) -> WatchEvent {
        WatchEvent {
            agent_id: agent,
            agent_name: "Worker".into(),
            kind,
            depth,
        }
    }

    #[test]
    fn a_worker_failure_fires_one_lo_turn_after_the_debounce() {
        let lab = Uuid::new_v4();
        let worker = Uuid::new_v4();
        let t0 = Instant::now();
        let mut w = AutoWatch::default();
        assert!(w.is_empty());
        w.record(lab, ev(worker, WatchKind::Failed("exit 1".into()), 0), t0);
        assert!(!w.is_empty());
        // Not yet due.
        let early = w.take_due(t0 + Duration::from_secs(5), |_| Readiness::Ready);
        assert!(early.is_empty());
        let due = w.take_due(t0 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].lab_id, lab);
        assert_eq!(due[0].events.len(), 1);
        assert!(w.is_empty(), "a fired batch is consumed");
        let prompt = compose_watch_prompt(&due[0]);
        assert!(prompt.starts_with("[Auto-watch]"), "{prompt}");
        assert!(
            prompt.contains("Worker") && prompt.contains("failed") && prompt.contains("exit 1")
        );
    }

    #[test]
    fn events_inside_the_window_coalesce_into_one_batch() {
        let lab = Uuid::new_v4();
        let other_lab = Uuid::new_v4();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let t0 = Instant::now();
        let mut w = AutoWatch::default();
        w.record(lab, ev(a, WatchKind::Failed("boom".into()), 0), t0);
        w.record(
            lab,
            ev(b, WatchKind::NeedsApproval("Bash rm".into()), 2),
            t0 + Duration::from_secs(10),
        );
        w.record(
            lab,
            ev(a, WatchKind::TaskDone("all green".into()), 1),
            t0 + Duration::from_secs(19),
        );
        w.record(
            other_lab,
            ev(a, WatchKind::Failed("x".into()), 0),
            t0 + Duration::from_secs(15),
        );
        // The window runs from the first event, so a steady stream cannot starve the LO.
        let due = w.take_due(t0 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].events.len(), 3);
        assert_eq!(due[0].depth, 2, "batch depth is the deepest event's");
        let prompt = compose_watch_prompt(&due[0]);
        for needle in ["boom", "Bash rm", "all green"] {
            assert!(prompt.contains(needle), "{prompt}");
        }
        let report_batch = {
            let mut w2 = AutoWatch::default();
            w2.record(
                lab,
                ev(a, WatchKind::WorkerReport("parser done".into()), 0),
                t0,
            );
            w2.take_due(t0 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready)
        };
        let report_prompt = compose_watch_prompt(&report_batch[0]);
        assert!(
            report_prompt.contains("reports: parser done"),
            "{report_prompt}"
        );
        for (kind, expected) in [
            (
                WatchKind::BlockedTaskWaiting("no shell".into()),
                "has not finished your task: it still waits for the user's approval",
            ),
            (
                WatchKind::BlockedTaskClosed("no shell".into()),
                "did not finish your task: its approval request was closed",
            ),
        ] {
            let mut blocked = AutoWatch::default();
            blocked.record(lab, ev(a, kind, 1), t0);
            let due = blocked.take_due(t0 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready);
            let prompt = compose_watch_prompt(&due[0]);
            assert!(prompt.contains(expected), "{prompt}");
            assert!(prompt.contains("no shell"), "{prompt}");
            assert!(!prompt.contains("finished your task: no"), "{prompt}");
        }
        for (kind, expected) in [
            (WatchKind::StoppedByUser, "was stopped by the user"),
            (WatchKind::WorkerDeleted, "was deleted before it finished"),
        ] {
            let mut ended = AutoWatch::default();
            ended.record(lab, ev(a, kind, 1), t0);
            let due = ended.take_due(t0 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready);
            let prompt = compose_watch_prompt(&due[0]);
            assert!(prompt.contains(expected), "{prompt}");
            assert!(prompt.contains("again unless the user asks"), "{prompt}");
        }
        // The other Lab's window is still open.
        assert!(!w.is_empty());
        let later = w.take_due(t0 + Duration::from_secs(35), |_| Readiness::Ready);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].lab_id, other_lab);
    }

    #[test]
    fn a_busy_lo_defers_the_batch_and_a_disabled_lab_drops_it() {
        let lab = Uuid::new_v4();
        let worker = Uuid::new_v4();
        let t0 = Instant::now();
        let mut w = AutoWatch::default();
        w.record(lab, ev(worker, WatchKind::Failed("e".into()), 0), t0);
        let t1 = t0 + AUTO_WATCH_DEBOUNCE;
        assert!(w.take_due(t1, |_| Readiness::Wait).is_empty());
        assert!(!w.is_empty(), "kept while the LO is busy");
        assert_eq!(
            w.take_due(t1 + Duration::from_secs(1), |_| Readiness::Ready)
                .len(),
            1
        );

        w.record(lab, ev(worker, WatchKind::Failed("e".into()), 0), t1);
        assert!(w
            .take_due(t1 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Drop)
            .is_empty());
        assert!(w.is_empty(), "dropped once auto-watch is off");
    }

    #[test]
    fn batches_are_capped_and_forgetting_clears_queues() {
        let lab = Uuid::new_v4();
        let gone = Uuid::new_v4();
        let keep = Uuid::new_v4();
        let t0 = Instant::now();
        let mut w = AutoWatch::default();
        w.record(lab, ev(gone, WatchKind::Failed("gone".into()), 0), t0);
        w.forget_agent(gone);
        assert!(w.is_empty(), "an emptied queue is removed");
        w.record(lab, ev(gone, WatchKind::Failed("gone".into()), 0), t0);
        for i in 0..(MAX_EVENTS_PER_BATCH + 5) {
            w.record(lab, ev(keep, WatchKind::Failed(format!("e{i}")), 0), t0);
        }
        let due = w.take_due(t0 + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready);
        assert_eq!(due[0].events.len(), MAX_EVENTS_PER_BATCH, "oldest dropped");
        assert!(due[0].events.iter().all(|e| e.agent_id == keep));
        assert!(
            compose_watch_prompt(&due[0]).contains(&format!("e{}", MAX_EVENTS_PER_BATCH + 4)),
            "newest kept"
        );

        w.record(lab, ev(keep, WatchKind::Failed("x".into()), 0), t0);
        w.forget_lab(lab);
        assert!(w.is_empty());
    }

    #[test]
    fn only_workers_in_watching_standard_labs_are_watched() {
        let mut lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let worker = AgentConfig::new(lab.id, "W", "r", Provider::Agy);
        let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
        assert!(should_watch(&lab, &worker, true));
        assert!(
            !should_watch(&lab, &lo, true),
            "the LO's own events never trigger"
        );
        assert!(!should_watch(&lab, &worker, false), "global default off");
        lab.auto_watch = Some(true);
        assert!(should_watch(&lab, &worker, false), "per-Lab override on");
        lab.auto_watch = Some(false);
        assert!(!should_watch(&lab, &worker, true), "per-Lab override off");
        let cmd = Lab::new_command_lab(PathBuf::from("/tmp"), [0.0, 0.0]);
        let eo = AgentConfig::new_env_overseer(cmd.id, Provider::Claude);
        assert!(!should_watch(&cmd, &eo, true));
    }

    #[test]
    fn user_cancellations_are_not_failures() {
        assert!(WatchKind::from_turn_error("Turn cancelled by user").is_none());
        assert_eq!(
            WatchKind::from_turn_error("claude exited with code 1"),
            Some(WatchKind::Failed("claude exited with code 1".into()))
        );
    }
}

#[test]
fn overseer_actions_and_snapshots_support_role_and_personality_presets() {
    let mut env = Fx::new();
    let eo = env.eo();
    let (o1, _) = env.run(
        eo,
        r#"{"action": "CreateAgent", "lab": "Backend", "name": "Scout", "role": "Researcher", "personality": "Skeptical", "provider": "claude"}"#,
    );
    assert!(matches!(o1, ActionOutcome::Applied(_)), "{o1:?}");
    let (o2, _) = env.run(
        eo,
        r#"{"action": "EditAgent", "agent": "Scout", "personality": "Strict"}"#,
    );
    assert!(matches!(o2, ActionOutcome::Applied(_)), "{o2:?}");
    let (o3, _) = env.run(
        eo,
        r#"{"action": "EditAgent", "agent": "Scout", "personality": "DoesNotExist"}"#,
    );
    assert!(rejected(&o3), "{o3:?}");

    let scout = env.agents.iter().find(|a| a.name == "Scout").unwrap();
    assert_eq!(scout.role_id.as_deref(), Some("role:researcher"));
    assert_eq!(scout.role, "Researcher");
    assert_eq!(scout.personality_id.as_deref(), Some("personality:strict"));

    // Snapshot includes personality="Strict"
    let snap = build_env_snapshot(&SnapshotInput {
        labs: &env.labs,
        agents: &env.agents,
        statuses: &env.statuses,
        usage_stats: &HashMap::new(),
        links: &env.links,
        workflows: &env.workflows,
        messages: &HashMap::new(),
        scheduler_enabled: false,
        theme_name: "Observatory Void",
        auto_watch_default: true,
        custom_presets: &[],
        profiles: &[],
        memory: &[],
        memory_auto_prune: true,
    });
    assert!(snap.contains("role=\"Researcher\""), "{snap}");
    assert!(snap.contains("personality=\"Strict\""), "{snap}");
}

#[test]
fn agy_worker_reports_to_agy_lab_overseer_and_pre_tool_blocks_are_skipped() {
    let mut fx = Fx::new();
    let backend = fx.lab("Backend");
    // Switch Backend's LO to agy and add an agy worker in the same Lab.
    let lo_id = fx.lo("Backend");
    fx.agents
        .iter_mut()
        .find(|a| a.id == lo_id)
        .unwrap()
        .provider = Provider::Agy;
    let mut agy_worker = AgentConfig::new(backend, "Nova", "Engineer", Provider::Agy);
    agy_worker.session_id = Some("conv-nova".into());
    let worker_id = agy_worker.id;
    fx.agents.push(agy_worker.clone());

    let ctx = WorkerContext::for_agent(&agy_worker, &fx.labs, &fx.agents).unwrap();
    let rem = worker_reminder(&ctx);
    assert!(rem.contains("ReportToOverseer"), "{rem}");
    assert!(rem.contains("only channel"), "{rem}");
    assert!(rem.contains("after your last tool call"), "{rem}");

    // Simulate a turn where the worker quoted a report block before running a
    // tool, and then emitted the real report after the last tool call.
    let pre_tool = "Checking tests first.\n```agentlab-actions\n{\"action\":\"ReportToOverseer\",\"summary\":\"DRAFT - should be ignored\"}\n```\n";
    let post_tool = "All done.\n```agentlab-actions\n{\"action\":\"ReportToOverseer\",\"summary\":\"Parser fixed by agy worker\"}\n```\n";
    let full = format!("{pre_tool}{post_tool}");
    let offset = pre_tool.len();

    let (mut world, guard) = fx.world();
    let report = process_reply(
        &mut world,
        guard,
        worker_id,
        final_reply(&full, offset),
        Instant::now(),
    );
    assert!(report.parse_errors.is_empty(), "{:?}", report.parse_errors);
    assert_eq!(report.results.len(), 1, "only post-tool block should run");
    assert!(matches!(report.results[0].1, ActionOutcome::Applied(_)));
    assert!(report.effects.iter().any(|e| matches!(
        e,
        Effect::Report { from, to, summary, .. }
            if *from == worker_id && *to == lo_id && summary == "Parser fixed by agy worker"
    )));
    let _ = std::fs::remove_dir_all(fx.root.parent().unwrap());
}

fn with_profiles(names: &[&str]) -> Fx {
    let mut fx = Fx::new();
    for name in names {
        let profile = CapabilityProfile::new(*name);
        fx.store.upsert_capability_profile(&profile).unwrap();
        fx.profiles.push(profile);
    }
    fx
}

fn profile_of(fx: &Fx, agent: &str) -> Option<String> {
    let live = fx.agents.iter().find(|a| a.name == agent).unwrap();
    let stored = fx.store.load_all_agents().unwrap();
    let stored = stored.iter().find(|a| a.id == live.id).unwrap();
    assert_eq!(stored.capability_profile_id, live.capability_profile_id);
    live.capability_profile_id.clone()
}

fn reason(outcome: &ActionOutcome) -> &str {
    match outcome {
        ActionOutcome::Rejected(reason) => reason,
        other => panic!("not rejected: {other:?}"),
    }
}

#[test]
fn environment_overseer_creates_and_edits_agents_with_a_profile() {
    let mut fx = with_profiles(&["Lean", "Docs"]);
    let eo = fx.eo();
    let (lean, docs) = (fx.profiles[0].id.clone(), fx.profiles[1].id.clone());

    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateAgent","lab":"Backend","name":"Scout","profile":"lean"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Scout"), Some(lean.clone()));

    let by_id = format!(r#"{{"action":"EditAgent","agent":"Scout","profile":"{docs}"}}"#);
    let (o, _) = fx.run(eo, &by_id);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Scout"), Some(docs.clone()));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"Scout","effort":"high"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Scout"), Some(docs));

    let (o, _) = fx.run(eo, r#"{"action":"EditAgent","agent":"Scout","profile":""}"#);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Scout"), None);
}

#[test]
fn an_unknown_profile_is_rejected_with_the_valid_names() {
    let mut fx = with_profiles(&["Lean", "Docs"]);
    let eo = fx.eo();
    for json in [
        r#"{"action":"CreateAgent","lab":"Backend","name":"Scout","profile":"Tiny"}"#,
        r#"{"action":"EditAgent","agent":"Builder","profile":"Tiny"}"#,
    ] {
        let (o, _) = fx.run(eo, json);
        for part in ["\"Tiny\"", "\"Lean\"", "\"Docs\""] {
            assert!(reason(&o).contains(part), "{o:?}");
        }
    }
    assert!(!fx.agents.iter().any(|a| a.name == "Scout"));
    assert_eq!(profile_of(&fx, "Builder"), None);
}

#[test]
fn a_profile_name_used_twice_needs_the_id() {
    let mut fx = with_profiles(&["Lean", "Lean"]);
    let eo = fx.eo();
    let (o, _) = fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"Builder","profile":"Lean"}"#,
    );
    assert!(reason(&o).contains("ambiguous"), "{o:?}");
    for profile in &fx.profiles {
        assert!(reason(&o).contains(&profile.id), "{o:?}");
    }
}

#[test]
fn environment_overseer_can_assign_a_profile_to_an_agy_agent() {
    let mut fx = with_profiles(&["Lean"]);
    let eo = fx.eo();
    let lean = fx.profiles[0].id.clone();

    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateAgent","lab":"Backend","name":"Scout","provider":"agy","profile":"Lean"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Scout"), Some(lean.clone()));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"Designer","profile":"Lean"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Designer"), Some(lean.clone()));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"Builder","provider":"agy","profile":"Lean"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Builder"), Some(lean));

    let (o, _) = fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"Designer","profile":""}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(profile_of(&fx, "Designer"), None);
}

#[test]
fn a_lab_overseer_cannot_change_a_profile() {
    let mut fx = with_profiles(&["Lean"]);
    let (eo, lo) = (fx.eo(), fx.lo("Backend"));
    let lean = fx.profiles[0].id.clone();
    fx.run(
        eo,
        r#"{"action":"EditAgent","agent":"Builder","profile":"Lean"}"#,
    );
    for profile in ["", "Lean", "Tiny"] {
        let json = format!(
            r#"{{"action":"EditAgent","agent":"Builder","name":"X","profile":"{profile}"}}"#
        );
        let (o, effects) = fx.run(lo, &json);
        assert_eq!(
            reason(&o),
            "Lab Overseers cannot change capability profiles",
            "{profile:?}"
        );
        assert!(effects.is_empty());
    }
    assert_eq!(profile_of(&fx, "Builder"), Some(lean));
}

#[test]
fn snapshots_show_profiles_and_only_the_environment_overseer_sees_the_list() {
    let mut w = world();
    let backend = w.labs[1].id;
    assert!(!build_env_snapshot(&w.input()).contains("rofile"));

    w.profiles = vec![
        CapabilityProfile::new("Lean"),
        CapabilityProfile::new("Docs"),
    ];
    for agent in &mut w.agents[2..] {
        agent.capability_profile_id = Some(w.profiles[0].id.clone());
    }
    let env = build_env_snapshot(&w.input());
    let lab = build_lab_snapshot(backend, &w.input());
    let line = |snapshot: &str, name: &str| {
        let start = format!("  - {name} ");
        let line = snapshot.lines().find(|l| l.starts_with(&start));
        line.expect("agent line").to_string()
    };
    assert!(line(&env, "Builder").contains(" profile=\"Lean\""), "{env}");
    assert!(line(&lab, "Builder").contains(" profile=\"Lean\""), "{lab}");
    assert!(
        line(&env, "Designer").contains(" profile=\"Lean\""),
        "{env}"
    );
    assert!(env.contains("Profiles: \"Lean\", \"Docs\"\n"), "{env}");
    assert!(!lab.contains("Docs"), "{lab}");
}

#[test]
fn many_profiles_do_not_break_the_snapshot_limit() {
    let mut w = world();
    w.profiles = (0..500)
        .map(|i| CapabilityProfile::new(format!("Profile number {i} with a long name")))
        .collect();
    let snapshot = build_env_snapshot(&w.input());
    assert!(snapshot.len() <= SNAPSHOT_MAX_BYTES);
    assert!(snapshot.ends_with(TRUNCATION_MARKER));
    assert!(snapshot.contains("Auto-watch default: on"), "{snapshot}");
}

#[test]
fn the_action_schema_documents_the_profile_field() {
    use agent_lab::overseer::knowledge::ACTIONS_SCHEMA;
    let row = |action: &str| {
        let start = format!("| `{action}` |");
        ACTIONS_SCHEMA
            .lines()
            .find(|l| l.starts_with(&start))
            .unwrap()
    };
    assert!(row("CreateAgent").contains("`profile`?"));
    assert!(row("EditAgent").contains("`profile`?"));
    assert!(row("EditAgent").contains("no `permission_mode` or `profile`"));
}

#[test]
fn send_task_session_parses_fresh_continue_absent_and_rejects_bad_value() {
    use agent_lab::model::TaskSession;
    use agent_lab::overseer::actions::{parse_actions, OverseerAction};

    let text = r#"```agentlab-actions
[
  {"action":"SendTask","target":"Builder","prompt":"new job","session":"fresh"},
  {"action":"SendTask","target":"Builder","prompt":"follow up","session":"continue"},
  {"action":"SendTask","target":"Builder","prompt":"default"},
  {"action":"SendTask","target":"Builder","prompt":"bad","session":"reset"}
]
```"#;
    let (actions, errors) = parse_actions(text);
    assert_eq!(actions.len(), 3, "actions={actions:?} errors={errors:?}");
    assert_eq!(errors.len(), 1, "expected 1 parse error: {errors:?}");
    assert!(matches!(
        &actions[0],
        OverseerAction::SendTask {
            session: Some(TaskSession::Fresh),
            ..
        }
    ));
    assert!(matches!(
        &actions[1],
        OverseerAction::SendTask {
            session: Some(TaskSession::Continue),
            ..
        }
    ));
    assert!(matches!(
        &actions[2],
        OverseerAction::SendTask { session: None, .. }
    ));
}

#[test]
fn send_task_session_flows_to_effect_rejects_lo_fresh_and_formats_feedback() {
    use agent_lab::model::TaskSession;

    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    let builder_id = fx.agents.iter().find(|a| a.name == "Builder").unwrap().id;

    let (o, e) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"new topic","session":"fresh"}"#,
    );
    assert_eq!(
        o,
        ActionOutcome::Applied("task sent to \"Builder\" (fresh session)".to_string())
    );
    assert!(e.iter().any(|x| matches!(
        x,
        Effect::Dispatch {
            to,
            session: Some(TaskSession::Fresh),
            ..
        } if *to == builder_id
    )));

    let (o, e) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"keep going","session":"continue"}"#,
    );
    assert_eq!(
        o,
        ActionOutcome::Applied(
            "task sent to \"Builder\" (it had no session, so it starts fresh)".to_string()
        )
    );
    assert!(e.iter().any(|x| matches!(
        x,
        Effect::Dispatch {
            to,
            session: Some(TaskSession::Continue),
            ..
        } if *to == builder_id
    )));

    fx.agents
        .iter_mut()
        .find(|a| a.id == builder_id)
        .unwrap()
        .session_id = Some("sess-42".to_string());
    let (o, _) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"part 2","session":"continue"}"#,
    );
    assert_eq!(
        o,
        ActionOutcome::Applied("task sent to \"Builder\" (continues its session)".to_string())
    );

    let (o, e) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"plain"}"#,
    );
    assert_eq!(
        o,
        ActionOutcome::Applied("task sent to \"Builder\"".to_string())
    );
    assert!(e.iter().any(|x| matches!(
        x,
        Effect::Dispatch {
            to,
            session: None,
            ..
        } if *to == builder_id
    )));

    fx.agents
        .iter_mut()
        .find(|a| a.id == lo)
        .unwrap()
        .session_id = Some("lo-sess".to_string());
    let (o, e) = fx.run(
        eo,
        r#"{"action":"SendTask","target":"Backend","prompt":"start over","session":"fresh"}"#,
    );
    assert!(
        matches!(&o, ActionOutcome::Rejected(msg) if msg.contains("worker") || msg.contains("Lab Overseer")),
        "expected clear worker-only rejection, got: {o:?}"
    );
    assert!(e.is_empty());
    assert_eq!(
        fx.agents
            .iter()
            .find(|a| a.id == lo)
            .unwrap()
            .session_id
            .as_deref(),
        Some("lo-sess")
    );

    fx.statuses.insert(builder_id, AgentStatus::Thinking);
    let (o, e) = fx.run(
        lo,
        r#"{"action":"SendTask","target":"Builder","prompt":"busy","session":"fresh"}"#,
    );
    assert!(rejected(&o), "{o:?}");
    assert!(e.is_empty());
    assert_eq!(
        fx.agents
            .iter()
            .find(|a| a.id == builder_id)
            .unwrap()
            .session_id
            .as_deref(),
        Some("sess-42")
    );
}

#[test]
fn snapshots_show_worker_session_size_and_idle_time() {
    let mut w = world();
    let backend = w.labs[1].id;
    let builder_id = w.agents[2].id;
    w.agents[2].session_id = Some("sess-builder".to_string());
    let mut stats = AgentUsageStats::empty(builder_id);
    stats.last_context_tokens = 85_000;
    stats.last_active = Some(chrono::Utc::now() - chrono::Duration::minutes(12));
    w.usage_stats.insert(builder_id, stats);

    let env = build_env_snapshot(&w.input());
    let lab = build_lab_snapshot(backend, &w.input());
    let line = |snapshot: &str, name: &str| {
        let start = format!("  - {name} ");
        snapshot
            .lines()
            .find(|l| l.starts_with(&start))
            .expect("agent line")
            .to_string()
    };

    assert!(
        line(&env, "Builder").contains(" session=85K idle=12m"),
        "{env}"
    );
    assert!(
        line(&lab, "Builder").contains(" session=85K idle=12m"),
        "{lab}"
    );
    assert!(line(&env, "Designer").contains(" session=none"), "{env}");
    w.agents[2].provider = Provider::Hermes;
    let with_hermes = build_env_snapshot(&w.input());
    assert!(
        line(&with_hermes, "Builder").contains(" session=unknown idle=12m"),
        "{with_hermes}"
    );
    assert!(!line(&env, "Overseer").contains("session="), "{env}");
    assert!(!line(&lab, "Overseer").contains("session="), "{lab}");
}

#[test]
fn snapshot_cap_still_holds_with_worker_sessions() {
    let mut w = world();
    let backend = w.labs[1].id;
    for i in 0..200 {
        let mut worker = AgentConfig::new(backend, format!("Worker-{i}"), "Eng", Provider::Claude);
        worker.session_id = Some(format!("sess-{i}"));
        let mut stats = AgentUsageStats::empty(worker.id);
        stats.last_context_tokens = 85_000;
        stats.last_active = Some(chrono::Utc::now() - chrono::Duration::minutes(12));
        w.usage_stats.insert(worker.id, stats);
        w.agents.push(worker);
    }
    let env = build_env_snapshot(&w.input());
    assert!(env.len() <= SNAPSHOT_MAX_BYTES);
    assert!(env.ends_with(TRUNCATION_MARKER));
}

#[test]
fn knowledge_packs_document_task_session_choice() {
    use agent_lab::overseer::knowledge::ACTIONS_SCHEMA;

    let row = ACTIONS_SCHEMA
        .lines()
        .find(|l| l.starts_with("| `SendTask` |"))
        .unwrap();
    assert!(row.contains("`session`?"), "{row}");
    for pack in [LAB_OVERSEER_PACK, ENV_OVERSEER_PACK] {
        assert!(pack.contains("session"), "pack must mention session");
        assert!(pack.contains("\"fresh\""), "pack must mention \"fresh\"");
        assert!(
            pack.contains("\"continue\""),
            "pack must mention \"continue\""
        );
    }
}

#[test]
fn second_send_task_to_same_worker_in_one_reply_is_rejected() {
    use agent_lab::model::TaskSession;
    use agent_lab::overseer::executor::process_reply;

    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    let reply = r#"```agentlab-actions
[
  {"action":"SendTask","target":"Builder","prompt":"first","session":"fresh"},
  {"action":"SendTask","target":"Builder","prompt":"second","session":"continue"}
]
```"#;
    let report = {
        let (mut w, g) = fx.world();
        process_reply(&mut w, g, lo, reply, Instant::now())
    };
    assert_eq!(report.results.len(), 2);
    assert!(matches!(report.results[0].1, ActionOutcome::Applied(_)));
    assert!(
        matches!(&report.results[1].1, ActionOutcome::Rejected(msg) if msg.contains("already")),
        "expected duplicate-target rejection, got: {:?}",
        report.results[1].1
    );
    let dispatches: Vec<_> = report
        .effects
        .iter()
        .filter(|e| matches!(e, Effect::Dispatch { .. }))
        .collect();
    assert_eq!(dispatches.len(), 1);
    assert!(matches!(
        dispatches[0],
        Effect::Dispatch {
            session: Some(TaskSession::Fresh),
            ..
        }
    ));

    let two_workers = r#"```agentlab-actions
[
  {"action":"SendTask","target":"Builder","prompt":"a","session":"fresh"},
  {"action":"SendTask","target":"Designer","prompt":"b","session":"fresh"}
]
```"#;
    let report2 = {
        let (mut w, g) = fx.world();
        process_reply(&mut w, g, eo, two_workers, Instant::now())
    };
    assert!(matches!(report2.results[0].1, ActionOutcome::Applied(_)));
    assert!(matches!(report2.results[1].1, ActionOutcome::Applied(_)));
}

#[test]
fn rejected_first_send_task_does_not_block_valid_second_to_same_worker() {
    use agent_lab::overseer::executor::process_reply;

    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");

    let eo_reply = r#"```agentlab-actions
[
  {"action":"SendTask","target":"Backend","prompt":"nope","session":"fresh"},
  {"action":"SendTask","target":"Backend","prompt":"valid","session":"continue"}
]
```"#;
    let eo_report = {
        let (mut w, g) = fx.world();
        process_reply(&mut w, g, eo, eo_reply, Instant::now())
    };
    assert_eq!(eo_report.results.len(), 2);
    assert!(rejected(&eo_report.results[0].1));
    assert!(matches!(eo_report.results[1].1, ActionOutcome::Applied(_)));

    let lo_reply = r#"```agentlab-actions
[
  {"action":"SendTask","target":"Builder","prompt":"   ","session":"fresh"},
  {"action":"SendTask","target":"Builder","prompt":"real task","session":"fresh"}
]
```"#;
    let lo_report = {
        let (mut w, g) = fx.world();
        process_reply(&mut w, g, lo, lo_reply, Instant::now())
    };
    assert_eq!(lo_report.results.len(), 2);
    assert!(rejected(&lo_report.results[0].1));
    assert!(matches!(lo_report.results[1].1, ActionOutcome::Applied(_)));
}

#[test]
fn lab_overseer_can_create_and_trigger_scoped_workflows_and_rejects_out_of_scope() {
    use agent_lab::model::WorkflowStep;
    use agent_lab::overseer::guard::{TaskOrigin, MAX_TASKS_PER_MINUTE};

    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    let backend_id = fx.labs.iter().find(|l| l.name == "Backend").unwrap().id;
    let frontend_id = fx.labs.iter().find(|l| l.name == "Frontend").unwrap().id;
    let builder_id = fx.agents.iter().find(|a| a.name == "Builder").unwrap().id;
    let designer_id = fx.agents.iter().find(|a| a.name == "Designer").unwrap().id;

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"BackendCheck","steps":[{"agent":"Builder","prompt":"run tests"}]}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "got {o:?}");
    let created = fx
        .workflows
        .iter()
        .find(|w| w.name == "BackendCheck")
        .expect("workflow created");
    assert_eq!(created.lab_id, Some(backend_id));
    assert_eq!(created.steps.len(), 1);
    assert_eq!(created.steps[0].agent_id, builder_id);

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"BackendExplicit","lab":"Backend","trigger":{"type":"interval","minutes":30},"steps":[{"agent":"Builder","prompt":"lint"}],"enabled":true}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "got {o:?}");

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"CrossLab","lab":"Frontend","steps":[{"agent":"Builder","prompt":"x"}]}"#,
    );
    assert!(rejected(&o), "other lab must be rejected: {o:?}");

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"CmdWf","lab":"Command Lab","steps":[{"agent":"Builder","prompt":"x"}]}"#,
    );
    assert!(rejected(&o), "command lab must be rejected: {o:?}");

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"ForeignStep","steps":[{"agent":"Designer","prompt":"x"}]}"#,
    );
    assert!(
        rejected(&o),
        "other lab worker step must be rejected: {o:?}"
    );

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"OverseerStep","steps":[{"agent":"Backend Overseer","prompt":"x"}]}"#,
    );
    assert!(rejected(&o), "overseer step must be rejected: {o:?}");

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"EmptySteps","steps":[]}"#,
    );
    assert!(rejected(&o), "empty steps must be rejected: {o:?}");

    let (o, _) = fx.run(lo, r#"{"action":"SetScheduler","enabled":true}"#);
    assert!(rejected(&o), "SetScheduler must remain EO-only: {o:?}");

    let (o, eff) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"BackendCheck","input":"check all"}"#,
    );
    assert!(matches!(o, ActionOutcome::Applied(_)), "got {o:?}");
    assert!(matches!(
        eff.as_slice(),
        [Effect::TriggerWorkflow {
            origin_depth: 1,
            input,
            ..
        }] if input == "check all"
    ));

    let mut fe_wf = Workflow::new("FrontendFlow");
    fe_wf.lab_id = Some(frontend_id);
    fe_wf.steps.push(WorkflowStep::new(0, designer_id, "build"));
    fx.store.upsert_workflow(&fe_wf).unwrap();
    fx.workflows.push(fe_wf);
    let (o, _) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"FrontendFlow"}"#,
    );
    assert!(rejected(&o), "other lab workflow must be rejected: {o:?}");

    let mut unassigned_wf = Workflow::new("UnassignedFlow");
    unassigned_wf
        .steps
        .push(WorkflowStep::new(0, builder_id, "build"));
    fx.store.upsert_workflow(&unassigned_wf).unwrap();
    fx.workflows.push(unassigned_wf);
    let (o, _) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"UnassignedFlow"}"#,
    );
    assert!(rejected(&o), "unassigned workflow must be rejected: {o:?}");

    let mut edited_wf = Workflow::new("EditedForeignStep");
    edited_wf.lab_id = Some(backend_id);
    edited_wf
        .steps
        .push(WorkflowStep::new(0, builder_id, "step 1"));
    edited_wf
        .steps
        .push(WorkflowStep::new(1, designer_id, "step 2"));
    fx.store.upsert_workflow(&edited_wf).unwrap();
    fx.workflows.push(edited_wf);
    let (o, _) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"EditedForeignStep"}"#,
    );
    assert!(
        rejected(&o),
        "own-lab workflow edited with foreign worker must be rejected at trigger time: {o:?}"
    );

    let mut empty_wf = Workflow::new("EditedEmptySteps");
    empty_wf.lab_id = Some(backend_id);
    fx.store.upsert_workflow(&empty_wf).unwrap();
    fx.workflows.push(empty_wf);
    let (o, _) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"EditedEmptySteps"}"#,
    );
    assert!(rejected(&o), "empty-step workflow must be rejected: {o:?}");

    let mut overseer_step_wf = Workflow::new("EditedOverseerStep");
    overseer_step_wf.lab_id = Some(backend_id);
    overseer_step_wf.steps.push(WorkflowStep::new(0, lo, "bad"));
    fx.store.upsert_workflow(&overseer_step_wf).unwrap();
    fx.workflows.push(overseer_step_wf);
    let (o, _) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"EditedOverseerStep"}"#,
    );
    assert!(
        rejected(&o),
        "workflow with overseer step must be rejected at trigger time: {o:?}"
    );

    let max_d = fx.guard.max_depth();
    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: None,
            depth: max_d,
        },
    );
    let (o, _) = fx.run(
        lo,
        r#"{"action":"TriggerWorkflow","workflow":"BackendCheck"}"#,
    );
    assert!(
        rejected(&o),
        "depth limit must reject TriggerWorkflow: {o:?}"
    );

    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: None,
            depth: 0,
        },
    );
    let mut succeeded = 0usize;
    let mut rate_rejected = false;
    for _ in 0..=MAX_TASKS_PER_MINUTE {
        let (o, _) = fx.run(
            lo,
            r#"{"action":"TriggerWorkflow","workflow":"BackendCheck"}"#,
        );
        if matches!(o, ActionOutcome::Applied(_)) {
            succeeded += 1;
        } else {
            rate_rejected = true;
            break;
        }
    }
    assert!(succeeded < MAX_TASKS_PER_MINUTE && rate_rejected);

    let (o, eff) = fx.run(
        eo,
        r#"{"action":"TriggerWorkflow","workflow":"UnassignedFlow"}"#,
    );
    assert!(
        matches!(o, ActionOutcome::Applied(_)),
        "EO unchanged: {o:?}"
    );
    assert!(matches!(
        eff.as_slice(),
        [Effect::TriggerWorkflow {
            origin_depth: 0,
            ..
        }]
    ));
}

#[tokio::test]
async fn workflow_step_execution_propagates_origin_depth_to_events() {
    use agent_lab::model::WorkflowStep;
    use agent_lab::runtime::protocol::{RuntimeEvent, TurnOutcome, TurnRequest};
    use agent_lab::runtime::scheduler::{execute_workflow_with_depth, StepExecutor};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct DummyExec;
    impl StepExecutor for DummyExec {
        fn execute_step(
            &self,
            _req: TurnRequest,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TurnOutcome, String>> + Send>>
        {
            Box::pin(async {
                Ok(TurnOutcome {
                    final_text: "done".to_string(),
                    session_id: None,
                    usage: Default::default(),
                    duration_secs: 0.1,
                    permission_blocked: None,
                })
            })
        }
    }

    let fx = Fx::new();
    let backend_id = fx.labs.iter().find(|l| l.name == "Backend").unwrap().id;
    let builder_id = fx.agents.iter().find(|a| a.name == "Builder").unwrap().id;
    let mut wf = Workflow::new("DepthFlow");
    wf.lab_id = Some(backend_id);
    wf.steps.push(WorkflowStep::new(0, builder_id, "step 1"));
    wf.steps.push(WorkflowStep::new(1, builder_id, "step 2"));
    fx.store.upsert_workflow(&wf).unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let run = execute_workflow_with_depth(
        wf,
        String::new(),
        "Overseer".to_string(),
        4,
        fx.store.clone(),
        Arc::new(DummyExec),
        tx,
    )
    .await;
    assert_eq!(run.step_runs.len(), 2);

    let mut depths = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let RuntimeEvent::WorkflowTriggeredMessage { origin_depth, .. } = ev {
            depths.push(origin_depth);
        }
    }
    assert_eq!(depths, vec![4, 4]);
}

#[test]
fn lab_overseer_create_workflow_enforces_depth_rate_cap_and_min_schedule() {
    use agent_lab::overseer::executor::{MAX_WORKFLOWS_PER_LAB, MIN_LO_WORKFLOW_INTERVAL_MINS};
    use agent_lab::overseer::guard::{TaskOrigin, MAX_TASKS_PER_MINUTE};

    let mut fx = Fx::new();
    let eo = fx.eo();
    let lo = fx.lo("Backend");
    let backend_id = fx.labs.iter().find(|l| l.name == "Backend").unwrap().id;
    let builder_id = fx.agents.iter().find(|a| a.name == "Builder").unwrap().id;

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"TooFastInterval","trigger":{"type":"interval","minutes":5},"steps":[{"agent":"Builder","prompt":"x"}],"enabled":true}"#,
    );
    assert!(
        rejected(&o),
        "interval < {MIN_LO_WORKFLOW_INTERVAL_MINS}m must be rejected: {o:?}"
    );

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"TooFastCron","trigger":{"type":"cron","expression":"*/5 * * * *"},"steps":[{"agent":"Builder","prompt":"x"}],"enabled":true}"#,
    );
    assert!(
        rejected(&o),
        "cron < {MIN_LO_WORKFLOW_INTERVAL_MINS}m must be rejected: {o:?}"
    );

    for (name, expr) in [
        ("LateShortGapCron", "0,59 1,3,5,7,8,9,10,11 * * *"),
        ("FutureYearEveryMin", "0 * * * 2 * 2027"),
        ("LeapDayEveryMin", "* * 29 2 *"),
        ("MidnightWrapShortGap", "5,55 0,23 * * *"),
    ] {
        let json = format!(
            r#"{{"action":"CreateWorkflow","name":"{name}","trigger":{{"type":"cron","expression":"{expr}"}},"steps":[{{"agent":"Builder","prompt":"x"}}],"enabled":true}}"#
        );
        let (o, _) = fx.run(lo, &json);
        assert!(
            rejected(&o),
            "cron {expr:?} ({name}) must be rejected: {o:?}"
        );
    }

    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"NeverFiresEnabled","trigger":{"type":"cron","expression":"0 0 31 2 *"},"steps":[{"agent":"Builder","prompt":"x"}],"enabled":true}"#,
    );
    assert!(
        matches!(&o, ActionOutcome::Rejected(msg) if msg.contains("never fires")),
        "enabled never-firing cron must be rejected with reason: {o:?}"
    );

    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: None,
            depth: 3,
        },
    );
    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"ValidCron","trigger":{"type":"cron","expression":"0 */2 * * *"},"steps":[{"agent":"Builder","prompt":"x"}],"enabled":true}"#,
    );
    assert!(
        matches!(o, ActionOutcome::Applied(_)),
        "2h cron should pass: {o:?}"
    );
    let created_wf = fx
        .store
        .load_all_workflows()
        .unwrap()
        .into_iter()
        .find(|w| w.name == "ValidCron")
        .expect("ValidCron persisted");
    assert_eq!(created_wf.origin_depth, 4);

    let max_d = fx.guard.max_depth();
    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: None,
            depth: max_d,
        },
    );
    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"AtMaxDepth","steps":[{"agent":"Builder","prompt":"x"}]}"#,
    );
    assert!(
        rejected(&o),
        "CreateWorkflow at max depth must be rejected: {o:?}"
    );

    fx.guard.set_origin(
        lo,
        TaskOrigin {
            sender: None,
            depth: 0,
        },
    );
    let mut created_in_burst = 0usize;
    let mut rate_hit = false;
    for i in 0..=MAX_TASKS_PER_MINUTE {
        let json = format!(
            r#"{{"action":"CreateWorkflow","name":"Burst{i}","steps":[{{"agent":"Builder","prompt":"x"}}]}}"#
        );
        let (o, _) = fx.run(lo, &json);
        if matches!(o, ActionOutcome::Applied(_)) {
            created_in_burst += 1;
        } else {
            rate_hit = true;
            break;
        }
    }
    assert!(created_in_burst < MAX_TASKS_PER_MINUTE && rate_hit);

    fx.guard = agent_lab::overseer::guard::DispatchGuard::default();
    while fx
        .workflows
        .iter()
        .filter(|w| w.lab_id == Some(backend_id))
        .count()
        < MAX_WORKFLOWS_PER_LAB
    {
        let mut wf = Workflow::new(format!("Fill{}", fx.workflows.len()));
        wf.lab_id = Some(backend_id);
        wf.steps
            .push(agent_lab::model::WorkflowStep::new(0, builder_id, "x"));
        fx.store.upsert_workflow(&wf).unwrap();
        fx.workflows.push(wf);
    }
    let (o, _) = fx.run(
        lo,
        r#"{"action":"CreateWorkflow","name":"OverCap","steps":[{"agent":"Builder","prompt":"x"}]}"#,
    );
    assert!(rejected(&o), "per-lab cap must reject: {o:?}");

    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateWorkflow","name":"EoFast","lab":"Backend","trigger":{"type":"interval","minutes":1},"steps":[{"agent":"Builder","prompt":"x"}],"enabled":true}"#,
    );
    assert!(
        matches!(o, ActionOutcome::Applied(_)),
        "EO must remain unrestricted: {o:?}"
    );
    let eo_wf = fx
        .store
        .load_all_workflows()
        .unwrap()
        .into_iter()
        .find(|w| w.name == "EoFast")
        .expect("EoFast persisted");
    assert_eq!(eo_wf.origin_depth, 0);

    let (o, _) = fx.run(
        eo,
        r#"{"action":"CreateWorkflow","name":"EoNeverFires","lab":"Backend","trigger":{"type":"cron","expression":"0 0 31 2 *"},"steps":[{"agent":"Builder","prompt":"x"}],"enabled":true}"#,
    );
    assert!(
        matches!(o, ActionOutcome::Applied(_)),
        "EO never-firing cron stays unchanged: {o:?}"
    );
}

#[test]
fn scheduled_workflow_starts_from_persisted_origin_depth() {
    use agent_lab::model::{WorkflowStep, WorkflowTrigger};
    use agent_lab::runtime::{spawn_runtime, RuntimeEvent};
    use std::time::Duration;

    let fx = Fx::new();
    let backend_id = fx.labs.iter().find(|l| l.name == "Backend").unwrap().id;
    let builder_id = fx.agents.iter().find(|a| a.name == "Builder").unwrap().id;
    let mut wf = Workflow::new("ScheduledDepthFlow");
    wf.lab_id = Some(backend_id);
    wf.origin_depth = 5;
    wf.enabled = true;
    wf.trigger = WorkflowTrigger::Interval { minutes: 60 };
    wf.next_run_at = Some(chrono::Utc::now() - chrono::Duration::seconds(30));
    wf.steps.push(WorkflowStep::new(0, builder_id, "scheduled"));
    fx.store.upsert_workflow(&wf).unwrap();

    let mut handle = spawn_runtime(fx.store.clone(), true);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen_depth = None;
    while Instant::now() < deadline {
        if let Some(RuntimeEvent::WorkflowTriggeredMessage {
            agent_id,
            origin_depth,
            ..
        }) = handle.try_recv_event()
        {
            if agent_id == builder_id {
                seen_depth = Some(origin_depth);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen_depth, Some(5));
}

#[test]
fn runtime_manager_trigger_workflow_command_propagates_origin_depth() {
    use agent_lab::model::WorkflowStep;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, RuntimeEvent};
    use std::time::Duration;

    let fx = Fx::new();
    let backend_id = fx.labs.iter().find(|l| l.name == "Backend").unwrap().id;
    let builder_id = fx.agents.iter().find(|a| a.name == "Builder").unwrap().id;
    let mut wf = Workflow::new("ManagerDepthFlow");
    wf.lab_id = Some(backend_id);
    wf.steps.push(WorkflowStep::new(0, builder_id, "hi"));
    fx.store.upsert_workflow(&wf).unwrap();

    let mut handle = spawn_runtime(fx.store.clone(), false);
    handle.send(RuntimeCommand::TriggerWorkflow {
        workflow_id: wf.id,
        initial_input: String::new(),
        trigger_source: "Overseer".to_string(),
        origin_depth: 6,
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen_depth = None;
    while Instant::now() < deadline {
        if let Some(RuntimeEvent::WorkflowTriggeredMessage { origin_depth, .. }) =
            handle.try_recv_event()
        {
            seen_depth = Some(origin_depth);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen_depth, Some(6));
}

impl Fx {
    fn run_approved(&mut self, actor: Uuid, json: &str) -> ActionOutcome {
        let action: OverseerAction = serde_json::from_str(json).unwrap();
        let (mut w, g) = self.world();
        execute_action(&mut w, g, actor, &action, true, Instant::now()).0
    }

    fn agent(&self, name: &str) -> Option<&AgentConfig> {
        self.agents.iter().find(|a| a.name == name)
    }

    fn change(&mut self, name: &str, change: impl FnOnce(&mut AgentConfig)) {
        let agent = self.agents.iter_mut().find(|a| a.name == name).unwrap();
        change(agent);
        self.store.upsert_agent(agent).unwrap();
    }

    fn overseer(&self, kind: AgentKind) -> Uuid {
        self.agents.iter().find(|a| a.kind == kind).unwrap().id
    }

    fn lab_overseer_of(&self, worker: &str) -> Uuid {
        let lab = self.agent(worker).unwrap().lab_id;
        let is_lo = |a: &&AgentConfig| a.lab_id == lab && a.kind == AgentKind::LabOverseer;
        self.agents.iter().find(is_lo).unwrap().id
    }
}

fn rejection(o: &ActionOutcome) -> &str {
    match o {
        ActionOutcome::Rejected(why) => why,
        other => panic!("not rejected: {other:?}"),
    }
}

fn assert_waits_for_bypass(o: &ActionOutcome) {
    assert!(
        matches!(o, ActionOutcome::Pending(why) if why.contains("bypass")),
        "{o:?}"
    );
}

#[test]
fn a_created_hermes_worker_gets_its_defaults_only_after_approval() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    for mode in ["", r#","permission_mode":"bypass""#] {
        let name = format!("Hera{}", mode.len());
        let json = format!(
            r#"{{"action":"CreateAgent","lab":"Backend","name":"{name}","provider":"hermes"{mode}}}"#
        );
        assert_waits_for_bypass(&fx.run(eo, &json).0);
        assert!(fx.agent(&name).is_none());

        let o = fx.run_approved(eo, &json);
        assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
        let agent = fx.agent(&name).unwrap();
        assert_eq!(agent.provider, Provider::Hermes);
        assert_eq!(agent.kind, AgentKind::Worker);
        assert_eq!(agent.model.as_deref(), Some("qwen4"));
        assert_eq!(agent.effort, Some(EffortLevel::Low));
        assert_eq!(agent.permission_mode, PermissionMode::Bypass);
    }

    let json = r#"{"action":"CreateAgent","lab":"Backend","name":"Gli","provider":"hermes","model":"glimmer","effort":"high","permission_mode":"auto"}"#;
    let (o, _) = fx.run(eo, json);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    let agent = fx.agent("Gli").unwrap();
    assert_eq!(agent.model.as_deref(), Some("glimmer"));
    assert_eq!(agent.effort, Some(EffortLevel::High));
    assert_eq!(agent.permission_mode, PermissionMode::Auto);
}

#[test]
fn switching_an_agent_to_hermes_waits_for_approval_from_every_mode() {
    for (mode, named) in PermissionMode::ALL
        .into_iter()
        .flat_map(|m| [(m, ""), (m, r#","permission_mode":"bypass""#)])
    {
        let mut fx = Fx::new();
        let eo = fx.overseer(AgentKind::EnvOverseer);
        fx.change("Builder", |a| {
            a.permission_mode = mode;
            a.model = Some("opus".to_string());
            a.session_id = Some("old".to_string());
            a.capability_profile_id = Some("lean".to_string());
        });
        let json = format!(
            r#"{{"action":"EditAgent","agent":"Builder","role":"Local","provider":"hermes"{named}}}"#
        );
        assert_waits_for_bypass(&fx.run(eo, &json).0);
        let agent = fx.agent("Builder").unwrap();
        assert_eq!(
            (agent.provider, agent.permission_mode),
            (Provider::Claude, mode)
        );
        assert_eq!(fx.store.load_all_agents().unwrap().len(), fx.agents.len());

        let o = fx.run_approved(eo, &json);
        assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
        let agent = fx.agent("Builder").unwrap();
        assert_eq!(agent.provider, Provider::Hermes);
        assert_eq!(agent.permission_mode, PermissionMode::Bypass);
        assert_eq!(agent.model.as_deref(), Some("qwen4"));
        assert_eq!(agent.effort, Some(EffortLevel::Low));
        assert_eq!(agent.session_id, None);
        assert_eq!(agent.capability_profile_id, None);
    }
}

#[test]
fn a_hermes_worker_is_edited_within_its_limits() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    let json = r#"{"action":"EditAgent","agent":"Builder","provider":"hermes","permission_mode":"accept_edits"}"#;
    let (o, _) = fx.run(eo, json);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");

    fx.profiles = vec![CapabilityProfile::new("Lean")];
    for (field, reason) in [
        (r#""permission_mode":"plan""#, "cannot enforce"),
        (r#""permission_mode":"sandbox""#, "cannot enforce"),
        (r#""profile":"Lean""#, "capability profile"),
    ] {
        let edit = format!(r#"{{"action":"EditAgent","agent":"Builder",{field}}}"#);
        let create = format!(
            r#"{{"action":"CreateAgent","lab":"Backend","name":"X","provider":"hermes",{field}}}"#
        );
        for json in [edit, create] {
            let (o, _) = fx.run(eo, &json);
            assert!(rejection(&o).contains(reason), "{json}: {o:?}");
        }
    }

    let json =
        r#"{"action":"EditAgent","agent":"Builder","model":"","profile":"","provider":"hermes"}"#;
    let (o, _) = fx.run(eo, json);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    let agent = fx.agent("Builder").unwrap();
    assert_eq!(agent.model.as_deref(), Some("qwen4"));
    assert_eq!(agent.permission_mode, PermissionMode::AcceptEdits);

    let json = r#"{"action":"EditAgent","agent":"Builder","permission_mode":"bypass"}"#;
    assert_waits_for_bypass(&fx.run(eo, json).0);
}

#[test]
fn leaving_hermes_does_not_take_its_bypass_along() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    let to_hermes = r#"{"action":"EditAgent","agent":"Builder","provider":"hermes"}"#;
    fx.run_approved(eo, to_hermes);
    assert_eq!(fx.agent("Builder").unwrap().provider, Provider::Hermes);
    let json = r#"{"action":"EditAgent","agent":"Builder","provider":"claude","permission_mode":"bypass"}"#;
    assert_waits_for_bypass(&fx.run(eo, json).0);
    let json = r#"{"action":"EditAgent","agent":"Builder","provider":"claude"}"#;
    let (o, _) = fx.run(eo, json);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    let agent = fx.agent("Builder").unwrap();
    assert_eq!(agent.permission_mode, PermissionMode::AcceptEdits);
    assert_eq!((agent.model.clone(), agent.effort), (None, None));
}

#[test]
fn switching_between_claude_and_agy_works_as_before() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    fx.change("Builder", |a| {
        a.permission_mode = PermissionMode::Bypass;
        a.effort = Some(EffortLevel::High);
    });
    let json = r#"{"action":"EditAgent","agent":"Builder","provider":"agy"}"#;
    let (o, _) = fx.run(eo, json);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    let agent = fx.agent("Builder").unwrap();
    assert_eq!(agent.permission_mode, PermissionMode::Bypass);
    assert_eq!(agent.effort, Some(EffortLevel::High));
}

#[test]
fn overseers_cannot_run_on_hermes_and_lab_overseers_cannot_switch_to_it() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    let lo = fx.lab_overseer_of("Builder");
    let root = fx.root.display().to_string();
    let labs = fx.labs.len();
    for json in [
        format!(
            r#"{{"action":"CreateLab","name":"New","root_path":"{root}","lo_provider":"hermes"}}"#
        ),
        format!(r#"{{"action":"EditAgent","agent":"{lo}","provider":"hermes"}}"#),
        format!(
            r#"{{"action":"EditAgent","agent":"{lo}","provider":"hermes","permission_mode":"auto"}}"#
        ),
    ] {
        let o = fx.run(eo, &json).0;
        assert!(
            rejection(&o).contains("overseers cannot run on hermes"),
            "{o:?}"
        );
        let o = fx.run_approved(eo, &json);
        assert!(
            rejection(&o).contains("overseers cannot run on hermes"),
            "{o:?}"
        );
    }
    assert_eq!(fx.labs.len(), labs);

    let to_hermes = r#"{"action":"EditAgent","agent":"Builder","provider":"hermes"}"#;
    let o = fx.run(lo, to_hermes).0;
    assert!(rejection(&o).contains("Environment Overseer"), "{o:?}");
    fx.run_approved(eo, to_hermes);
    let away = r#"{"action":"EditAgent","agent":"Builder","provider":"claude"}"#;
    let o = fx.run(lo, away).0;
    assert!(rejection(&o).contains("Environment Overseer"), "{o:?}");
    let model = r#"{"action":"EditAgent","agent":"Builder","model":"glimmer"}"#;
    let (o, _) = fx.run(lo, model);
    assert!(matches!(o, ActionOutcome::Applied(_)), "{o:?}");
    assert_eq!(
        fx.agent("Builder").unwrap().permission_mode,
        PermissionMode::Bypass
    );
}

#[test]
fn an_unknown_provider_is_answered_with_all_three_names() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    let json = r#"{"action":"CreateAgent","lab":"Backend","name":"X","provider":"gpt"}"#;
    let o = fx.run(eo, json).0;
    for name in ["\"claude\"", "\"agy\"", "\"hermes\""] {
        assert!(rejection(&o).contains(name), "{o:?}");
    }
}

#[test]
fn a_waiting_or_loading_hermes_worker_is_shown_and_gets_no_second_task() {
    let mut fx = Fx::new();
    let eo = fx.overseer(AgentKind::EnvOverseer);
    let lo = fx.lab_overseer_of("Builder");
    fx.run_approved(
        eo,
        r#"{"action":"EditAgent","agent":"Builder","provider":"hermes"}"#,
    );
    let builder = fx.agent("Builder").unwrap().id;
    let model = "qwen4".to_string();
    let waiting = AgentStatus::Waiting {
        model: model.clone(),
        place: 2,
        held_until: None,
    };
    for (status, shown) in [
        (waiting, "Waiting for qwen4 #2"),
        (AgentStatus::Loading { model }, "Loading qwen4"),
    ] {
        fx.statuses.insert(builder, status);
        let input = SnapshotInput {
            labs: &fx.labs,
            agents: &fx.agents,
            links: &[],
            workflows: &[],
            statuses: &fx.statuses,
            messages: &HashMap::new(),
            scheduler_enabled: false,
            theme_name: "Phosphor CRT",
            auto_watch_default: false,
            custom_presets: &[],
            usage_stats: &HashMap::new(),
            profiles: &[],
            memory: &[],
            memory_auto_prune: true,
        };
        let lab_id = fx.agent("Builder").unwrap().lab_id;
        for text in [
            build_env_snapshot(&input),
            build_lab_snapshot(lab_id, &input),
        ] {
            assert!(text.contains("hermes") && text.contains(shown), "{text}");
        }
        for actor in [eo, lo] {
            let json = r#"{"action":"SendTask","target":"Builder","prompt":"go"}"#;
            let o = fx.run(actor, json).0;
            assert!(rejection(&o).contains("is busy"), "{o:?}");
        }
    }
}

#[test]
fn overseer_instructions_explain_hermes_and_its_limits() {
    let on_one_line = |pack: String| pack.split_whitespace().collect::<Vec<_>>().join(" ");
    let eo = on_one_line(agent_lab::overseer::knowledge::env_pack());
    let lo = on_one_line(agent_lab::overseer::knowledge::lab_pack());
    for pack in [&eo, &lo] {
        for expected in [
            "`\"claude\"`, `\"agy\"` or `\"hermes\"`",
            "Only one Hermes turn runs at a time",
            "no read-only mode",
            "starts a fresh session",
            "Keep one model per Lab",
            "do not send the task again",
            "Overseers cannot run on `hermes`",
        ] {
            assert!(pack.contains(expected), "{expected}");
        }
    }
    assert!(eo.contains("Send its first task only after"));
}
