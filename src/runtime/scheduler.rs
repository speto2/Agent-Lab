use chrono::{DateTime, Duration, Local, LocalResult, NaiveDateTime, TimeZone, Utc};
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
    AgentConfig, BrowserAccess, Lab, LabLink, RunStatus, StepRun, Workflow, WorkflowRun,
    WorkflowTrigger,
};
use crate::runtime::capabilities::load_capability_state;
use crate::runtime::protocol::{RuntimeEvent, TurnId, TurnOutcome, TurnRequest};
use crate::ui::theme::{AppSettings, APP_SETTINGS_KEY};

/// Renders `{{input}}`, `{{workflow.input}}`, `{{prev.output}}`, and `{{step.N.output}}` (1-indexed).
///
/// Single pass: substituted text is never scanned again, so an input or step
/// output that itself contains `{{...}}` is inserted literally.
pub fn render_prompt_template(
    template: &str,
    initial_input: &str,
    step_outputs: &[String],
) -> String {
    let prev = step_outputs
        .last()
        .map(|s| s.as_str())
        .unwrap_or(initial_input);
    let resolve = |name: &str| -> Option<&str> {
        match name {
            "input" | "workflow.input" => Some(initial_input),
            "prev.output" => Some(prev),
            _ => name
                .strip_prefix("step.")
                .and_then(|n| n.strip_suffix(".output"))
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| step_outputs.get(i))
                .map(|s| s.as_str()),
        }
    };

    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after
            .find("}}")
            .and_then(|end| Some((end, resolve(&after[..end])?)))
        {
            Some((end, value)) => {
                out.push_str(value);
                rest = &after[end + 2..];
            }
            None => {
                // Not a known token: emit one brace and rescan from the next one.
                out.push('{');
                rest = &rest[start + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Accepts 5-field (`min hr dom mon dow`) and 6/7-field cron, in local time.
///
/// Weekday numbering differs: 5-field expressions use Unix numbering (0-6 with
/// 0 or 7 = Sunday, 1 = Monday) and are translated here. 6/7-field expressions
/// are passed to the `cron` crate as written, so they use its numbering
/// (1-7, 1 = Sunday); weekday names are safe in both forms.
pub fn parse_cron_schedule(expression: &str) -> Result<Schedule, String> {
    let trimmed = expression.trim();
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    let normalized = match fields.len() {
        // The `cron` crate numbers weekdays 1-7 starting at Sunday, while the
        // standard 5-field syntax uses 0-6 (or 7) starting at Sunday, so a plain
        // `0 9 * * 1` would fire on Sundays instead of Mondays.
        5 => format!(
            "0 {} {} {} {} {}",
            fields[0],
            fields[1],
            fields[2],
            fields[3],
            unix_weekday_field(fields[4])?
        ),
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

/// Rewrites a standard cron day-of-week field into the `cron` crate's
/// numbering (1-7, Sunday = 1). Input numbers are Unix-style (0-7, with 0 and 7
/// both Sunday); weekday names (`MON`, `tuesday`) may be mixed with numbers in
/// lists and ranges (`1,TUE`, `MON-3`). The result is an explicit list of days.
/// `*` and `?` pass through unchanged.
fn unix_weekday_field(field: &str) -> Result<String, String> {
    if field == "*" || field == "?" {
        return Ok(field.to_string());
    }
    let bad = || format!("Invalid day-of-week field '{}'", field);
    // One endpoint: a number 0-7 or a weekday name (Sunday = 0).
    let day = |tok: &str| -> Result<usize, String> {
        if let Ok(n) = tok.parse::<usize>() {
            return Ok(n);
        }
        const NAMES: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
        let lower = tok.to_ascii_lowercase();
        NAMES
            .iter()
            .position(|n| lower == *n || (lower.len() > 3 && lower.starts_with(n)))
            .ok_or_else(bad)
    };
    let mut days = [false; 7];
    for item in field.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((r, s)) => (r, s.parse::<usize>().map_err(|_| bad())?.max(1)),
            None => (item, 1),
        };
        let (lo, hi) = if range == "*" {
            (0, 6)
        } else if let Some((a, b)) = range.split_once('-') {
            (day(a)?, day(b)?)
        } else {
            let n = day(range)?;
            (n, if item.contains('/') { 6 } else { n })
        };
        if lo > hi || hi > 7 {
            return Err(bad());
        }
        for d in (lo..=hi).step_by(step) {
            days[d % 7] = true;
        }
    }
    let list: Vec<String> = (0..7)
        .filter(|d| days[*d])
        .map(|d| (d + 1).to_string())
        .collect();
    Ok(list.join(","))
}

fn resolve_local(wall: NaiveDateTime) -> Option<DateTime<Utc>> {
    let (a, b) = match Local.from_local_datetime(&wall) {
        LocalResult::Single(t) => (Some(t), None),
        LocalResult::Ambiguous(a, b) => (Some(a), Some(b)),
        LocalResult::None => (None, None),
    };
    [a, b]
        .into_iter()
        .flatten()
        .map(|t| t.with_timezone(&Utc))
        .filter(|t| t.with_timezone(&Local).naive_local() == wall)
        .min()
}

fn next_cron(sched: &Schedule, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let wall = from.with_timezone(&Local).naive_local().and_utc();
    sched
        .after(&wall)
        .filter_map(|w| resolve_local(w.naive_utc()))
        .find(|t| *t > from)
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
            Ok(next_cron(&sched, from))
        }
    }
}

pub fn preview_cron_runs(expression: &str, count: usize) -> Result<Vec<DateTime<Utc>>, String> {
    let sched = parse_cron_schedule(expression)?;
    let first = next_cron(&sched, Utc::now());
    Ok(std::iter::successors(first, |t| next_cron(&sched, *t))
        .take(count)
        .collect())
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
            if let Some(target_lab) = labs.get(&link.to_lab_id).filter(|l| !l.is_command()) {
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
    execute_workflow_with_depth(
        workflow,
        initial_input,
        trigger_source,
        0,
        store,
        executor,
        event_tx,
    )
    .await
}

pub async fn execute_workflow_with_depth<E: StepExecutor>(
    workflow: Workflow,
    initial_input: String,
    trigger_source: String,
    origin_depth: u8,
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
    let custom_presets = store.load_custom_presets().unwrap_or_default();
    let capabilities = load_capability_state(&store);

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

        let turn_id = TurnId::fresh();
        let _ = event_tx.send(RuntimeEvent::WorkflowTriggeredMessage {
            agent_id: agent.id,
            turn_id,
            prompt: rendered_prompt.clone(),
            workflow_name: workflow.name.clone(),
            origin_depth,
        });

        let linked_dirs = resolve_linked_dirs(lab.id, &labs_map, &links);
        let mut turn_agent = agent.clone();
        let memories = store.list_memories(agent.id).unwrap_or_default();
        turn_agent.system_prompt = crate::overseer::knowledge::effective_system_prompt(
            &agent,
            &custom_presets,
            None,
            &memories,
        );
        let behavior_reminder =
            crate::overseer::knowledge::active_behavior_reminder(&agent, &custom_presets);
        let browser_mcp = (agent.browser_access == BrowserAccess::Attach).then(|| {
            let settings: AppSettings = store
                .get_setting(APP_SETTINGS_KEY)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            settings.browser_mcp_raw()
        });
        let req = TurnRequest {
            turn_id,
            agent: turn_agent,
            lab: lab.clone(),
            linked_dirs,
            prompt: rendered_prompt,
            user_prompt: String::new(),
            permission_override: step.permission_override,
            timeout_secs: Some(step.timeout_secs.max(15)),
            is_workflow: true,
            behavior_reminder,
            worker_reminder: None,
            raw_prompt: false,
            force_system_prompt: false,
            auto_compact_window: None,
            browser_mcp,
            capability_limits: capabilities.limits_for(&agent),
            agy_profile_dir: None,
            task_session: None,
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

pub fn resync_cron_next_runs(store: &Store, now: DateTime<Utc>) {
    let workflows = match store.load_all_workflows() {
        Ok(workflows) => workflows,
        Err(e) => {
            tracing::error!("Failed to load workflows to resync cron schedules: {e}");
            return;
        }
    };
    for mut wf in workflows {
        let is_cron = matches!(wf.trigger, WorkflowTrigger::Cron { .. });
        let is_future = wf.next_run_at.is_some_and(|t| t > now);
        if !wf.enabled || !is_cron || !is_future {
            continue;
        }
        let next = match compute_next_run(&wf.trigger, now) {
            Ok(next) => next,
            Err(e) => {
                tracing::error!("Failed to resync the schedule of '{}': {e}", wf.name);
                continue;
            }
        };
        if next == wf.next_run_at {
            continue;
        }
        wf.next_run_at = next;
        if let Err(e) = store.upsert_workflow(&wf) {
            tracing::error!("Failed to save the resynced schedule of '{}': {e}", wf.name);
        }
    }
}
