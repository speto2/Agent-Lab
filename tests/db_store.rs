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
