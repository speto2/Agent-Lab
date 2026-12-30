use agent_lab::db::Store;
use agent_lab::model::{
    AgentConfig, AgentUsageStats, ChatMessage, Lab, LabLink, LinkKind, MessageRole, Provider,
    TurnUsage, Workflow, WorkflowStep, WorkflowTrigger,
};
use std::path::PathBuf;

#[test]
fn sqlite_store_round_trip_crud() {
    let store = Store::open_in_memory().expect("open in-memory db");

    let lab_a = Lab::new("Backend Lab", PathBuf::from("/tmp/backend"), [100.0, 100.0]);
    let lab_b = Lab::new(
        "Frontend Lab",
        PathBuf::from("/tmp/frontend"),
        [700.0, 100.0],
    );
    store.upsert_lab(&lab_a).unwrap();
    store.upsert_lab(&lab_b).unwrap();

    let labs = store.load_all_labs().unwrap();
    assert_eq!(labs.len(), 2);
    assert_eq!(labs[0].name, "Backend Lab");

    let link = LabLink::new(
        lab_a.id,
        lab_b.id,
        LinkKind::SharedFolder,
        "API Schema",
        true,
    );
    store.upsert_link(&link).unwrap();
    assert_eq!(store.load_all_links().unwrap().len(), 1);

    let agent = AgentConfig::new(lab_a.id, "Nova", "Architect", Provider::Agy);
    store.upsert_agent(&agent).unwrap();
    store
        .update_agent_session(agent.id, Some("conv-abc"))
        .unwrap();
    let loaded_agents = store.load_all_agents().unwrap();
    assert_eq!(loaded_agents.len(), 1);
    assert_eq!(loaded_agents[0].session_id.as_deref(), Some("conv-abc"));

    let msg = ChatMessage::new(agent.id, MessageRole::User, "Hello world");
    store.upsert_message(&msg).unwrap();
    let msgs = store.load_messages(agent.id, 20).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].content, "Hello world");

    let mut stats = AgentUsageStats::empty(agent.id);
    stats.record_turn(
        &TurnUsage {
            input_tokens: 500,
            output_tokens: 200,
            thinking_tokens: 100,
            cache_read_tokens: 1000,
            cache_creation_tokens: 250,
            context_tokens: 1750,
            total_tokens: 800,
            tool_calls: 3,
        },
        4.2,
    );
    store.upsert_usage_stats(&stats).unwrap();
    let loaded_stats = store.load_all_usage_stats().unwrap();
    assert_eq!(loaded_stats.len(), 1);
    assert_eq!(loaded_stats[0].total_turns, 1);
    assert_eq!(loaded_stats[0].total_tool_calls, 3);
    assert_eq!(loaded_stats[0].last_context_tokens, 1750);

    let mut wf = Workflow::new("Nightly Audit");
    wf.trigger = WorkflowTrigger::Cron {
        expression: "0 2 * * *".to_string(),
    };
    wf.enabled = true;
    wf.steps
        .push(WorkflowStep::new(1, agent.id, "Run tests and report"));
    store.upsert_workflow(&wf).unwrap();
    let loaded_wfs = store.load_all_workflows().unwrap();
    assert_eq!(loaded_wfs.len(), 1);
    assert_eq!(loaded_wfs[0].steps.len(), 1);

    store.set_setting("scheduler_enabled", "true").unwrap();
    assert_eq!(
        store.get_setting("scheduler_enabled").unwrap().as_deref(),
        Some("true")
    );
}

#[test]
fn delete_lab_removes_agent_messages_and_usage_stats() {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Doomed Lab", PathBuf::from("/tmp/doomed"), [0.0, 0.0]);
    let other = Lab::new("Kept Lab", PathBuf::from("/tmp/kept"), [600.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    store.upsert_lab(&other).unwrap();

    let doomed_agent = AgentConfig::new(lab.id, "Doomed", "Worker", Provider::Claude);
    let kept_agent = AgentConfig::new(other.id, "Kept", "Worker", Provider::Agy);
    for agent in [&doomed_agent, &kept_agent] {
        store.upsert_agent(agent).unwrap();
        store
            .upsert_message(&ChatMessage::new(agent.id, MessageRole::User, "hi"))
            .unwrap();
        store
            .upsert_usage_stats(&AgentUsageStats::empty(agent.id))
            .unwrap();
    }
    store
        .upsert_link(&LabLink::new(
            lab.id,
            other.id,
            LinkKind::Manual,
            "x",
            false,
        ))
        .unwrap();

    store.delete_lab(lab.id).unwrap();

    assert_eq!(store.load_all_labs().unwrap().len(), 1);
    assert!(store.load_all_links().unwrap().is_empty());
    let agents = store.load_all_agents().unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].id, kept_agent.id);
    assert_eq!(store.count_messages(doomed_agent.id).unwrap(), 0);
    assert_eq!(store.count_messages(kept_agent.id).unwrap(), 1);
    let stats = store.load_all_usage_stats().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].agent_id, kept_agent.id);
}

#[test]
fn delete_agent_removes_messages_and_usage_stats() {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp/lab"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let agent = AgentConfig::new(lab.id, "Solo", "Worker", Provider::Claude);
    store.upsert_agent(&agent).unwrap();
    store
        .upsert_message(&ChatMessage::new(agent.id, MessageRole::User, "hi"))
        .unwrap();
    store
        .upsert_usage_stats(&AgentUsageStats::empty(agent.id))
        .unwrap();

    store.delete_agent(agent.id).unwrap();

    assert!(store.load_all_agents().unwrap().is_empty());
    assert_eq!(store.count_messages(agent.id).unwrap(), 0);
    assert!(store.load_all_usage_stats().unwrap().is_empty());
}

#[test]
fn fresh_database_is_at_latest_schema_version() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
}

#[test]
fn reopening_a_file_database_keeps_data_and_version() {
    let dir = std::env::temp_dir().join(format!("agent-lab-test-{}", uuid::Uuid::new_v4()));
    let path = dir.join("agent_lab.db");
    let lab = Lab::new("Persisted", PathBuf::from("/tmp/p"), [0.0, 0.0]);
    {
        let store = Store::open(&path).unwrap();
        store.upsert_lab(&lab).unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.load_all_labs().unwrap()[0].id, lab.id);
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrations_add_columns_once_and_skip_already_applied_steps() {
    use agent_lab::db::{add_column_if_missing, run_migrations, Migration};
    use rusqlite::Connection;

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE agents (id TEXT PRIMARY KEY);")
        .unwrap();
    conn.execute("INSERT INTO agents (id) VALUES ('a1')", [])
        .unwrap();

    let migrations: &[Migration] = &[
        |_c| Ok(()),
        |c| add_column_if_missing(c, "agents", "notes", "TEXT NOT NULL DEFAULT ''"),
    ];
    run_migrations(&conn, migrations).unwrap();
    // Running again must be a no-op, not a "duplicate column" error.
    run_migrations(&conn, migrations).unwrap();
    // The helper itself is idempotent too.
    add_column_if_missing(&conn, "agents", "notes", "TEXT NOT NULL DEFAULT ''").unwrap();

    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2);
    let notes: String = conn
        .query_row("SELECT notes FROM agents WHERE id = 'a1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(notes, "");
}

#[test]
fn failed_migration_rolls_back_and_keeps_last_good_version() {
    use agent_lab::db::{run_migrations, Migration};
    use rusqlite::Connection;

    let conn = Connection::open_in_memory().unwrap();
    let migrations: &[Migration] = &[
        |c| c.execute_batch("CREATE TABLE t (id TEXT);"),
        |c| {
            c.execute_batch("CREATE TABLE half_done (id TEXT);")?;
            c.execute_batch("THIS IS NOT SQL;")
        },
    ];
    assert!(run_migrations(&conn, migrations).is_err());

    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    let half_done: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'half_done'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        half_done, 0,
        "failed migration must roll back its partial changes"
    );
}

#[test]
fn workflow_lab_attachment_round_trips_and_detaches_on_lab_delete() {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Ops Lab", PathBuf::from("/tmp/ops"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();

    let mut attached = Workflow::new("Lab Workflow");
    attached.lab_id = Some(lab.id);
    let loose = Workflow::new("Loose Workflow");
    store.upsert_workflow(&attached).unwrap();
    store.upsert_workflow(&loose).unwrap();

    let loaded = store.load_all_workflows().unwrap();
    let find = |name: &str| loaded.iter().find(|w| w.name == name).unwrap().lab_id;
    assert_eq!(find("Lab Workflow"), Some(lab.id));
    assert_eq!(find("Loose Workflow"), None);

    // Re-attaching through upsert must update the column.
    attached.lab_id = None;
    store.upsert_workflow(&attached).unwrap();
    attached.lab_id = Some(lab.id);
    store.upsert_workflow(&attached).unwrap();

    store.delete_lab(lab.id).unwrap();
    let after = store.load_all_workflows().unwrap();
    assert_eq!(after.len(), 2, "deleting a lab must keep its workflows");
    assert!(after.iter().all(|w| w.lab_id.is_none()));
}

#[test]
fn full_field_round_trip_preserves_every_persisted_field() {
    use agent_lab::model::{
        AvatarShape, EffortLevel, PermissionMode, RunStatus, StationKind, StepRun, ToolCallRecord,
        ToolCallStatus, WorkflowRun,
    };
    let store = Store::open_in_memory().unwrap();

    let mut lab = Lab::new("Full", PathBuf::from("/tmp/full"), [12.5, -40.25]);
    lab.extra_dirs = vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b c")];
    lab.canvas_size = [640.0, 480.0];
    lab.accent_color = [1, 2, 3];
    lab.pinned_mcps = vec!["github".into(), "fs".into()];
    lab.notes = "line1\nline2 'quoted' \"dq\"; DROP TABLE labs;--".into();
    lab.collapsed = true;
    store.upsert_lab(&lab).unwrap();
    assert_eq!(store.load_all_labs().unwrap(), vec![lab.clone()]);

    let mut agent = AgentConfig::new(lab.id, "Full", "Role", Provider::Claude);
    agent.model = Some("opus".into());
    agent.permission_mode = PermissionMode::Sandbox;
    agent.effort = Some(EffortLevel::XHigh);
    agent.system_prompt = "be nice".into();
    agent.extra_dirs = vec![PathBuf::from("/tmp/x")];
    agent.avatar_color = [9, 8, 7];
    agent.avatar_shape = AvatarShape::Diamond;
    agent.session_id = Some("sess-1".into());
    store.upsert_agent(&agent).unwrap();
    assert_eq!(store.load_all_agents().unwrap(), vec![agent.clone()]);

    let mut msg = ChatMessage::new(agent.id, MessageRole::WorkflowHandoff, "body");
    msg.tool_calls = vec![
        ToolCallRecord {
            id: "t1".into(),
            name: "Read".into(),
            summary: "s".into(),
            station: StationKind::Folder(PathBuf::from("/tmp/f")),
            status: ToolCallStatus::Blocked,
            started_at: chrono::Utc::now(),
            finished_at: Some(chrono::Utc::now()),
        },
        ToolCallRecord {
            id: "t2".into(),
            name: "mcp".into(),
            summary: String::new(),
            station: StationKind::Mcp("github".into()),
            status: ToolCallStatus::Running,
            started_at: chrono::Utc::now(),
            finished_at: None,
        },
    ];
    store.upsert_message(&msg).unwrap();
    assert_eq!(
        store.load_messages(agent.id, 10).unwrap(),
        vec![msg.clone()]
    );

    let mut wf = Workflow::new("Full WF");
    wf.description = "d".into();
    wf.lab_id = Some(lab.id);
    wf.enabled = true;
    wf.trigger = WorkflowTrigger::Interval { minutes: 15 };
    let mut step = WorkflowStep::new(1, agent.id, "do {{input}}");
    step.permission_override = Some(PermissionMode::Plan);
    step.timeout_secs = 42;
    step.continue_on_error = true;
    wf.steps = vec![step.clone()];
    wf.last_run_at = Some(chrono::Utc::now());
    wf.next_run_at = Some(chrono::Utc::now());
    store.upsert_workflow(&wf).unwrap();
    assert_eq!(store.load_all_workflows().unwrap(), vec![wf.clone()]);

    let run = WorkflowRun {
        id: uuid::Uuid::new_v4(),
        workflow_id: wf.id,
        workflow_name: wf.name.clone(),
        trigger_source: "Manual".into(),
        initial_input: "in".into(),
        status: RunStatus::Cancelled,
        step_runs: vec![StepRun {
            step_id: step.id,
            agent_id: agent.id,
            order: 1,
            status: RunStatus::Failed,
            rendered_prompt: "p".into(),
            output: "o".into(),
            error: Some("boom".into()),
            tokens_used: 77,
            started_at: Some(chrono::Utc::now()),
            finished_at: Some(chrono::Utc::now()),
        }],
        started_at: chrono::Utc::now(),
        finished_at: Some(chrono::Utc::now()),
    };
    store.upsert_workflow_run(&run).unwrap();
    assert_eq!(store.load_recent_workflow_runs(10).unwrap(), vec![run]);
}

#[test]
fn legacy_databases_upgrade_in_place_and_keep_their_rows() {
    use rusqlite::Connection;

    // Schema as shipped before migration v2 (workflows had no `lab_id`).
    // Cover both a pre-migration file (user_version 0) and a v1 file.
    for legacy_version in [0u32, 1] {
        let dir = std::env::temp_dir().join(format!("agent-lab-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent_lab.db");
        let wf = Workflow::new("Old Workflow");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE workflows (
                    id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL,
                    enabled INTEGER NOT NULL, trigger_json TEXT NOT NULL,
                    steps_json TEXT NOT NULL, last_run_at TEXT, next_run_at TEXT,
                    created_at TEXT NOT NULL
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows VALUES (?1, ?2, '', 1, '\"Manual\"', '[]', NULL, NULL, ?3)",
                rusqlite::params![wf.id.to_string(), wf.name, wf.created_at.to_rfc3339()],
            )
            .unwrap();
            conn.execute_batch(&format!("PRAGMA user_version = {legacy_version};"))
                .unwrap();
        }

        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap() as usize,
            agent_lab::db::MIGRATIONS.len()
        );
        let loaded = store.load_all_workflows().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Old Workflow");
        assert!(loaded[0].enabled);
        assert_eq!(loaded[0].lab_id, None);

        let mut attached = loaded[0].clone();
        let lab = Lab::new("L", PathBuf::from("/tmp/l"), [0.0, 0.0]);
        attached.lab_id = Some(lab.id);
        store.upsert_workflow(&attached).unwrap();
        assert_eq!(store.load_all_workflows().unwrap()[0].lab_id, Some(lab.id));

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn recent_messages_window_is_the_newest_n_in_chronological_order() {
    use chrono::{Duration, Utc};
    let store = Store::open_in_memory().unwrap();
    let agent = AgentConfig::new(uuid::Uuid::new_v4(), "A", "r", Provider::Agy);
    let base = Utc::now();
    for i in 0..5i64 {
        let mut m = ChatMessage::new(agent.id, MessageRole::User, format!("m{i}"));
        m.timestamp = base + Duration::milliseconds(i);
        store.upsert_message(&m).unwrap();
    }
    let got: Vec<String> = store
        .load_messages(agent.id, 3)
        .unwrap()
        .into_iter()
        .map(|m| m.content)
        .collect();
    assert_eq!(got, ["m2", "m3", "m4"]);
}

#[test]
fn messages_with_identical_timestamps_keep_insertion_order() {
    let store = Store::open_in_memory().unwrap();
    let agent = AgentConfig::new(uuid::Uuid::new_v4(), "A", "r", Provider::Agy);
    let ts = chrono::Utc::now();
    // Random ids so ordering cannot accidentally follow the primary key.
    for i in 0..6 {
        let mut m = ChatMessage::new(agent.id, MessageRole::User, format!("m{i}"));
        m.timestamp = ts;
        store.upsert_message(&m).unwrap();
    }
    let contents = |limit| -> Vec<String> {
        store
            .load_messages(agent.id, limit)
            .unwrap()
            .into_iter()
            .map(|m| m.content)
            .collect()
    };
    assert_eq!(contents(100), ["m0", "m1", "m2", "m3", "m4", "m5"]);
    assert_eq!(contents(3), ["m3", "m4", "m5"]);
}

#[test]
fn v3_migration_upgrades_pre_v3_labs_and_round_trips_collapsed() {
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-v3-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("agent_lab.db");
    let old_lab = Lab::new("Legacy Lab", PathBuf::from("/tmp/legacy"), [20.0, 30.0]);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE labs (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL,
                canvas_x REAL NOT NULL,
                canvas_y REAL NOT NULL,
                canvas_w REAL NOT NULL,
                canvas_h REAL NOT NULL,
                accent_rgb_json TEXT NOT NULL,
                pinned_mcps_json TEXT NOT NULL,
                notes TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            PRAGMA user_version = 2;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO labs VALUES (?1, ?2, ?3, '[]', 20.0, 30.0, 520.0, 360.0, '[56,189,248]', '[]', 'old note', ?4)",
            rusqlite::params![
                old_lab.id.to_string(),
                old_lab.name,
                old_lab.root_path.to_string_lossy().to_string(),
                old_lab.created_at.to_rfc3339(),
            ],
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
    let mut loaded = store.load_all_labs().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name, "Legacy Lab");
    assert_eq!(loaded[0].notes, "old note");
    assert!(!loaded[0].collapsed, "legacy labs default to expanded");

    loaded[0].collapsed = true;
    store.upsert_lab(&loaded[0]).unwrap();
    assert!(store.load_all_labs().unwrap()[0].collapsed);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

// --- Overseer: Command Lab, Environment Overseer, Lab Overseers (Phase 1) ---

use agent_lab::db::{DbError, LO_BACKFILL_PENDING_KEY};
use agent_lab::model::{AgentKind, LabKind, PermissionMode};

fn overseer_root() -> PathBuf {
    std::env::temp_dir().join(format!("agent-lab-overseer-{}", uuid::Uuid::new_v4()))
}

#[test]
fn lab_kind_auto_watch_and_agent_kind_round_trip() {
    let store = Store::open_in_memory().unwrap();
    let mut lab = Lab::new("Std", PathBuf::from("/tmp/std"), [0.0, 0.0]);
    assert_eq!(lab.kind, LabKind::Standard);
    assert_eq!(lab.auto_watch, None);
    lab.auto_watch = Some(false);
    store.upsert_lab(&lab).unwrap();
    let mut cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [0.0, 0.0]);
    cmd.auto_watch = Some(true);
    store.upsert_lab(&cmd).unwrap();

    let labs = store.load_all_labs().unwrap();
    let std_l = labs.iter().find(|l| l.id == lab.id).unwrap();
    let cmd_l = labs.iter().find(|l| l.id == cmd.id).unwrap();
    assert_eq!(std_l.kind, LabKind::Standard);
    assert_eq!(std_l.auto_watch, Some(false));
    assert_eq!(cmd_l.kind, LabKind::Command);
    assert_eq!(cmd_l.auto_watch, Some(true));

    let mut a = AgentConfig::new(lab.id, "W", "r", Provider::Agy);
    assert_eq!(a.kind, AgentKind::Worker);
    store.upsert_agent(&a).unwrap();
    a.kind = AgentKind::LabOverseer;
    store.upsert_agent(&a).unwrap();
    assert_eq!(
        store.load_all_agents().unwrap()[0].kind,
        AgentKind::LabOverseer
    );

    // auto_watch can be cleared back to "follow global default".
    let mut std2 = std_l.clone();
    std2.auto_watch = None;
    store.upsert_lab(&std2).unwrap();
    let again = store.load_all_labs().unwrap();
    assert_eq!(
        again.iter().find(|l| l.id == lab.id).unwrap().auto_watch,
        None
    );
}

#[test]
fn ensure_overseers_creates_command_lab_and_eo_once() {
    let store = Store::open_in_memory().unwrap();
    store.bootstrap_if_empty(PathBuf::from("/tmp")).unwrap();
    let root = overseer_root();

    let first = store.ensure_overseers(&root).unwrap();
    let second = store.ensure_overseers(&root).unwrap();
    assert_eq!(first.command_lab_id, second.command_lab_id);
    assert_eq!(first.env_overseer_id, second.env_overseer_id);
    assert!(root.is_dir(), "overseer root folder is created");

    let labs = store.load_all_labs().unwrap();
    let cmds: Vec<_> = labs.iter().filter(|l| l.kind == LabKind::Command).collect();
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0].name, "Command Lab");
    assert_eq!(cmds[0].root_path, root);
    let main = labs.iter().find(|l| l.kind == LabKind::Standard).unwrap();
    assert!(
        cmds[0].canvas_pos[0] + cmds[0].canvas_size[0] <= main.canvas_pos[0],
        "Command Lab sits left of the existing Labs"
    );

    let agents = store.load_all_agents().unwrap();
    let eos: Vec<_> = agents
        .iter()
        .filter(|a| a.kind == AgentKind::EnvOverseer)
        .collect();
    assert_eq!(eos.len(), 1);
    assert_eq!(eos[0].lab_id, cmds[0].id);
    assert_eq!(eos[0].provider, Provider::Claude);
    assert_eq!(eos[0].permission_mode, PermissionMode::Plan);
    assert_eq!(
        agents.iter().filter(|a| a.lab_id == cmds[0].id).count(),
        1,
        "Command Lab holds only the EO"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ensure_overseers_backfills_los_once_and_keeps_deleted_lo_deleted() {
    let store = Store::open_in_memory().unwrap();
    let a = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let b = Lab::new("B", PathBuf::from("/tmp/b"), [600.0, 0.0]);
    store.upsert_lab(&a).unwrap();
    store.upsert_lab(&b).unwrap();
    assert_eq!(
        store
            .get_setting(LO_BACKFILL_PENDING_KEY)
            .unwrap()
            .as_deref(),
        Some("1"),
        "migration v5 marks the backfill as pending"
    );
    let root = overseer_root();

    let report = store.ensure_overseers(&root).unwrap();
    assert_eq!(report.created_lab_overseers.len(), 2);
    assert_eq!(store.get_setting(LO_BACKFILL_PENDING_KEY).unwrap(), None);
    let los = |s: &Store| -> Vec<AgentConfig> {
        s.load_all_agents()
            .unwrap()
            .into_iter()
            .filter(|x| x.kind == AgentKind::LabOverseer)
            .collect()
    };
    let current = los(&store);
    assert_eq!(current.len(), 2);
    assert!(current.iter().any(|x| x.lab_id == a.id));
    assert!(current.iter().any(|x| x.lab_id == b.id));

    // The user deletes A's LO on purpose: a restart must not bring it back.
    let a_lo = current.iter().find(|x| x.lab_id == a.id).unwrap().id;
    store.delete_agent(a_lo).unwrap();
    let report = store.ensure_overseers(&root).unwrap();
    assert!(report.created_lab_overseers.is_empty());
    assert_eq!(los(&store).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ensure_overseers_repairs_duplicate_command_labs_and_eos() {
    let store = Store::open_in_memory().unwrap();
    let root = overseer_root();
    let c1 = Lab::new_command_lab(root.clone(), [0.0, 0.0]);
    let mut c2 = Lab::new_command_lab(root.clone(), [0.0, 0.0]);
    c2.created_at = c1.created_at + chrono::Duration::seconds(5);
    store.upsert_lab(&c1).unwrap();
    store.upsert_lab(&c2).unwrap();
    let e1 = AgentConfig::new_env_overseer(c1.id, Provider::Claude);
    let mut e2 = AgentConfig::new_env_overseer(c2.id, Provider::Agy);
    e2.created_at = e1.created_at + chrono::Duration::seconds(5);
    store.upsert_agent(&e1).unwrap();
    store.upsert_agent(&e2).unwrap();

    let report = store.ensure_overseers(&root).unwrap();
    assert_eq!(report.command_lab_id, c1.id, "oldest Command Lab is kept");
    assert_eq!(report.env_overseer_id, e1.id, "oldest EO is kept");
    let labs = store.load_all_labs().unwrap();
    assert_eq!(
        labs.iter().filter(|l| l.kind == LabKind::Command).count(),
        1
    );
    let agents = store.load_all_agents().unwrap();
    assert_eq!(
        agents
            .iter()
            .filter(|a| a.kind == AgentKind::EnvOverseer)
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn delete_lab_refuses_command_lab_and_delete_agent_refuses_eo() {
    let store = Store::open_in_memory().unwrap();
    let root = overseer_root();
    let report = store.ensure_overseers(&root).unwrap();
    assert!(matches!(
        store.delete_lab(report.command_lab_id),
        Err(DbError::Protected(_))
    ));
    assert!(matches!(
        store.delete_agent(report.env_overseer_id),
        Err(DbError::Protected(_))
    ));
    assert_eq!(store.load_all_labs().unwrap().len(), 1);
    assert_eq!(store.load_all_agents().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn delete_lab_on_standard_lab_removes_its_lab_overseer() {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let root = overseer_root();
    store.ensure_overseers(&root).unwrap();
    assert!(store
        .load_all_agents()
        .unwrap()
        .iter()
        .any(|a| a.kind == AgentKind::LabOverseer && a.lab_id == lab.id));
    store.delete_lab(lab.id).unwrap();
    assert!(!store
        .load_all_agents()
        .unwrap()
        .iter()
        .any(|a| a.kind == AgentKind::LabOverseer));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn v3_database_upgrades_to_v6_with_defaults_and_backfills_once() {
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-v6-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("agent_lab.db");
    let lab = Lab::new("Legacy", PathBuf::from("/tmp/legacy"), [20.0, 30.0]);
    let agent = AgentConfig::new(lab.id, "Old", "r", Provider::Agy);
    {
        // A database written by the previous build (schema v3).
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE labs (id TEXT PRIMARY KEY, name TEXT NOT NULL, root_path TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL, canvas_x REAL NOT NULL, canvas_y REAL NOT NULL,
                canvas_w REAL NOT NULL, canvas_h REAL NOT NULL, accent_rgb_json TEXT NOT NULL,
                pinned_mcps_json TEXT NOT NULL, notes TEXT NOT NULL, created_at TEXT NOT NULL,
                collapsed INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE agents (id TEXT PRIMARY KEY, lab_id TEXT NOT NULL, name TEXT NOT NULL,
                role TEXT NOT NULL, provider TEXT NOT NULL, model TEXT, permission_mode TEXT NOT NULL,
                effort TEXT, system_prompt TEXT NOT NULL, extra_dirs_json TEXT NOT NULL,
                avatar_rgb_json TEXT NOT NULL, avatar_shape TEXT NOT NULL, session_id TEXT,
                created_at TEXT NOT NULL);
             CREATE TABLE workflows (id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL,
                enabled INTEGER NOT NULL, trigger_json TEXT NOT NULL, steps_json TEXT NOT NULL,
                last_run_at TEXT, next_run_at TEXT, created_at TEXT NOT NULL, lab_id TEXT);
             PRAGMA user_version = 3;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO labs VALUES (?1, 'Legacy', '/tmp/legacy', '[]', 20.0, 30.0, 520.0, 360.0,
                '[56,189,248]', '[]', '', ?2, 0)",
            rusqlite::params![lab.id.to_string(), lab.created_at.to_rfc3339()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agents VALUES (?1, ?2, 'Old', 'r', 'agy', NULL, 'accept_edits', NULL, '',
                '[]', '[1,2,3]', '\"Hexagon\"', NULL, ?3)",
            rusqlite::params![
                agent.id.to_string(),
                lab.id.to_string(),
                agent.created_at.to_rfc3339()
            ],
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        agent_lab::db::MIGRATIONS.len() as u32
    );
    let labs = store.load_all_labs().unwrap();
    assert_eq!(labs[0].kind, LabKind::Standard);
    assert_eq!(labs[0].auto_watch, None);
    assert_eq!(store.load_all_agents().unwrap()[0].kind, AgentKind::Worker);

    let root = dir.join("overseer");
    let report = store.ensure_overseers(&root).unwrap();
    assert_eq!(report.created_lab_overseers.len(), 1);
    drop(store);

    // Reopening runs no migration again and does not backfill again.
    let store = Store::open(&path).unwrap();
    let report = store.ensure_overseers(&root).unwrap();
    assert!(report.created_lab_overseers.is_empty());
    assert_eq!(store.load_all_agents().unwrap().len(), 3, "Old + LO + EO");
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_watch_default_setting_defaults_to_on() {
    let store = Store::open_in_memory().unwrap();
    assert!(store.auto_watch_default());
    store.set_auto_watch_default(false).unwrap();
    assert!(!store.auto_watch_default());
}

#[test]
fn custom_presets_and_agent_role_personality_round_trip_and_cleanup() {
    use agent_lab::model::{builtin_roles, BehaviorPreset, PresetKind};

    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Preset Lab", PathBuf::from("/tmp/preset-lab"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();

    // Built-in presets cannot be overwritten in SQLite.
    let builtin = builtin_roles().remove(0);
    assert!(matches!(
        store.upsert_custom_preset(&builtin),
        Err(DbError::Protected(_))
    ));

    let custom_role = BehaviorPreset::new_custom(
        PresetKind::Role,
        "Security Auditor",
        "Audits threat models and auth paths.",
        "Focus on threat modeling, auth boundaries, and injection vectors.",
    );
    let custom_personality = BehaviorPreset::new_custom(
        PresetKind::Personality,
        "Stoic",
        "Calm and minimal.",
        "Stay calm, objective, and brief under pressure.",
    );
    store.upsert_custom_preset(&custom_role).unwrap();
    store.upsert_custom_preset(&custom_personality).unwrap();

    let loaded_presets = store.load_custom_presets().unwrap();
    assert_eq!(loaded_presets.len(), 2);

    let mut agent = AgentConfig::new(lab.id, "Guard", "Security Auditor", Provider::Claude);
    agent.role_id = Some(custom_role.id.clone());
    agent.personality_id = Some(custom_personality.id.clone());
    store.upsert_agent(&agent).unwrap();

    let loaded = store.load_all_agents().unwrap();
    assert_eq!(loaded[0].role_id.as_deref(), Some(custom_role.id.as_str()));
    assert_eq!(
        loaded[0].personality_id.as_deref(),
        Some(custom_personality.id.as_str())
    );

    // Deleting a custom preset removes it and clears agent references (and role label) in one transaction.
    store.delete_custom_preset(&custom_role.id).unwrap();
    assert_eq!(store.load_custom_presets().unwrap().len(), 1);
    let loaded = store.load_all_agents().unwrap();
    assert_eq!(loaded[0].role_id, None);
    assert!(loaded[0].role.is_empty());
    assert_eq!(
        loaded[0].personality_id.as_deref(),
        Some(custom_personality.id.as_str())
    );
}

#[test]
fn agent_memories_crud_cascades_prune_and_v8_migration() {
    use agent_lab::model::MemorySource;
    use chrono::{Duration, Utc};
    use rusqlite::Connection;

    // 1. Migrate a v7 database without agent_memories or agents.memory_auto_prune.
    let dir = std::env::temp_dir().join(format!("agent-lab-v8-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("agent_lab.db");
    let old_agent_id = uuid::Uuid::new_v4();
    let old_lab_id = uuid::Uuid::new_v4();
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE labs (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, root_path TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL, canvas_x REAL NOT NULL, canvas_y REAL NOT NULL,
                canvas_w REAL NOT NULL, canvas_h REAL NOT NULL, accent_rgb_json TEXT NOT NULL,
                pinned_mcps_json TEXT NOT NULL, notes TEXT NOT NULL, created_at TEXT NOT NULL,
                collapsed INTEGER NOT NULL DEFAULT 0, kind TEXT NOT NULL DEFAULT 'standard',
                auto_watch INTEGER
             );
             CREATE TABLE agents (
                id TEXT PRIMARY KEY, lab_id TEXT NOT NULL, name TEXT NOT NULL, role TEXT NOT NULL,
                provider TEXT NOT NULL, model TEXT, permission_mode TEXT NOT NULL, effort TEXT,
                system_prompt TEXT NOT NULL, extra_dirs_json TEXT NOT NULL,
                avatar_rgb_json TEXT NOT NULL, avatar_shape TEXT NOT NULL, session_id TEXT,
                created_at TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'worker',
                role_id TEXT, personality_id TEXT
             );
             CREATE TABLE workflows (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL,
                enabled INTEGER NOT NULL, trigger_json TEXT NOT NULL, steps_json TEXT NOT NULL,
                last_run_at TEXT, next_run_at TEXT, created_at TEXT NOT NULL, lab_id TEXT
             );
             CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agents VALUES (?1, ?2, 'Old', '', 'claude', NULL, 'plan', NULL, '', '[]', '[1,2,3]', '\"Circle\"', NULL, ?3, 'lab_overseer', NULL, NULL)",
            rusqlite::params![old_agent_id.to_string(), old_lab_id.to_string(), Utc::now().to_rfc3339()],
        )
        .unwrap();
        conn.execute_batch("PRAGMA user_version = 7;").unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        agent_lab::db::MIGRATIONS.len() as u32
    );
    assert!(store.load_all_agents().unwrap()[0].memory_auto_prune);

    // 2. CRUD + persistence of memory_auto_prune.
    let lab = Lab::new("MemLab", PathBuf::from("/tmp/mem"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let mut a1 = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    a1.memory_auto_prune = true;
    let mut a2 = AgentConfig::new_lab_overseer(lab.id, Provider::Agy);
    a2.memory_auto_prune = false;
    let worker = AgentConfig::new(lab.id, "W", "r", Provider::Agy);
    assert!(worker.memory_auto_prune);
    store.upsert_agent(&a1).unwrap();
    store.upsert_agent(&a2).unwrap();
    store.upsert_agent(&worker).unwrap();

    let n1 = store
        .add_memory(a1.id, "fresh", false, MemorySource::Overseer)
        .unwrap();
    let n2 = store
        .add_memory_at(
            a1.id,
            "old unlocked",
            false,
            MemorySource::Overseer,
            Utc::now() - Duration::days(60),
            Utc::now() - Duration::days(60),
        )
        .unwrap();
    let n3 = store
        .add_memory_at(
            a1.id,
            "old locked",
            true,
            MemorySource::User,
            Utc::now() - Duration::days(60),
            Utc::now() - Duration::days(60),
        )
        .unwrap();
    let n4 = store
        .add_memory_at(
            a2.id,
            "old prune-off",
            false,
            MemorySource::Overseer,
            Utc::now() - Duration::days(60),
            Utc::now() - Duration::days(60),
        )
        .unwrap();
    let n_worker = store
        .add_memory_at(
            worker.id,
            "old worker note",
            false,
            MemorySource::User,
            Utc::now() - Duration::days(60),
            Utc::now() - Duration::days(60),
        )
        .unwrap();
    let n_unlock = store
        .add_memory_at(
            a1.id,
            "old locked then unlocked",
            true,
            MemorySource::User,
            Utc::now() - Duration::days(60),
            Utc::now() - Duration::days(60),
        )
        .unwrap();

    assert_eq!(store.list_memories(a1.id).unwrap().len(), 4);
    assert!(store
        .update_memory(n1.id, "updated", true, MemorySource::User)
        .unwrap());
    assert!(store.get_memory(n1.id).unwrap().unwrap().locked);
    assert!(store.set_memory_locked(n1.id, false).unwrap());
    assert!(!store.get_memory(n1.id).unwrap().unwrap().locked);

    // Unlocking an old locked note refreshes updated_at so it survives immediate prune.
    let before_unlock = store.get_memory(n_unlock.id).unwrap().unwrap().updated_at;
    assert!(store.set_memory_locked(n_unlock.id, false).unwrap());
    let after_unlock = store.get_memory(n_unlock.id).unwrap().unwrap();
    assert!(!after_unlock.locked);
    assert!(after_unlock.updated_at > before_unlock);

    // 3. Prune deletes only old unlocked overseer notes where memory_auto_prune = 1.
    let pruned = store
        .prune_memories(Utc::now() - Duration::days(45))
        .unwrap();
    assert_eq!(pruned, 1);
    assert!(store.get_memory(n2.id).unwrap().is_none());
    assert!(store.get_memory(n3.id).unwrap().is_some());
    assert!(store.get_memory(n4.id).unwrap().is_some());
    assert!(store.get_memory(n_worker.id).unwrap().is_some());
    assert!(store.get_memory(n_unlock.id).unwrap().is_some());

    // 4. Manual cascades on delete_agent and delete_lab.
    store.delete_agent(worker.id).unwrap();
    assert!(store.list_memories(worker.id).unwrap().is_empty());
    store.delete_agent(a2.id).unwrap();
    assert!(store.list_memories(a2.id).unwrap().is_empty());
    store.delete_lab(lab.id).unwrap();
    assert!(store.list_memories(a1.id).unwrap().is_empty());

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn legacy_memory_import_is_idempotent_and_renames_files() {
    use agent_lab::model::MemorySource;
    use agent_lab::overseer::knowledge::{LAB_MEMORY_DIR, MEMORY_FILE};

    let dir = std::env::temp_dir().join(format!("agent-lab-import-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(LAB_MEMORY_DIR)).unwrap();

    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Backend", dir.clone(), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let orphan_lab = Lab::new("Lonely", dir.clone(), [0.0, 0.0]);
    store.upsert_lab(&orphan_lab).unwrap();
    let boot = store.ensure_overseers(&dir).unwrap();
    // Remove the backfilled LO for orphan_lab so it genuinely has no LO yet.
    for a in store.load_all_agents().unwrap() {
        if a.lab_id == orphan_lab.id {
            store.delete_agent(a.id).unwrap();
        }
    }
    let lo = store
        .load_all_agents()
        .unwrap()
        .into_iter()
        .find(|a| a.lab_id == lab.id && a.kind == agent_lab::model::AgentKind::LabOverseer)
        .unwrap();

    std::fs::write(
        dir.join(MEMORY_FILE),
        "- 2026-12-01 2026-12-01 User prefers claude\n- 日本語のメモ\nunparsed note\n",
    )
    .unwrap();
    std::fs::write(
        dir.join(LAB_MEMORY_DIR).join(format!("{}.md", lab.id)),
        "- 2026-12-10 Build uses cargo test\n",
    )
    .unwrap();
    let orphan_file = dir
        .join(LAB_MEMORY_DIR)
        .join(format!("{}.md", orphan_lab.id));
    std::fs::write(&orphan_file, "- 2026-12-10 wait for LO\n").unwrap();

    let imported = store.import_legacy_memory(&dir).unwrap();
    assert_eq!(imported, 4);
    assert!(!dir.join(MEMORY_FILE).exists());
    assert!(dir.join("memory.md.migrated").exists());
    assert!(dir
        .join(LAB_MEMORY_DIR)
        .join(format!("{}.md.migrated", lab.id))
        .exists());
    // Orphan lab has no LO yet, so its file stays untouched.
    assert!(orphan_file.exists());

    let eo_notes = store.list_memories(boot.env_overseer_id).unwrap();
    assert_eq!(eo_notes.len(), 3);
    assert!(eo_notes
        .iter()
        .any(|n| n.note == "User prefers claude" && n.source == MemorySource::Import));
    assert!(eo_notes
        .iter()
        .any(|n| n.note == "日本語のメモ" && n.source == MemorySource::Import));
    assert!(eo_notes
        .iter()
        .any(|n| n.note == "unparsed note" && n.source == MemorySource::Import));
    assert_eq!(
        store.list_memories(lo.id).unwrap()[0].note,
        "Build uses cargo test"
    );

    // Idempotent: recreating memory.md does not double-import when rows exist.
    std::fs::write(dir.join(MEMORY_FILE), "- 2026-12-18 should skip\n").unwrap();
    assert_eq!(store.import_legacy_memory(&dir).unwrap(), 0);
    assert_eq!(store.list_memories(boot.env_overseer_id).unwrap().len(), 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn app_settings_old_json_loads_with_session_defaults() {
    use agent_lab::ui::theme::AppSettings;
    let old = r#"{"show_minimap":false,"low_power_idle":true}"#;
    let cfg: AppSettings = serde_json::from_str(old).unwrap();
    assert!(!cfg.show_minimap);
    assert!(cfg.low_power_idle);
    assert!(cfg.session_idle_reset_enabled);
    assert_eq!(cfg.session_idle_reset_secs, 300);
    assert_eq!(cfg.idle_reset_min_context_tokens, 30_000);
    assert!(cfg.auto_compact_enabled);
    assert_eq!(cfg.auto_compact_tokens, 400_000);
    assert_eq!(cfg.max_chain_depth, 10);
    assert_eq!(cfg.browser_cdp_host, "127.0.0.1");
    assert_eq!(cfg.browser_cdp_port, 4444);
    assert_eq!(cfg.browser_profile_dir, None);
    assert!(!cfg.remote_enabled);
    assert_eq!(cfg.remote_port, 47600);

    let mut disabled = cfg.clone();
    disabled.session_idle_reset_enabled = false;
    disabled.auto_compact_enabled = false;
    let policy = disabled.session_policy();
    assert_eq!(policy.idle_reset_secs, 0);
    assert_eq!(policy.min_context_tokens, 30_000);
    assert_eq!(policy.auto_compact_tokens, 0);
}

#[test]
fn v8_database_migrates_usage_stats_last_context_tokens() {
    use rusqlite::Connection;
    let dir = std::env::temp_dir().join(format!("agent-lab-v8-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE usage_stats (
                agent_id TEXT PRIMARY KEY,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                thinking_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                total_turns INTEGER NOT NULL,
                total_tool_calls INTEGER NOT NULL,
                total_duration_secs REAL NOT NULL,
                last_active TEXT
            );
            INSERT INTO usage_stats VALUES ('a1', 10, 5, 0, 0, 1, 0, 1.0, NULL);
            PRAGMA user_version = 8;",
        )
        .unwrap();
    }
    let store = Store::open(&db_path).unwrap();
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
    let loaded = store.load_all_usage_stats().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].last_context_tokens, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v9_database_migrates_agents_browser_access_and_round_trips() {
    use agent_lab::app::merge_saved_agent;
    use agent_lab::model::BrowserAccess;
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-v9-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let lab = Lab::new("Browser Lab", PathBuf::from("/tmp/blab"), [0.0, 0.0]);
    let legacy_id = uuid::Uuid::new_v4();
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE agents (
                id TEXT PRIMARY KEY,
                lab_id TEXT NOT NULL,
                name TEXT NOT NULL,
                role TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT,
                permission_mode TEXT NOT NULL,
                effort TEXT,
                system_prompt TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL,
                avatar_rgb_json TEXT NOT NULL,
                avatar_shape TEXT NOT NULL,
                session_id TEXT,
                created_at TEXT NOT NULL,
                kind TEXT NOT NULL DEFAULT 'worker',
                role_id TEXT,
                personality_id TEXT,
                memory_auto_prune INTEGER NOT NULL DEFAULT 1
            );
            PRAGMA user_version = 9;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agents (
                id, lab_id, name, role, provider, model, permission_mode, effort,
                system_prompt, extra_dirs_json, avatar_rgb_json, avatar_shape,
                session_id, created_at, kind, role_id, personality_id, memory_auto_prune
             ) VALUES (?1, ?2, 'Legacy', 'Worker', 'claude', NULL, 'accept_edits', NULL,
                       '', '[]', '[96,165,250]', '\"Circle\"', NULL, '2026-12-01T00:00:00Z',
                       'worker', NULL, NULL, 1)",
            rusqlite::params![legacy_id.to_string(), lab.id.to_string()],
        )
        .unwrap();
    }

    let store = Store::open(&db_path).unwrap();
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
    let loaded = store.load_all_agents().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, legacy_id);
    assert_eq!(loaded[0].browser_access, BrowserAccess::Off);

    let mut attached = loaded[0].clone();
    attached.browser_access = BrowserAccess::Attach;
    store.upsert_agent(&attached).unwrap();
    assert_eq!(
        store.load_all_agents().unwrap()[0].browser_access,
        BrowserAccess::Attach
    );

    let baseline = loaded[0].clone();
    let mut stale_draft = baseline.clone();
    stale_draft.name = "Renamed".to_string();
    let merged_keep = merge_saved_agent(
        &attached,
        stale_draft,
        Some(&baseline),
        std::slice::from_ref(&lab),
    );
    assert_eq!(merged_keep.browser_access, BrowserAccess::Attach);

    let mut edited_draft = attached.clone();
    edited_draft.browser_access = BrowserAccess::Off;
    let merged_change = merge_saved_agent(&attached, edited_draft, Some(&attached), &[lab]);
    assert_eq!(merged_change.browser_access, BrowserAccess::Off);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v10_database_migrates_avatar_image_and_round_trips_and_deletes() {
    use agent_lab::model::AvatarImage;
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-v10-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let lab = Lab::new("Avatar Lab", PathBuf::from("/tmp/alab"), [0.0, 0.0]);
    let legacy_id = uuid::Uuid::new_v4();
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE agents (
                id TEXT PRIMARY KEY,
                lab_id TEXT NOT NULL,
                name TEXT NOT NULL,
                role TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT,
                permission_mode TEXT NOT NULL,
                effort TEXT,
                system_prompt TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL,
                avatar_rgb_json TEXT NOT NULL,
                avatar_shape TEXT NOT NULL,
                session_id TEXT,
                created_at TEXT NOT NULL,
                kind TEXT NOT NULL DEFAULT 'worker',
                role_id TEXT,
                personality_id TEXT,
                memory_auto_prune INTEGER NOT NULL DEFAULT 1,
                browser_access TEXT NOT NULL DEFAULT 'off'
            );
            PRAGMA user_version = 10;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agents (
                id, lab_id, name, role, provider, model, permission_mode, effort,
                system_prompt, extra_dirs_json, avatar_rgb_json, avatar_shape,
                session_id, created_at, kind, role_id, personality_id, memory_auto_prune,
                browser_access
             ) VALUES (?1, ?2, 'Legacy', 'Worker', 'claude', NULL, 'accept_edits', NULL,
                       '', '[]', '[96,165,250]', '\"Circle\"', NULL, '2026-12-01T00:00:00Z',
                       'worker', NULL, NULL, 1, 'off')",
            rusqlite::params![legacy_id.to_string(), lab.id.to_string()],
        )
        .unwrap();
    }

    let store = Store::open(&db_path).unwrap();
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
    let loaded = store.load_all_agents().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, legacy_id);
    assert_eq!(loaded[0].avatar_image, None);

    let raw_bytes = vec![137u8, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3, 4];
    let mut with_img = loaded[0].clone();
    with_img.avatar_image = Some(AvatarImage::from_png(raw_bytes.clone()));
    store.upsert_agent(&with_img).unwrap();

    let reloaded = store.load_all_agents().unwrap();
    assert_eq!(
        reloaded[0].avatar_image.as_ref().map(|i| i.png.as_ref()),
        Some(raw_bytes.as_slice())
    );

    let mut cleared = reloaded[0].clone();
    cleared.avatar_image = None;
    store.upsert_agent(&cleared).unwrap();
    assert_eq!(store.load_all_agents().unwrap()[0].avatar_image, None);

    let mut restored = reloaded[0].clone();
    restored.avatar_image = Some(AvatarImage::from_png(raw_bytes));
    store.upsert_agent(&restored).unwrap();
    store.delete_agent(legacy_id).unwrap();
    assert!(store.load_all_agents().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wrong_typed_avatar_image_column_surfaces_error_instead_of_none() {
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-bad-blob-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let store = Store::open(&db_path).unwrap();
    let lab = Lab::new("Blob Lab", PathBuf::from("/tmp/blob-lab"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let agent = AgentConfig::new(lab.id, "BadBlob", "Worker", Provider::Agy);
    store.upsert_agent(&agent).unwrap();
    drop(store);

    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE agents SET avatar_image = 'not-a-blob' WHERE id = ?1",
            rusqlite::params![agent.id.to_string()],
        )
        .unwrap();
    }

    let store = Store::open(&db_path).unwrap();
    let err = store.load_all_agents().unwrap_err();
    assert!(
        matches!(err, agent_lab::db::DbError::Sqlite(_)),
        "expected sqlite type error, got {err:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn names(list: &[&str]) -> std::collections::BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn v11_database_gains_capability_profiles_and_keeps_its_agents() {
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-v11-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let lab = Lab::new("Profile Lab", PathBuf::from("/tmp/plab"), [0.0, 0.0]);
    let legacy_id = uuid::Uuid::new_v4();
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE agents (
                id TEXT PRIMARY KEY,
                lab_id TEXT NOT NULL,
                name TEXT NOT NULL,
                role TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT,
                permission_mode TEXT NOT NULL,
                effort TEXT,
                system_prompt TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL,
                avatar_rgb_json TEXT NOT NULL,
                avatar_shape TEXT NOT NULL,
                session_id TEXT,
                created_at TEXT NOT NULL,
                kind TEXT NOT NULL DEFAULT 'worker',
                role_id TEXT,
                personality_id TEXT,
                memory_auto_prune INTEGER NOT NULL DEFAULT 1,
                browser_access TEXT NOT NULL DEFAULT 'off',
                avatar_image BLOB
            );
            PRAGMA user_version = 11;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agents (
                id, lab_id, name, role, provider, model, permission_mode, effort,
                system_prompt, extra_dirs_json, avatar_rgb_json, avatar_shape,
                session_id, created_at
             ) VALUES (?1, ?2, 'Legacy', 'Worker', 'claude', NULL, 'accept_edits', NULL,
                       '', '[]', '[96,165,250]', '\"Circle\"', NULL, '2026-12-01T00:00:00Z')",
            rusqlite::params![legacy_id.to_string(), lab.id.to_string()],
        )
        .unwrap();
    }

    let store = Store::open(&db_path).unwrap();
    assert_eq!(
        store.schema_version().unwrap() as usize,
        agent_lab::db::MIGRATIONS.len()
    );
    assert!(store.load_capability_profiles().unwrap().is_empty());
    let loaded = store.load_all_agents().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, legacy_id);
    assert_eq!(loaded[0].capability_profile_id, None);

    let mut lean = loaded[0].clone();
    lean.capability_profile_id = Some("profile:x".to_string());
    store.upsert_agent(&lean).unwrap();
    assert_eq!(store.load_all_agents().unwrap()[0], lean);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn capability_profiles_round_trip_and_update_in_place() {
    use agent_lab::model::{CapabilityProfile, Selection};

    let store = Store::open_in_memory().unwrap();
    let mut profile = CapabilityProfile {
        skills: Selection::Only(names(&["caveman"])),
        subagents: Selection::Only(names(&[])),
        mcp_servers: Selection::Only(names(&["claude.ai Gmail", "context7"])),
        ..CapabilityProfile::new("Lean")
    };
    store.upsert_capability_profile(&profile).unwrap();
    assert_eq!(
        store.load_capability_profiles().unwrap(),
        vec![profile.clone()]
    );

    profile.name = "Leaner".to_string();
    profile.plugins = Selection::Only(names(&["ecc@ecc"]));
    store.upsert_capability_profile(&profile).unwrap();
    assert_eq!(store.load_capability_profiles().unwrap(), vec![profile]);
}

#[test]
fn deleting_a_capability_profile_puts_its_agents_back_on_full() {
    use agent_lab::model::CapabilityProfile;

    let store = Store::open_in_memory().unwrap();
    let (gone, kept) = (
        CapabilityProfile::new("Gone"),
        CapabilityProfile::new("Kept"),
    );
    store.upsert_capability_profile(&gone).unwrap();
    store.upsert_capability_profile(&kept).unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp/plab"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    for (name, profile) in [("A", &gone), ("B", &kept)] {
        let mut agent = AgentConfig::new(lab.id, name, "Worker", Provider::Claude);
        agent.capability_profile_id = Some(profile.id.clone());
        store.upsert_agent(&agent).unwrap();
    }

    store.delete_capability_profile(&gone.id).unwrap();

    assert_eq!(
        store.load_capability_profiles().unwrap(),
        vec![kept.clone()]
    );
    let profile_of = |name: &str| {
        let agents = store.load_all_agents().unwrap();
        let agent = agents.into_iter().find(|a| a.name == name).unwrap();
        agent.capability_profile_id
    };
    assert_eq!(profile_of("A"), None);
    assert_eq!(profile_of("B"), Some(kept.id));
}

#[test]
fn unreadable_profile_selections_load_as_full() {
    use agent_lab::model::{CapabilityProfile, Selection};
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-badsel-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let store = Store::open(&db_path).unwrap();
    let profile = CapabilityProfile {
        skills: Selection::Only(names(&["caveman"])),
        ..CapabilityProfile::new("Broken")
    };
    store.upsert_capability_profile(&profile).unwrap();
    Connection::open(&db_path)
        .unwrap()
        .execute(
            "UPDATE capability_profiles SET selections_json = '{oops'",
            [],
        )
        .unwrap();

    let loaded = store.load_capability_profiles().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name, "Broken");
    for selection in [
        &loaded[0].skills,
        &loaded[0].plugins,
        &loaded[0].subagents,
        &loaded[0].mcp_servers,
    ] {
        assert_eq!(selection, &Selection::All);
    }
    assert!(loaded[0].unreadable);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unreadable_profile_data_is_kept_until_it_is_replaced_on_purpose() {
    use agent_lab::model::{CapabilityProfile, Selection};
    use rusqlite::{types::Value, Connection};

    let dir = std::env::temp_dir().join(format!("agent-lab-keepsel-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let store = Store::open(&db_path).unwrap();
    let other = Connection::open(&db_path).unwrap();
    let good = CapabilityProfile::new("Good");
    store.upsert_capability_profile(&good).unwrap();
    let stored = |id: &str| -> Value {
        other
            .query_row(
                "SELECT selections_json FROM capability_profiles WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
    };

    for broken in [Value::Text("{oops".into()), Value::Blob(vec![0xff, 0x00])] {
        let profile = CapabilityProfile::new("Broken");
        store.upsert_capability_profile(&profile).unwrap();
        other
            .execute(
                "UPDATE capability_profiles SET selections_json = ?1 WHERE id = ?2",
                rusqlite::params![broken, profile.id],
            )
            .unwrap();

        let loaded = store.load_capability_profiles().unwrap();
        let unreadable: Vec<&str> = loaded
            .iter()
            .filter(|p| p.unreadable)
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(unreadable, ["Broken"]);

        let mut draft = loaded.into_iter().find(|p| p.unreadable).unwrap();
        draft.skills = Selection::Only(names(&["caveman"]));
        let refused = store.upsert_capability_profile(&draft);
        assert!(matches!(refused, Err(DbError::Protected(_))), "{refused:?}");
        assert_eq!(stored(&profile.id), broken);

        draft.unreadable = false;
        store.upsert_capability_profile(&draft).unwrap();
        assert!(store.load_capability_profiles().unwrap().contains(&draft));
        store.delete_capability_profile(&draft.id).unwrap();
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_capability_catalog_round_trips_and_a_broken_one_is_an_error() {
    use agent_lab::db::CAPABILITY_CATALOG_KEY;
    use agent_lab::model::CapabilityCatalog;

    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        store.load_capability_catalog().unwrap(),
        CapabilityCatalog::default()
    );
    let catalog = CapabilityCatalog {
        skills: names(&["caveman"]),
        plugins: names(&["ecc@ecc"]),
        subagents: names(&["git-preflight"]),
        mcp_servers: names(&["claude.ai Gmail"]),
        rule_referenced: names(&["caveman"]),
    };
    store.save_capability_catalog(&catalog).unwrap();
    assert_eq!(store.load_capability_catalog().unwrap(), catalog);

    store.set_setting(CAPABILITY_CATALOG_KEY, "{oops").unwrap();
    assert!(store.load_capability_catalog().is_err());
}

#[test]
fn existing_profiles_without_agy_field_default_to_all_and_agy_catalog_round_trips() {
    use agent_lab::db::AGY_CAPABILITY_CATALOG_KEY;
    use agent_lab::model::{
        AgyCapabilityCatalog, AgyPluginInfo, AgySelections, CapabilityProfile, Selection,
    };
    use std::collections::BTreeMap;

    let dir = std::env::temp_dir().join(format!("agent-lab-agy-cap-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("test.db");
    let store = Store::open(&db_path).unwrap();

    let legacy = CapabilityProfile {
        skills: Selection::Only(names(&["caveman"])),
        ..CapabilityProfile::new("Legacy")
    };
    store.upsert_capability_profile(&legacy).unwrap();
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute(
            "UPDATE capability_profiles SET selections_json = ?1 WHERE id = ?2",
            rusqlite::params![
                r#"{"skills":{"only":["caveman"]},"plugins":"all","subagents":"all","mcp_servers":"all"}"#,
                legacy.id
            ],
        )
        .unwrap();

    let loaded = store.load_capability_profiles().unwrap();
    assert_eq!(loaded.len(), 1);
    assert!(!loaded[0].unreadable);
    assert_eq!(loaded[0].skills, Selection::Only(names(&["caveman"])));
    assert_eq!(loaded[0].agy, AgySelections::default());

    let mut updated = loaded[0].clone();
    updated.agy = AgySelections {
        skills: Selection::Only(names(&["icm-architect"])),
        excluded_plugins: names(&["ponytail"]),
        mcp_servers: Selection::Only(names(&["agy-fast_fast"])),
    };
    store.upsert_capability_profile(&updated).unwrap();
    assert_eq!(store.load_capability_profiles().unwrap()[0], updated);

    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute(
            "UPDATE capability_profiles SET selections_json = ?1 WHERE id = ?2",
            rusqlite::params![
                r#"{"skills":"all","plugins":"all","subagents":"all","mcp_servers":"all","agy":{"skills":"all","plugins":{"only":["agy-fast"]},"mcp_servers":"all"}}"#,
                legacy.id
            ],
        )
        .unwrap();
    let migrated = store.load_capability_profiles().unwrap();
    assert!(!migrated[0].unreadable);
    assert!(migrated[0].agy.excluded_plugins.is_empty());

    assert_eq!(
        store.load_agy_capability_catalog().unwrap(),
        AgyCapabilityCatalog::default()
    );
    let mut plugins = BTreeMap::new();
    plugins.insert(
        "agy-fast".to_string(),
        AgyPluginInfo {
            rules: names(&["AGENTS.md"]),
            hooks: names(&["agy-fast-snapshot"]),
            mcp_servers: names(&["fast"]),
            ..AgyPluginInfo::default()
        },
    );
    let agy_cat = AgyCapabilityCatalog {
        skills: names(&["icm-architect"]),
        plugins,
        mcp_servers: names(&["context7"]),
    };
    store.save_agy_capability_catalog(&agy_cat).unwrap();
    assert_eq!(store.load_agy_capability_catalog().unwrap(), agy_cat);

    store
        .set_setting(
            AGY_CAPABILITY_CATALOG_KEY,
            r#"{"skills":[],"plugins":{},"mcp_servers":["No","context7","bad*","a(b)","with space"]}"#,
        )
        .unwrap();
    assert_eq!(
        store.load_agy_capability_catalog().unwrap().mcp_servers,
        names(&["context7"])
    );

    store
        .set_setting(AGY_CAPABILITY_CATALOG_KEY, "{oops")
        .unwrap();
    assert!(store.load_agy_capability_catalog().is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn workflow_origin_depth_persists_and_migrates_legacy_db_with_default_zero() {
    let dir = std::env::temp_dir().join(format!("agent-lab-wf-depth-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("legacy.db");

    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE workflows (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                enabled INTEGER NOT NULL,
                trigger_json TEXT NOT NULL,
                steps_json TEXT NOT NULL,
                last_run_at TEXT,
                next_run_at TEXT,
                created_at TEXT NOT NULL,
                lab_id TEXT
            );
            PRAGMA user_version = 10;",
        )
        .unwrap();
        let legacy_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO workflows (id, name, description, enabled, trigger_json, steps_json, created_at)
             VALUES (?1, 'LegacyFlow', '', 0, '\"Manual\"', '[]', '2026-01-01T00:00:00Z')",
            rusqlite::params![legacy_id],
        )
        .unwrap();
    }

    let store = Store::open(&db_path).unwrap();
    let loaded = store.load_all_workflows().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name, "LegacyFlow");
    assert_eq!(loaded[0].origin_depth, 0);

    let mut wf = Workflow::new("LoCreated");
    store.upsert_workflow(&wf).unwrap();
    wf.origin_depth = 4;
    wf.name = "LoUpdated".to_string();
    store.upsert_workflow(&wf).unwrap();
    let reloaded = store
        .load_all_workflows()
        .unwrap()
        .into_iter()
        .find(|w| w.id == wf.id)
        .unwrap();
    assert_eq!(reloaded.name, "LoUpdated");
    assert_eq!(reloaded.origin_depth, 4);

    let mut stale_draft = reloaded.clone();
    stale_draft.name = "EditedInUi".to_string();
    stale_draft.origin_depth = 0;
    let merged = agent_lab::app::merge_saved_workflow(&reloaded, stale_draft);
    store.upsert_workflow(&merged).unwrap();
    let after_edit = store
        .load_all_workflows()
        .unwrap()
        .into_iter()
        .find(|w| w.id == wf.id)
        .unwrap();
    assert_eq!(after_edit.name, "EditedInUi");
    assert_eq!(after_edit.origin_depth, 4);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hermes_agents_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("agent-lab-hermes-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let lab = Lab::new("Local", PathBuf::from("/tmp/local-lab"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Hera", "Worker", Provider::Hermes);
    agent.model = Some("qwen4".to_string());
    agent.session_id = Some("sess-1".to_string());
    {
        let store = Store::open(&db_path).unwrap();
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agent).unwrap();
    }

    let loaded = Store::open(&db_path).unwrap().load_all_agents().unwrap();

    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].provider, Provider::Hermes);
    assert_eq!(loaded[0].model.as_deref(), Some("qwen4"));
    assert_eq!(loaded[0].session_id.as_deref(), Some("sess-1"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hermes_session_record_is_replaced_and_goes_with_its_agent() {
    use agent_lab::model::{HermesSession, TurnUsage};

    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Local", PathBuf::from("/tmp/local-lab"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let agents: Vec<AgentConfig> = ["Hera", "Rhea"]
        .map(|name| AgentConfig::new(lab.id, name, "Worker", Provider::Hermes))
        .to_vec();
    let mut record = HermesSession {
        session_id: "sess-1".to_string(),
        launch: "{}".to_string(),
        ..HermesSession::default()
    };
    for agent in &agents {
        store.upsert_agent(agent).unwrap();
        assert_eq!(store.hermes_session(agent.id).unwrap(), None);
        store.save_hermes_session(agent.id, &record).unwrap();
    }

    record.session_id = "sess-2".to_string();
    record.completed = true;
    record.totals = TurnUsage {
        input_tokens: 21_609,
        ..TurnUsage::default()
    };
    store.save_hermes_session(agents[0].id, &record).unwrap();
    let loaded = store.hermes_session(agents[0].id).unwrap();
    assert_eq!(loaded.as_ref(), Some(&record));

    store.delete_agent(agents[0].id).unwrap();
    assert_eq!(store.hermes_session(agents[0].id).unwrap(), None);
    store.save_hermes_session(agents[0].id, &record).unwrap();
    assert_eq!(store.hermes_session(agents[0].id).unwrap(), None);
    assert!(store.hermes_session(agents[1].id).unwrap().is_some());
    store.delete_lab(lab.id).unwrap();
    assert_eq!(store.hermes_session(agents[1].id).unwrap(), None);
}

#[test]
fn an_unknown_provider_loads_as_unsupported_and_keeps_its_stored_name() {
    use rusqlite::Connection;

    let dir = std::env::temp_dir().join(format!("agent-lab-unknown-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("agent_lab.db");
    let store = Store::open(&db_path).unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp/unknown-lab"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let agent = AgentConfig::new(lab.id, "Nova", "Worker", Provider::Agy);
    store.upsert_agent(&agent).unwrap();
    let conn = Connection::open(&db_path).unwrap();
    conn.execute("UPDATE agents SET provider = 'future-cli'", [])
        .unwrap();
    let stored_name = || -> String {
        conn.query_row("SELECT provider FROM agents", [], |row| row.get(0))
            .unwrap()
    };

    let mut loaded = store.load_all_agents().unwrap().remove(0);
    assert_eq!(loaded.provider, Provider::Unsupported);

    loaded.name = "Renamed".to_string();
    store.upsert_agent(&loaded).unwrap();
    assert_eq!(stored_name(), "future-cli");
    let reloaded = store.load_all_agents().unwrap().remove(0);
    assert_eq!(reloaded.name, "Renamed");
    assert_eq!(reloaded.provider, Provider::Unsupported);

    loaded.provider = Provider::Claude;
    store.upsert_agent(&loaded).unwrap();
    assert_eq!(stored_name(), "claude");
    let _ = std::fs::remove_dir_all(&dir);
}
