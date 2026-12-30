---
type: process
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Manual or Night Shift trigger -> sequential template handoffs across agents/labs -> animated conduit packets and run history
consumes: [../objects/runtime/workflow.md, ../objects/agents/agent.md, ../objects/workspace/lab.md, ../objects/workspace/lab-link-and-conduit.md]
produces: [../objects/runtime/sqlite-store.md, ../objects/agents/chat-and-activity.md]
---

# execute-workflow

Runs a multi-step `Workflow` either on demand or via the Night Shift background scheduler, chaining agent outputs through prompt templates and firing visual handoff packets between Labs.

## Input -> Movement -> Output

Input is a persisted `Workflow`, an `initial_input` string, and a `trigger_source` (`"Manual"` or `"Schedule"`). Movement loads fresh Labs/Agents/Links from SQLite, iterates steps sequentially through `StepExecutor`, renders `{{input}}`/`{{prev.output}}`/`{{step.N.output}}` templates, fires `HandoffPacketFired` between consecutive steps, and persists progress after each step. Output is a terminal `WorkflowRun` row, updated `Workflow.last_run_at`/`next_run_at`, and `WorkflowHandoff` chat messages in each participating agent's transcript.

## Why this shape

Advancing `next_run_at` in SQLite *before* spawning `execute_workflow` prevents the 5-second scheduler tick from double-firing long-running workflows, and reloading Labs/Agents/Links from `Store` at run start guarantees scheduled Night Shift runs pick up edits made since startup.

## Steps

1. Trigger arrives via `RuntimeCommand::TriggerWorkflow` or the 5-second scheduler loop (both in `spawn_runtime`, `src/runtime/manager.rs`). Each tick calls `claim_due_workflows` (`src/runtime/scheduler.rs`), which returns workflows with `wf.enabled && next_run_at <= now` after advancing and persisting their `next_run_at`, and schedules (without running) enabled workflows that have none.
2. `execute_workflow` creates a `WorkflowRun` with all `StepRun`s `Queued`, persists it, and emits `WorkflowRunUpdated` (`src/runtime/scheduler.rs`).
3. `execute_workflow` loads current `labs`, `agents`, and `lab_links` snapshots from `Store` (`src/runtime/scheduler.rs`).
4. For each step: renders prompt with `render_prompt_template` (`src/runtime/scheduler.rs`), marks step `Running`, persists, and emits `WorkflowRunUpdated`.
5. On step 2+, emits `HandoffPacketFired` (`src/runtime/scheduler.rs`) so `AgentLabApp` calls `WorldSim::fire_packet` (`src/app/events.rs`); emits `WorkflowTriggeredMessage` (`src/runtime/scheduler.rs`) so the prompt is logged in the agent's chat.
6. Builds `TurnRequest` (with `resolve_linked_dirs`, `permission_override`, `timeout_secs.max(15)`, `is_workflow: true`) and awaits `executor.execute_step(req)` (`StepExecutor`, `src/runtime/scheduler.rs`) — delegating to [run-agent-turn.md](run-agent-turn.md) via `TurnRunner`. For a Hermes step the limit starts only after the queue and the model load.
7. Records step `Succeeded`/`Failed` (aborting unless `continue_on_error`), persists `WorkflowRun`, marks steps never reached as `Cancelled`, sets the final run status, then reloads the workflow from SQLite and updates only `last_run_at`/`next_run_at`, so edits made mid-run survive and a workflow deleted mid-run is not recreated (`execute_workflow`, `src/runtime/scheduler.rs`).
8. When `AgentLabApp` receives a terminal `WorkflowRunUpdated`, it reloads `self.workflows` from `Store` so `last_run_at`/`next_run_at` reflect in the UI (`src/app/events.rs`).

## If you change this

- **Hits:** [workflow.md](../objects/runtime/workflow.md), [runtime-manager.md](../objects/runtime/runtime-manager.md), [lab-link-and-conduit.md](../objects/workspace/lab-link-and-conduit.md), [app-shell.md](../objects/ui/app-shell.md), [tests/workflow_engine.rs](../../tests/workflow_engine.rs)
- **Does not hit:** [stream-protocol.md](../objects/runtime/stream-protocol.md) stream parsers (step execution reuses `TurnRunner` unchanged)

## Surfaces

| Surface | Role |
|---|---|
| `scheduler.rs` (`src/runtime/scheduler.rs`) | orchestrates steps, templates, and run persistence |
| `manager.rs` (`src/runtime/manager.rs`) | 5s Night Shift ticker & `StepExecutor` implementation |
| `workflow_panel.rs` / `sidebar.rs` / `top_bar.rs` | edits, triggers, toggles Night Shift, displays run history |

## See

- Objects: [workflow.md](../objects/runtime/workflow.md), [runtime-manager.md](../objects/runtime/runtime-manager.md), [lab-link-and-conduit.md](../objects/workspace/lab-link-and-conduit.md)
- Source: [src/runtime/scheduler.rs](../../src/runtime/scheduler.rs), [src/runtime/manager.rs](../../src/runtime/manager.rs)
- Tests: [tests/workflow_engine.rs](../../tests/workflow_engine.rs)
