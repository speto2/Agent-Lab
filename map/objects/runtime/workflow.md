---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Multi-step Workflow definitions, cron/interval triggers, WorkflowRun history, and execution engine
entity: src/model/workflow.rs
---

# Workflow

Chained multi-agent automation definitions (`Workflow`, `WorkflowStep`, `WorkflowTrigger`), execution records (`WorkflowRun`, `StepRun`), and the sequential handoff engine (`src/runtime/scheduler.rs`).

## Why this shape

Abstracting step execution behind the `StepExecutor` trait (`src/runtime/scheduler.rs:82-87`) lets `execute_workflow()` run end-to-end against real `TurnRunner` in production and a `MockExecutor` in integration tests, while persisting `WorkflowRun` after every step so crashes or Night Shift runs remain inspectable on disk.

## Shape

- `WorkflowTrigger` (`src/model/workflow.rs:8-22`): `Manual | Interval { minutes } | Cron { expression }`. `parse_cron_schedule()` (`src/runtime/scheduler.rs:44-58`) normalizes standard 5-field cron by prepending `"0 "` for the `cron` crate's seconds field.
- `WorkflowStep` (`src/model/workflow.rs:25-47`): `id`, `order`, `agent_id`, `prompt_template`, `permission_override`, `timeout_secs` (default 300, clamped >=15s at runtime), `continue_on_error`.
- `Workflow` (`src/model/workflow.rs:50-76`): `id`, `name`, `description`, `enabled`, `trigger`, `steps`, `last_run_at`, `next_run_at`, `created_at`.
- `WorkflowRun` & `StepRun` (`src/model/workflow.rs:79-131`): `RunStatus` (`Queued | Running | Succeeded | Failed | Cancelled`), per-step rendered prompt, output, error, token count, timestamps.
- Template engine (`src/runtime/scheduler.rs:20-41`): substitutes `{{input}}`, `{{workflow.input}}`, `{{prev.output}}` (falls back to initial input on step 1), and 1-indexed `{{step.N.output}}`.
- `recommended_workflow_permission()` (`src/runtime/scheduler.rs:323-328`): upgrades `AcceptEdits` to `Auto` for unattended runs.
- `claim_due_workflows()` (`src/runtime/scheduler.rs:298-320`): one Night Shift tick; returns due enabled workflows after advancing and persisting their `next_run_at`.
- Run end state: steps never reached after an aborting failure are `Cancelled`; `last_run_at`/`next_run_at` are written onto a fresh copy of the workflow from SQLite, never the run's starting snapshot.

## Connected to

- **owns:** `WorkflowStep` list (embedded JSON in `workflows`), `StepRun` list (embedded JSON in `workflow_runs`)
- **owned-by:** SQLite `workflows` & `workflow_runs` tables (`Store`)
- **joins:** [agent.md](../agents/agent.md) (`WorkflowStep.agent_id`), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (cross-Lab step pairs auto-create `WorkflowHandoff` conduits and fire `HandoffPacketFired`), [runtime-manager.md](runtime-manager.md) (5s cron poller & `StepExecutor`)
- **looks-like-but-is-not:** `Workflow` is the reusable blueprint; `WorkflowRun` is an immutable-once-terminal execution log row.

## If you change this

- **Hits:** [sqlite-store.md](sqlite-store.md) (`workflows` & `workflow_runs` tables), [runtime-manager.md](runtime-manager.md) (5s scheduler loop), [panels-and-windows.md](../ui/panels-and-windows.md) (`WorkflowPanelState` editor & history), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (`derive_effective_conduits`), [tests/workflow_engine.rs](../../../tests/workflow_engine.rs)
- **Does not hit:** [provider-adapters.md](provider-adapters.md) (adapters only see `TurnRequest` with `is_workflow: true`)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | persists `Workflow` and `WorkflowRun` rows |
| `scheduler.rs` / `manager.rs` | schedules and executes workflow runs |
| `workflow_panel.rs` / `top_bar.rs` | edits workflows, toggles Night Shift, views run history |

## See

- Source: [src/model/workflow.rs](../../../src/model/workflow.rs), [src/runtime/scheduler.rs](../../../src/runtime/scheduler.rs)
- Process: [execute-workflow.md](../../processes/execute-workflow.md)
- Tests: [tests/workflow_engine.rs](../../../tests/workflow_engine.rs)
