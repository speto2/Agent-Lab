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
    let lab_b = Lab::new("Frontend Lab", PathBuf::from("/tmp/frontend"), [700.0, 100.0]);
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
