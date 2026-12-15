use chrono::{DateTime, Duration, Utc};
use cron::Schedule;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::db::Store;
use crate::model::{
    AgentConfig, Lab, LabLink, PermissionMode, RunStatus, StepRun, Workflow, WorkflowRun,
    WorkflowTrigger,
};
use crate::runtime::protocol::{RuntimeEvent, TurnOutcome, TurnRequest};

/// Renders `{{input}}`, `{{workflow.input}}`, `{{prev.output}}`, and `{{step.N.output}}` (1-indexed).
pub fn render_prompt_template(
    template: &str,
    initial_input: &str,
    step_outputs: &[String],
) -> String {
    let prev = step_outputs
        .last()
        .map(|s| s.as_str())
        .unwrap_or(initial_input);

    let mut rendered = template
        .replace("{{input}}", initial_input)
        .replace("{{workflow.input}}", initial_input)
        .replace("{{prev.output}}", prev);

    for (idx, out) in step_outputs.iter().enumerate() {
        let token = format!("{{{{step.{}.output}}}}", idx + 1);
        rendered = rendered.replace(&token, out);
    }

    rendered
}

/// Accepts both standard 5-field cron (`min hr dom mon dow`) and 6/7-field cron.
pub fn parse_cron_schedule(expression: &str) -> Result<Schedule, String> {
    let trimmed = expression.trim();
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    let normalized = match fields.len() {
        5 => format!("0 {}", trimmed),
        6 | 7 => trimmed.to_string(),
        _ => {
            return Err(format!(
                "Expected 5-field cron (e.g. '0 2 * * *') or 6-field cron, got {} fields",
                fields.len()
            ));
        }
    };
    Schedule::from_str(&normalized).map_err(|e| format!("Invalid cron expression: {}", e))
}

pub fn compute_next_run(
    trigger: &WorkflowTrigger,
    from: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, String> {
    match trigger {
        WorkflowTrigger::Manual => Ok(None),
        WorkflowTrigger::Interval { minutes } => {
            let mins = (*minutes).max(1) as i64;
            Ok(Some(from + Duration::minutes(mins)))
        }
        WorkflowTrigger::Cron { expression } => {
            let sched = parse_cron_schedule(expression)?;
            Ok(sched.after(&from).next())
        }
    }
}

pub fn preview_cron_runs(expression: &str, count: usize) -> Result<Vec<DateTime<Utc>>, String> {
    let sched = parse_cron_schedule(expression)?;
    Ok(sched.upcoming(Utc).take(count).collect())
}

pub trait StepExecutor: Send + Sync {
    fn execute_step(
        &self,
        req: TurnRequest,
    ) -> Pin<Box<dyn Future<Output = Result<TurnOutcome, String>> + Send + '_>>;
}

/// Computes `--add-dir` paths granted to `lab_id` via outgoing LabLinks with `share_workspace_dir`.
pub fn resolve_linked_dirs(
    lab_id: Uuid,
    labs: &HashMap<Uuid, Lab>,
    links: &[LabLink],
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for link in links {
        if link.share_workspace_dir && link.from_lab_id == lab_id {
            if let Some(target_lab) = labs.get(&link.to_lab_id) {
                if !dirs.contains(&target_lab.root_path) {
                    dirs.push(target_lab.root_path.clone());
                }
            }
        }
    }
    dirs
}

pub async fn execute_workflow<E: StepExecutor>(
    workflow: Workflow,
    initial_input: String,
    trigger_source: String,
    store: Store,
    executor: Arc<E>,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
) -> WorkflowRun {
    let mut run = WorkflowRun {
        id: Uuid::new_v4(),
        workflow_id: workflow.id,
        workflow_name: workflow.name.clone(),
        trigger_source,
        initial_input: initial_input.clone(),
        status: RunStatus::Running,
        step_runs: workflow
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| StepRun {
                step_id: s.id,
                agent_id: s.agent_id,
                order: i + 1,
                status: RunStatus::Queued,
                rendered_prompt: String::new(),
                output: String::new(),
                error: None,
                tokens_used: 0,
                started_at: None,
                finished_at: None,
            })
            .collect(),
        started_at: Utc::now(),
        finished_at: None,
    };

    let _ = store.upsert_workflow_run(&run);
    let _ = event_tx.send(RuntimeEvent::WorkflowRunUpdated(run.clone()));

    let labs_map: HashMap<Uuid, Lab> = store
        .load_all_labs()
        .unwrap_or_default()
        .into_iter()
        .map(|l| (l.id, l))
        .collect();
    let agents_map: HashMap<Uuid, AgentConfig> = store
        .load_all_agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.id, a))
        .collect();
    let links = store.load_all_links().unwrap_or_default();

    let mut step_outputs: Vec<String> = Vec::new();
    let mut prev_agent_lab: Option<(Uuid, Uuid)> = None;
    let mut any_failed = false;

    for (idx, step) in workflow.steps.iter().enumerate() {
        let rendered_prompt =
            render_prompt_template(&step.prompt_template, &initial_input, &step_outputs);

        run.step_runs[idx].rendered_prompt = rendered_prompt.clone();
        run.step_runs[idx].status = RunStatus::Running;
        run.step_runs[idx].started_at = Some(Utc::now());
        let _ = store.upsert_workflow_run(&run);
        let _ = event_tx.send(RuntimeEvent::WorkflowRunUpdated(run.clone()));

        let Some(agent) = agents_map.get(&step.agent_id).cloned() else {
            let err = format!("Agent {} not found", step.agent_id);
            run.step_runs[idx].status = RunStatus::Failed;
            run.step_runs[idx].error = Some(err);
            run.step_runs[idx].finished_at = Some(Utc::now());
            any_failed = true;
            step_outputs.push(String::new());
            if !step.continue_on_error {
                break;
            }
            continue;
        };

        let Some(lab) = labs_map.get(&agent.lab_id).cloned() else {
            let err = format!("Lab {} not found for agent {}", agent.lab_id, agent.name);
            run.step_runs[idx].status = RunStatus::Failed;
            run.step_runs[idx].error = Some(err);
            run.step_runs[idx].finished_at = Some(Utc::now());
            any_failed = true;
            step_outputs.push(String::new());
            if !step.continue_on_error {
                break;
            }
            continue;
        };

        // Fire handoff packet visual when transitioning from previous step to this step
        if let Some((from_agent, from_lab)) = prev_agent_lab {
            let _ = event_tx.send(RuntimeEvent::HandoffPacketFired {
                from_lab,
                to_lab: lab.id,
                from_agent,
                to_agent: agent.id,
                label: format!("{} · Step {}", workflow.name, idx + 1),
            });
        }

        let _ = event_tx.send(RuntimeEvent::WorkflowTriggeredMessage {
            agent_id: agent.id,
            prompt: rendered_prompt.clone(),
            workflow_name: workflow.name.clone(),
        });

        let linked_dirs = resolve_linked_dirs(lab.id, &labs_map, &links);
        let req = TurnRequest {
            agent: agent.clone(),
            lab: lab.clone(),
            linked_dirs,
            prompt: rendered_prompt,
            permission_override: step.permission_override,
            timeout_secs: Some(step.timeout_secs.max(15)),
            is_workflow: true,
        };

        let result = executor.execute_step(req).await;
        match result {
            Ok(outcome) => {
                run.step_runs[idx].status = RunStatus::Succeeded;
                run.step_runs[idx].output = outcome.final_text.clone();
                run.step_runs[idx].tokens_used = outcome.usage.effective_total();
                run.step_runs[idx].finished_at = Some(Utc::now());
                step_outputs.push(outcome.final_text);
                prev_agent_lab = Some((agent.id, lab.id));
            }
            Err(err) => {
                run.step_runs[idx].status = RunStatus::Failed;
                run.step_runs[idx].error = Some(err);
                run.step_runs[idx].finished_at = Some(Utc::now());
                any_failed = true;
                step_outputs.push(String::new());
                let _ = store.upsert_workflow_run(&run);
                let _ = event_tx.send(RuntimeEvent::WorkflowRunUpdated(run.clone()));
                if !step.continue_on_error {
                    break;
                }
            }
        }

        let _ = store.upsert_workflow_run(&run);
        let _ = event_tx.send(RuntimeEvent::WorkflowRunUpdated(run.clone()));
    }

    // Steps never reached because an earlier step failed and aborted the run.
    for step_run in run.step_runs.iter_mut() {
        if step_run.status == RunStatus::Queued {
            step_run.status = RunStatus::Cancelled;
        }
    }

    run.status = if any_failed {
        RunStatus::Failed
    } else {
        RunStatus::Succeeded
    };
    run.finished_at = Some(Utc::now());
    let _ = store.upsert_workflow_run(&run);
    let _ = event_tx.send(RuntimeEvent::WorkflowRunUpdated(run.clone()));

    // Update only the run timestamps on the *current* stored workflow, so edits
    // made while this run was in flight are kept and a workflow deleted mid-run
    // is not recreated.
    let now = Utc::now();
    let current = store
        .load_all_workflows()
        .unwrap_or_default()
        .into_iter()
        .find(|w| w.id == workflow.id);
    if let Some(mut updated_wf) = current {
        updated_wf.last_run_at = Some(now);
        if updated_wf.enabled {
            updated_wf.next_run_at = compute_next_run(&updated_wf.trigger, now).ok().flatten();
        }
        let _ = store.upsert_workflow(&updated_wf);
    }

    run
}

/// One Night Shift scheduler tick: returns the enabled workflows due at `now`.
///
/// Each returned workflow has its `next_run_at` advanced and persisted *before*
/// it is returned, so the next tick cannot fire it again while it is still
/// running. Enabled workflows with no `next_run_at` get one scheduled (not run).
pub fn claim_due_workflows(store: &Store, now: DateTime<Utc>) -> Vec<Workflow> {
    let mut due = Vec::new();
    for mut wf in store.load_all_workflows().unwrap_or_default() {
        if !wf.enabled {
            continue;
        }
        match wf.next_run_at {
            Some(next_at) if next_at <= now => {
                wf.next_run_at = compute_next_run(&wf.trigger, now).ok().flatten();
                let _ = store.upsert_workflow(&wf);
                due.push(wf);
            }
            None => {
                if let Ok(Some(next_at)) = compute_next_run(&wf.trigger, now) {
                    wf.next_run_at = Some(next_at);
                    let _ = store.upsert_workflow(&wf);
                }
            }
            _ => {}
        }
    }
    due
}

/// Helper to suggest a safe default permission mode for unattended workflow steps.
pub fn recommended_workflow_permission(mode: PermissionMode) -> PermissionMode {
    match mode {
        PermissionMode::AcceptEdits => PermissionMode::Auto,
        other => other,
    }
}
