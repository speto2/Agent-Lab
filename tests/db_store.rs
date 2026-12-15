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
    assert_eq!(store.schema_version().unwrap(), 3);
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
