---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Multi-step Workflow definitions, cron/interval triggers, WorkflowRun history, and execution engine
entity: src/model/workflow.rs
---

# Workflow

Chained multi-agent automation definitions (`Workflow`, `WorkflowStep`, `WorkflowTrigger`), execution records (`WorkflowRun`, `StepRun`), and the sequential handoff engine (`src/runtime/scheduler.rs`).

## Why this shape

Abstracting step execution behind the `StepExecutor` trait (`src/runtime/scheduler.rs`) lets `execute_workflow()` run end-to-end against real `TurnRunner` in production and a `MockExecutor` in integration tests, while persisting `WorkflowRun` after every step so crashes or Night Shift runs remain inspectable on disk.

## Shape

- `WorkflowTrigger` (`src/model/workflow.rs`): `Manual | Interval { minutes } | Cron { expression }`. `parse_cron_schedule()` (`src/runtime/scheduler.rs`) normalizes standard 5-field cron by prepending `"0 "` for the `cron` crate's seconds field, and translates its day-of-week field from Unix numbering (0-6, 0 or 7 = Sunday; names and mixed lists/ranges allowed) to the `cron` crate's 1-7 via `unix_weekday_field` (`src/runtime/scheduler.rs`). 6/7-field expressions go to the crate as written (1 = Sunday).
- Time zone: cron expressions match the machine's local wall clock; `next_run_at` is stored in UTC. `compute_next_run()` and `preview_cron_runs()` (`src/runtime/scheduler.rs`) take and return UTC and go through `next_cron`/`resolve_local`. Never pass `chrono::Local` to the `cron` crate: it gives wrong results at 02:00 on daylight saving change days.
- Daylight saving: a time that does not exist in spring is skipped that day; a time that occurs twice in fall runs once, at the first occurrence, so sub-hourly schedules pause for the repeated hour.
- `resync_cron_next_runs()` (`src/runtime/scheduler.rs`): at startup, recomputes the future `next_run_at` of enabled cron workflows. Overdue, disabled and interval workflows are left alone.
- `WorkflowStep` (`src/model/workflow.rs`): `id`, `order`, `agent_id`, `prompt_template`, `permission_override`, `timeout_secs` (default 300, clamped >=15s at runtime), `continue_on_error`.
- `Workflow` (`src/model/workflow.rs`): `id`, `name`, `description`, `lab_id: Option<Uuid>` (owning Lab; `None` = unassigned, `#[serde(default)]`), `origin_depth: u8` (`#[serde(default)]`, persisted creator dispatch depth so LO-created scheduled runs inherit it instead of resetting to 0), `enabled`, `trigger`, `steps`, `last_run_at`, `next_run_at`, `created_at`.
- `WorkflowRun` & `StepRun` (`src/model/workflow.rs`): `RunStatus` (`Queued | Running | Succeeded | Failed | Cancelled`), per-step rendered prompt, output, error, token count, timestamps.
- Template engine `render_prompt_template` (`src/runtime/scheduler.rs`): single pass (substituted text is never re-scanned; unknown or out-of-range tokens stay literal), substitutes `{{input}}`, `{{workflow.input}}`, `{{prev.output}}` (falls back to initial input on step 1), and 1-indexed `{{step.N.output}}`.
- `claim_due_workflows()` (`src/runtime/scheduler.rs`): one Night Shift tick; returns due enabled workflows after advancing and persisting their `next_run_at`.
- Capability profiles: `execute_workflow` loads the profiles and catalog from `Store` once per run (`load_capability_state`) and sets `TurnRequest.capability_limits` for each step, so a profile change applies from the next run.
- Overlap: a trigger for a workflow already running is skipped by `RunningWorkflowGuard` in [runtime-manager.md](runtime-manager.md); a skipped scheduled tick is dropped (its `next_run_at` was already advanced).
- Run end state: steps never reached after an aborting failure are `Cancelled`; `last_run_at`/`next_run_at` are written onto a fresh copy of the workflow from SQLite, never the run's starting snapshot.

## Connected to

- **owns:** `WorkflowStep` list (embedded JSON in `workflows`), `StepRun` list (embedded JSON in `workflow_runs`)
- **owned-by:** SQLite `workflows` & `workflow_runs` tables (`Store`)
- **joins:** [lab.md](../workspace/lab.md) (`Workflow.lab_id`, optional; detached to `None` when the Lab is deleted), [agent.md](../agents/agent.md) (`WorkflowStep.agent_id`), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (cross-Lab step pairs auto-create `WorkflowHandoff` conduits and fire `HandoffPacketFired`), [runtime-manager.md](runtime-manager.md) (5s cron poller & `StepExecutor`)
- **looks-like-but-is-not:** `Workflow` is the reusable blueprint; `WorkflowRun` is an immutable-once-terminal execution log row.

## If you change this

- **Hits:** [sqlite-store.md](sqlite-store.md) (`workflows` & `workflow_runs` tables), [runtime-manager.md](runtime-manager.md) (5s scheduler loop), [top-bar-and-panels.md](../ui/top-bar-and-panels.md) (`WorkflowPanelState` editor & history; sidebar lists attached workflows inside their Lab card), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (`derive_effective_conduits`), [tests/workflow_engine.rs](../../../tests/workflow_engine.rs)
- **Does not hit:** [provider-adapters.md](provider-adapters.md) (adapters only see `TurnRequest` with `is_workflow: true`)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | persists `Workflow` and `WorkflowRun` rows |
| `scheduler.rs` / `manager.rs` | schedules and executes workflow runs |
| `workflow_panel.rs` / `top_bar.rs` | edits workflows, toggles Night Shift, views run history |

## See

- Source: [src/model/workflow.rs](../../../src/model/workflow.rs), [src/runtime/scheduler.rs](../../../src/runtime/scheduler.rs)
- Decision: [ADR 0007](../../../docs/adr/0007-local-time-cron-and-startup-resync.md)
- Process: [execute-workflow.md](../../processes/execute-workflow.md)
- Tests: [tests/workflow_engine.rs](../../../tests/workflow_engine.rs), [tests/timezone.rs](../../../tests/timezone.rs)
