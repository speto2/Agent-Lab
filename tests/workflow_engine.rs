use agent_lab::db::Store;
use agent_lab::model::{
    AgentConfig, Lab, Provider, RunStatus, TurnUsage, Workflow, WorkflowStep, WorkflowTrigger,
};
use agent_lab::runtime::protocol::{RuntimeEvent, TurnOutcome, TurnRequest};
use agent_lab::runtime::scheduler::{
    compute_next_run, execute_workflow, preview_cron_runs, render_prompt_template, StepExecutor,
};
use chrono::Utc;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::mpsc;

struct MockExecutor;

impl StepExecutor for MockExecutor {
    fn execute_step(
        &self,
        req: TurnRequest,
    ) -> Pin<Box<dyn Future<Output = Result<TurnOutcome, String>> + Send + '_>> {
        Box::pin(async move {
            Ok(TurnOutcome {
                final_text: format!("[{} processed]: {}", req.agent.name, req.prompt),
                session_id: Some("mock-session".to_string()),
                usage: TurnUsage {
                    input_tokens: 50,
                    output_tokens: 25,
                    thinking_tokens: 0,
                    cache_read_tokens: 0,
                    total_tokens: 75,
                    tool_calls: 1,
                },
                duration_secs: 0.2,
                permission_blocked: None,
            })
        })
    }
}

#[test]
fn template_rendering_and_cron_scheduling() {
    let rendered = render_prompt_template(
        "Input={{input}} | Prev={{prev.output}} | First={{step.1.output}}",
        "build-v1",
        &["step1-ok".to_string(), "step2-ok".to_string()],
    );
    assert_eq!(rendered, "Input=build-v1 | Prev=step2-ok | First=step1-ok");

    let next = compute_next_run(
        &WorkflowTrigger::Cron {
            expression: "*/15 * * * *".to_string(),
        },
        Utc::now(),
    )
    .expect("valid 5-field cron");
    assert!(next.is_some());

    let preview = preview_cron_runs("0 2 * * *", 3).expect("cron preview");
    assert_eq!(preview.len(), 3);
}

#[tokio::test]
async fn executes_cross_lab_two_step_handoff_workflow() {
    let store = Store::open_in_memory().unwrap();
    let lab_a = Lab::new("Lab A", PathBuf::from("/tmp"), [0.0, 0.0]);
    let lab_b = Lab::new("Lab B", PathBuf::from("/tmp"), [600.0, 0.0]);
    store.upsert_lab(&lab_a).unwrap();
    store.upsert_lab(&lab_b).unwrap();

    let agent_a = AgentConfig::new(lab_a.id, "Planner", "Architect", Provider::Agy);
    let agent_b = AgentConfig::new(lab_b.id, "Builder", "Coder", Provider::Claude);
    store.upsert_agent(&agent_a).unwrap();
    store.upsert_agent(&agent_b).unwrap();

    let mut wf = Workflow::new("Cross-Lab Pipeline");
    wf.steps
        .push(WorkflowStep::new(1, agent_a.id, "Analyze {{input}}"));
    wf.steps
        .push(WorkflowStep::new(2, agent_b.id, "Implement: {{prev.output}}"));
    store.upsert_workflow(&wf).unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let run = execute_workflow(
        wf,
        "auth module".to_string(),
        "Test".to_string(),
        store.clone(),
        Arc::new(MockExecutor),
        tx,
    )
    .await;

    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.step_runs.len(), 2);
    assert_eq!(run.step_runs[0].output, "[Planner processed]: Analyze auth module");
    assert_eq!(
        run.step_runs[1].output,
        "[Builder processed]: Implement: [Planner processed]: Analyze auth module"
    );

    // Verify a cross-Lab handoff packet event was emitted for the 2D canvas
    let mut saw_handoff = false;
    while let Ok(ev) = rx.try_recv() {
        if let RuntimeEvent::HandoffPacketFired {
            from_lab, to_lab, ..
        } = ev
        {
            if from_lab == lab_a.id && to_lab == lab_b.id {
                saw_handoff = true;
            }
        }
    }
    assert!(saw_handoff, "expected cross-lab HandoffPacketFired event");
}
