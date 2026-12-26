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
                    cache_creation_tokens: 0,
                    context_tokens: 0,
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
    wf.steps.push(WorkflowStep::new(
        2,
        agent_b.id,
        "Implement: {{prev.output}}",
    ));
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
    assert_eq!(
        run.step_runs[0].output,
        "[Planner processed]: Analyze auth module"
    );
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

/// Executor whose behaviour per call is chosen by a closure, so a test can
/// fail specific steps or mutate the store while a run is in flight.
struct FnExecutor<F>(F);

impl<F> StepExecutor for FnExecutor<F>
where
    F: Fn(&TurnRequest) -> Result<String, String> + Send + Sync,
{
    fn execute_step(
        &self,
        req: TurnRequest,
    ) -> Pin<Box<dyn Future<Output = Result<TurnOutcome, String>> + Send + '_>> {
        let result = (self.0)(&req).map(|text| TurnOutcome {
            final_text: text,
            session_id: None,
            usage: TurnUsage::default(),
            duration_secs: 0.0,
            permission_blocked: None,
        });
        Box::pin(async move { result })
    }
}

fn one_lab_three_agents(store: &Store) -> (Lab, Vec<AgentConfig>) {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let agents: Vec<AgentConfig> = ["One", "Two", "Three"]
        .iter()
        .map(|n| {
            let a = AgentConfig::new(lab.id, *n, "Worker", Provider::Claude);
            store.upsert_agent(&a).unwrap();
            a
        })
        .collect();
    (lab, agents)
}

#[tokio::test]
async fn failed_step_aborts_run_and_cancels_remaining_steps() {
    let store = Store::open_in_memory().unwrap();
    let (_lab, agents) = one_lab_three_agents(&store);
    let mut wf = Workflow::new("Abort");
    for (i, a) in agents.iter().enumerate() {
        wf.steps.push(WorkflowStep::new(i + 1, a.id, "go"));
    }
    store.upsert_workflow(&wf).unwrap();

    let fail_second = FnExecutor(|req: &TurnRequest| {
        if req.agent.name == "Two" {
            Err("boom".to_string())
        } else {
            Ok("ok".to_string())
        }
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    let run = execute_workflow(
        wf,
        String::new(),
        "Test".into(),
        store.clone(),
        Arc::new(fail_second),
        tx,
    )
    .await;

    assert_eq!(run.status, RunStatus::Failed);
    let statuses: Vec<RunStatus> = run.step_runs.iter().map(|s| s.status).collect();
    assert_eq!(
        statuses,
        vec![
            RunStatus::Succeeded,
            RunStatus::Failed,
            RunStatus::Cancelled
        ]
    );
    assert_eq!(run.step_runs[1].error.as_deref(), Some("boom"));

    // The persisted run matches what was returned.
    let stored = store.load_recent_workflow_runs(5).unwrap();
    assert_eq!(stored[0].step_runs[2].status, RunStatus::Cancelled);
}

#[tokio::test]
async fn continue_on_error_runs_later_steps_with_empty_prev_output() {
    let store = Store::open_in_memory().unwrap();
    let (_lab, agents) = one_lab_three_agents(&store);
    let mut wf = Workflow::new("Keep going");
    let mut s1 = WorkflowStep::new(1, agents[0].id, "first");
    s1.continue_on_error = true;
    wf.steps.push(s1);
    wf.steps
        .push(WorkflowStep::new(2, agents[1].id, "prev=[{{prev.output}}]"));
    store.upsert_workflow(&wf).unwrap();

    let exec = FnExecutor(|req: &TurnRequest| {
        if req.agent.name == "One" {
            Err("flaky".to_string())
        } else {
            Ok(req.prompt.clone())
        }
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    let run = execute_workflow(wf, String::new(), "Test".into(), store, Arc::new(exec), tx).await;

    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.step_runs[1].status, RunStatus::Succeeded);
    assert_eq!(run.step_runs[1].output, "prev=[]");
}

#[tokio::test]
async fn step_for_deleted_agent_fails_with_clear_error() {
    let store = Store::open_in_memory().unwrap();
    let (_lab, agents) = one_lab_three_agents(&store);
    let mut wf = Workflow::new("Orphan");
    wf.steps.push(WorkflowStep::new(1, agents[0].id, "go"));
    store.upsert_workflow(&wf).unwrap();
    store.delete_agent(agents[0].id).unwrap();

    let (tx, _rx) = mpsc::unbounded_channel();
    let run = execute_workflow(
        wf,
        String::new(),
        "Test".into(),
        store,
        Arc::new(MockExecutor),
        tx,
    )
    .await;

    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.step_runs[0]
        .error
        .as_deref()
        .unwrap()
        .contains("not found"));
}

#[tokio::test]
async fn edits_made_during_a_run_are_not_overwritten() {
    let store = Store::open_in_memory().unwrap();
    let (_lab, agents) = one_lab_three_agents(&store);
    let mut wf = Workflow::new("Original name");
    wf.steps.push(WorkflowStep::new(1, agents[0].id, "go"));
    store.upsert_workflow(&wf).unwrap();

    // While the step runs, the user renames the workflow and adds a step.
    let editing_store = store.clone();
    let wf_id = wf.id;
    let extra_agent = agents[1].id;
    let exec = FnExecutor(move |_req: &TurnRequest| {
        let mut current = editing_store
            .load_all_workflows()
            .unwrap()
            .into_iter()
            .find(|w| w.id == wf_id)
            .unwrap();
        current.name = "Edited mid-run".to_string();
        current
            .steps
            .push(WorkflowStep::new(2, extra_agent, "added later"));
        editing_store.upsert_workflow(&current).unwrap();
        Ok("done".to_string())
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    execute_workflow(
        wf,
        String::new(),
        "Test".into(),
        store.clone(),
        Arc::new(exec),
        tx,
    )
    .await;

    let after = store.load_all_workflows().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].name, "Edited mid-run");
    assert_eq!(after[0].steps.len(), 2);
    assert!(after[0].last_run_at.is_some());
}

#[tokio::test]
async fn workflow_deleted_during_a_run_is_not_recreated() {
    let store = Store::open_in_memory().unwrap();
    let (_lab, agents) = one_lab_three_agents(&store);
    let mut wf = Workflow::new("Short lived");
    wf.steps.push(WorkflowStep::new(1, agents[0].id, "go"));
    store.upsert_workflow(&wf).unwrap();

    let deleting_store = store.clone();
    let wf_id = wf.id;
    let exec = FnExecutor(move |_req: &TurnRequest| {
        deleting_store.delete_workflow(wf_id).unwrap();
        Ok("done".to_string())
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    execute_workflow(
        wf,
        String::new(),
        "Test".into(),
        store.clone(),
        Arc::new(exec),
        tx,
    )
    .await;

    assert!(store.load_all_workflows().unwrap().is_empty());
}

#[test]
fn night_shift_tick_claims_due_workflows_exactly_once() {
    use agent_lab::runtime::scheduler::claim_due_workflows;
    use chrono::Duration;

    let store = Store::open_in_memory().unwrap();
    let now = Utc::now();

    let mut due = Workflow::new("Due");
    due.enabled = true;
    due.trigger = WorkflowTrigger::Interval { minutes: 30 };
    due.next_run_at = Some(now - Duration::seconds(1));

    let mut disabled = Workflow::new("Disabled");
    disabled.trigger = WorkflowTrigger::Interval { minutes: 30 };
    disabled.next_run_at = Some(now - Duration::seconds(1));

    let mut unscheduled = Workflow::new("Unscheduled");
    unscheduled.enabled = true;
    unscheduled.trigger = WorkflowTrigger::Interval { minutes: 10 };

    let mut manual = Workflow::new("Manual");
    manual.enabled = true;

    let mut future = Workflow::new("Future");
    future.enabled = true;
    future.trigger = WorkflowTrigger::Interval { minutes: 30 };
    future.next_run_at = Some(now + Duration::minutes(5));

    for wf in [&due, &disabled, &unscheduled, &manual, &future] {
        store.upsert_workflow(wf).unwrap();
    }

    let claimed = claim_due_workflows(&store, now);
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, due.id);

    // A second tick at the same instant must not fire it again.
    assert!(claim_due_workflows(&store, now).is_empty());

    let stored: std::collections::HashMap<_, _> = store
        .load_all_workflows()
        .unwrap()
        .into_iter()
        .map(|w| (w.name.clone(), w))
        .collect();
    assert_eq!(stored["Due"].next_run_at, Some(now + Duration::minutes(30)));
    assert_eq!(
        stored["Unscheduled"].next_run_at,
        Some(now + Duration::minutes(10)),
        "enabled workflow with no next_run_at is scheduled, not run"
    );
    assert_eq!(stored["Manual"].next_run_at, None);
    assert_eq!(
        stored["Disabled"].next_run_at,
        Some(now - Duration::seconds(1)),
        "disabled workflows are left alone"
    );
}

#[test]
fn five_field_cron_day_of_week_uses_unix_numbering() {
    use chrono::{Datelike, Local, Weekday};
    // Standard cron: 0 and 7 are Sunday, 1 is Monday ... 6 is Saturday.
    let days = |expr: &str| -> Vec<Weekday> {
        let mut out: Vec<Weekday> = preview_cron_runs(expr, 14)
            .unwrap_or_else(|e| panic!("{expr}: {e}"))
            .iter()
            .map(|d| d.with_timezone(&Local).weekday())
            .collect();
        out.sort_by_key(|d| d.num_days_from_monday());
        out.dedup();
        out
    };
    assert_eq!(days("0 9 * * 1"), [Weekday::Mon]);
    assert_eq!(days("0 9 * * 0"), [Weekday::Sun]);
    assert_eq!(days("0 9 * * 7"), [Weekday::Sun]);
    assert_eq!(days("0 9 * * 6"), [Weekday::Sat]);
    assert_eq!(
        days("0 9 * * 1-5"),
        [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri
        ]
    );
    assert_eq!(
        days("0 9 * * 5-7"),
        [Weekday::Fri, Weekday::Sat, Weekday::Sun]
    );
    assert_eq!(days("0 9 * * 1,3"), [Weekday::Mon, Weekday::Wed]);
    assert_eq!(days("0 9 * * MON"), [Weekday::Mon]);
    // Names and numbers can be mixed; numbers keep Unix meaning.
    assert_eq!(days("0 9 * * 1,TUE"), [Weekday::Mon, Weekday::Tue]);
    assert_eq!(
        days("0 9 * * MON-3"),
        [Weekday::Mon, Weekday::Tue, Weekday::Wed]
    );
    assert!(preview_cron_runs("0 9 * * 8", 1).is_err());
    assert!(preview_cron_runs("0 9 * * FUNDAY", 1).is_err());
}

#[test]
fn template_substitution_is_single_pass() {
    // Substituted text containing placeholders must not be expanded again.
    let outputs = vec![
        "see {{input}} and {{step.2.output}}".to_string(),
        "two".to_string(),
    ];
    let rendered = render_prompt_template(
        "A={{step.1.output}} B={{input}} C={{prev.output}}",
        "raw {{prev.output}}",
        &outputs,
    );
    assert_eq!(
        rendered,
        "A=see {{input}} and {{step.2.output}} B=raw {{prev.output}} C=two"
    );
    // Unknown or out-of-range tokens stay literal; stray braces survive.
    assert_eq!(
        render_prompt_template(
            "{{step.3.output}} {{nope}} {{{input}} {{input",
            "x",
            &outputs
        ),
        "{{step.3.output}} {{nope}} {x {{input"
    );
}

#[tokio::test]
async fn workflow_steps_apply_agent_role_and_personality_presets() {
    use agent_lab::model::{BehaviorPreset, PresetKind};
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingExecutor {
        recorded: Mutex<Vec<TurnRequest>>,
    }

    impl StepExecutor for RecordingExecutor {
        fn execute_step(
            &self,
            req: TurnRequest,
        ) -> Pin<Box<dyn Future<Output = Result<TurnOutcome, String>> + Send + '_>> {
            self.recorded.lock().unwrap().push(req);
            Box::pin(async move {
                Ok(TurnOutcome {
                    final_text: "ok".to_string(),
                    session_id: Some("mock-session".to_string()),
                    usage: TurnUsage::default(),
                    duration_secs: 0.1,
                    permission_blocked: None,
                })
            })
        }
    }

    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Main", PathBuf::from("/tmp/wf-preset"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();

    let custom_personality = BehaviorPreset::new_custom(
        PresetKind::Personality,
        "Surgical",
        "Ultra-focused",
        "Keep every change surgical and cite line numbers.",
    );
    store.upsert_custom_preset(&custom_personality).unwrap();

    let mut agent = AgentConfig::new(lab.id, "Aud", "Reviewer", Provider::Agy);
    agent.role_id = Some("role:reviewer".to_string());
    agent.personality_id = Some(custom_personality.id.clone());
    store.upsert_agent(&agent).unwrap();

    let mut wf = Workflow::new("Audit");
    wf.steps.push(WorkflowStep {
        id: uuid::Uuid::new_v4(),
        order: 1,
        agent_id: agent.id,
        prompt_template: "Check {{input}}".into(),
        permission_override: None,
        timeout_secs: 30,
        continue_on_error: false,
    });
    store.upsert_workflow(&wf).unwrap();

    let exec = Arc::new(RecordingExecutor::default());
    let (tx, _rx) = mpsc::unbounded_channel();
    let run = execute_workflow(wf, "diff".into(), "Manual".into(), store, exec.clone(), tx).await;
    assert_eq!(run.status, RunStatus::Succeeded);

    let reqs = exec.recorded.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].agent.system_prompt.contains("## Role: Reviewer"));
    assert!(reqs[0]
        .agent
        .system_prompt
        .contains("## Personality: Surgical"));
    assert!(reqs[0]
        .agent
        .system_prompt
        .contains("Keep every change surgical"));
    let rem = reqs[0]
        .behavior_reminder
        .as_deref()
        .expect("workflow step must carry behavior_reminder");
    assert!(rem.contains("## Role: Reviewer"));
    assert!(rem.contains("## Personality: Surgical"));
}

#[tokio::test]
async fn workflow_steps_carry_the_limits_of_each_agents_profile() {
    use agent_lab::model::{CapabilityCatalog, CapabilityLimits, CapabilityProfile, Selection};
    use std::sync::Mutex;

    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect();
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    store
        .save_capability_catalog(&CapabilityCatalog {
            skills: set(&["caveman", "vue-review"]),
            ..CapabilityCatalog::default()
        })
        .unwrap();
    store
        .save_agy_capability_catalog(&agent_lab::model::AgyCapabilityCatalog {
            skills: set(&["keep-agy", "drop-agy"]),
            ..agent_lab::model::AgyCapabilityCatalog::default()
        })
        .unwrap();
    let lean = CapabilityProfile {
        skills: Selection::Only(set(&["caveman"])),
        agy: agent_lab::model::AgySelections {
            skills: Selection::Only(set(&["keep-agy"])),
            ..agent_lab::model::AgySelections::default()
        },
        ..CapabilityProfile::new("Lean")
    };
    store.upsert_capability_profile(&lean).unwrap();

    let mut wf = Workflow::new("Profiles");
    for (order, (name, provider, profile)) in [
        ("lean", Provider::Claude, Some(lean.id.clone())),
        ("full", Provider::Claude, None),
        ("gone", Provider::Claude, Some("profile:gone".to_string())),
        ("agy", Provider::Agy, Some(lean.id.clone())),
    ]
    .into_iter()
    .enumerate()
    {
        let mut agent = AgentConfig::new(lab.id, name, "Worker", provider);
        agent.capability_profile_id = profile;
        store.upsert_agent(&agent).unwrap();
        wf.steps.push(WorkflowStep::new(order + 1, agent.id, "go"));
    }
    store.upsert_workflow(&wf).unwrap();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let executor = FnExecutor(move |req: &TurnRequest| {
        log.lock()
            .unwrap()
            .push((req.agent.name.clone(), req.capability_limits.clone()));
        Ok("ok".to_string())
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    execute_workflow(
        wf,
        String::new(),
        "Test".to_string(),
        store,
        Arc::new(executor),
        tx,
    )
    .await;

    let limits = CapabilityLimits {
        skills: set(&["vue-review"]),
        ..CapabilityLimits::default()
    };
    let agy_limits = CapabilityLimits {
        skills: set(&["drop-agy"]),
        ..CapabilityLimits::default()
    };
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("lean".to_string(), Some(limits)),
            ("full".to_string(), None),
            ("gone".to_string(), None),
            ("agy".to_string(), Some(agy_limits)),
        ]
    );
}

#[tokio::test]
async fn workflow_steps_never_request_fresh_session() {
    use std::sync::Mutex;

    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Claude);
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();

    let mut wf = Workflow::new("NoFresh");
    wf.steps.push(WorkflowStep::new(1, agent.id, "step 1"));
    wf.steps.push(WorkflowStep::new(2, agent.id, "step 2"));
    store.upsert_workflow(&wf).unwrap();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let executor = FnExecutor(move |req: &TurnRequest| {
        log.lock().unwrap().push(req.task_session);
        Ok("ok".to_string())
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    execute_workflow(
        wf,
        String::new(),
        "Test".to_string(),
        store,
        Arc::new(executor),
        tx,
    )
    .await;

    assert_eq!(*seen.lock().unwrap(), [None, None]);
}
