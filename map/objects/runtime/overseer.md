---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Environment Overseer and Lab Overseers - agentlab-actions protocol, executor, scopes, app-side effects, action log and approval
entity: src/overseer/mod.rs
---

# Overseer

Agents of kind `EnvOverseer` (one, in the Command Lab) and `LabOverseer` (at most one per Standard Lab) steer Agent Lab by ending their final reply with fenced ```` ```agentlab-actions ```` JSON blocks. The app parses, validates and applies these blocks on `TurnCompleted` (`src/overseer/`).

## Why this shape

The CLIs (`claude -p`, `agy`) have no IPC back into the app. Their final text is the only channel the app already receives. So actions ride in that text, and the UI thread applies them in `drain_runtime_events`, which keeps the single-owner rule. The executor is a plain function over an `OverseerWorld` view, so validation and application are tested without a window or a CLI (`tests/overseer.rs`). All loop-guard state (task origin, depth, rate) lives in the app, while `SendTask.session` flows into `TurnRequest.task_session` so the runtime owns session resets ([ADR 0010](../../../docs/adr/0010-task-session-choice.md)).

## Shape

- Sibling cards: [overseer-knowledge-and-memory.md](overseer-knowledge-and-memory.md) (what an overseer is told), [overseer-guard-and-watch.md](overseer-guard-and-watch.md) (what limits and wakes it).
- **Protocol** (`src/overseer/actions.rs`):
  - `OverseerAction` is a `#[serde(tag = "action")]` enum with `CreateLab`, `EditLab`, `DeleteLab`, `CreateAgent`, `EditAgent`, `DeleteAgent`, `LinkLabs`, `UnlinkLabs`, `SendTask`, `CreateWorkflow`, `TriggerWorkflow`, `SetScheduler`, `SetTheme`, `SetAutoWatch`, `Remember`, `ForgetMemory`, `ReplaceMemory`, and `ReportToOverseer`.
  - `parse_actions` reads every block, whether it holds one object or an array. Bad JSON, unknown actions, missing fields and unclosed fences become error strings. It skips other fences and never panics.
  - `final_reply` slices the text after the byte offset where the last tool call started. The app records that offset in `reply_offsets` on `ToolStarted` (`src/app/events.rs`), so blocks quoted earlier in a turn never run.
- **Executor** (`src/overseer/executor.rs`): `process_reply` parses replies of any known agent; unknown agents are ignored. `execute_action` checks scope, then resolves names, then validates, then checks for destructive actions, then applies them.
  - **Scope:**
    - The EO can do everything except change the Command Lab or itself, and it cannot use `ReportToOverseer`.
    - A Lab Overseer is limited to `SendTask` and `EditAgent` on its own Lab's workers (`EditAgent` without `permission_mode` or `profile`), `CreateWorkflow` scoped to its own Lab (omitting `lab` defaults to its own Lab; every step must be one of its own workers; capped at 20 workflows/Lab, >= 15 min interval or >= 15 min gap between every time-of-day run across parsed seconds/minutes/hours including midnight wrap regardless of day/month/year filters, enabled crons must have a future run time, subject to `DispatchGuard` depth & rate limit, and persists `Workflow.origin_depth` so scheduled runs start from the creator's depth), `TriggerWorkflow` for a workflow of its own Lab whose steps are all its own workers (re-checked at trigger time and subject to `DispatchGuard` chain depth and rate limit, propagating `origin_depth` through `WorkflowTriggeredMessage`), plus `Remember`, `ForgetMemory`, `ReplaceMemory`, and `ReportToOverseer`. `SetScheduler` stays EO-only.
    - `Remember` is policy-gated (`check_remember`) and limited to `MAX_REMEMBER_PER_REPLY` (2) per reply. `ForgetMemory` and `ReplaceMemory` apply immediately for EO and LO on their own unlocked notes only, re-reading the row directly from `Store` so a fresh user lock always wins. Memory is keyed **per agent** (a re-created LO starts empty).
    - A worker may only use `ReportToOverseer`. It goes to the LO of the worker's own Lab (rejected with "your Lab has no Lab Overseer" if there is none); an LO's report goes to the EO. Summaries are capped at `MAX_REPORT_CHARS` (2000). `Effect::Report` carries the sender's turn `depth` from the guard.
  - **Name resolution:** an id is tried first, then the exact name, then a case-insensitive name. Unknown and ambiguous names are rejected with the name in the message. A `SendTask` target can be an agent, or a Lab, which means that Lab's LO.
  - **Task sessions:** `SendTask` accepts an optional `session: Option<TaskSession>` (`"fresh"` or `"continue"`). `"fresh"` is rejected for a Lab Overseer target (workers only), and at most one `SendTask` per target agent is accepted per reply. `Effect::Dispatch` carries `session`, and feedback notes `(fresh session)`, `(continues its session)`, or `(it had no session, so it starts fresh)` ([ADR 0010](../../../docs/adr/0010-task-session-choice.md)).
  - **Capability profiles:** `profile` on `CreateAgent` / `EditAgent` is resolved by `parse_profile` against `OverseerWorld::profiles` (id, exact name, then case-insensitive name; `""` = Full) for both `claude` and `agy` agents. It is rejected for an unknown name (the message lists the valid ones) ([ADR 0009](../../../docs/adr/0009-capability-profiles.md)).
  - **Hermes workers:** the Environment Overseer can use `hermes` in `CreateAgent` / `EditAgent`. `switch_provider` applies the defaults of the new provider (qwen4, Low, Bypass), then the named fields count, so leaving out the mode means Bypass and waits for approval. `check_hermes_limits` refuses Plan, Sandbox, a capability profile and a Hermes overseer (also as `lo_provider`). A Lab Overseer cannot switch a worker to or from Hermes, because that changes its permission mode.
  - **Destructive actions** become `ActionOutcome::Pending` and only apply with `approved = true`. They are `DeleteLab`, `DeleteAgent`, `UnlinkLabs`, and any create or edit that switches to `bypass`. An edit that moves an agent to or from Hermes and ends in `bypass` also waits, even if the agent had `bypass` before.
  - **Store first, then memory.** `EditAgent` uses `merge_saved_agent(existing, updated, Some(existing), ..)`. `CreateWorkflow` reuses `workflow_panel::prepare_for_save`. `CreateLab` also creates the Lab's LO.
  - `Effect` lists the work only the app can do: `Dispatch`, `Packet`, `Report`, `TriggerWorkflow`, `SchedulerChanged`, `ThemeChanged`, `LabCreated` / `LabRemoved`, `AgentCreated` / `AgentEdited` / `AgentRemoved`, and `MemoryChanged(agent_id)`.
- **App side** (`src/app/overseer.rs`, `src/app/events.rs`, `src/app/turns.rs`):
  - `handle_overseer_reply` runs `process_reply` for every non-workflow `TurnCompleted` (overseers and workers), posts one `System` summary message (`Overseer actions:` or, for workers, `Agent Lab actions:`), appends the feedback lines to `pending_feedback` (prepended to the next turn), logs the entries, and calls `apply_overseer_effects`.
  - A `Dispatch` becomes `start_task_turn` with the prompt `[Task from <overseer>]`, the origin, and `session` (`TurnRequest.task_session`).
  - A `Report` posts to the receiver's transcript and feedback. It does **not** start an EO turn. A report to an LO also calls `note_watch_event(.., WatchKind::WorkerReport(summary), depth)`, so an LO with auto-watch on wakes for it.
  - Workers also read their `pending_feedback` (e.g. a rejected report) as an `[Agent Lab feedback]` prefix on their next chat turn.
  - `SetTheme` sets `theme_dirty` and `theme_reapply`, which `update()` applies with `ctx`.
  - `forget_agent` clears the guard, feedback, offsets and log entries of a deleted agent.
- **Action log** (`src/overseer/log.rs`): `ActionLogEntry` (with `ActionStatus` and `LogTarget`) lives in memory only (`push_entries` keeps pending entries and caps the log at 300). Pending items do not survive a restart.
- **Approval** (`AgentLabApp::resolve_pending_action`, `src/app/overseer.rs`): **Approve** calls `execute_action(.., approved = true)`, which re-resolves the action, so a target deleted meanwhile is rejected and never applied. **Reject** marks the entry rejected. Both post a `System` line and feed it back to the overseer's next turn. The pending count shows on the top bar (`N to approve`) and on the Command Lab header pill (`CanvasTelemetry::pending_approvals`). The global auto-watch default is toggled in the Command Lab's Lab dialog, and per-Lab overrides in each Standard Lab's dialog.

## Connected to

- **owns:** `src/overseer/actions.rs`, `executor.rs`, `log.rs`
- **owned-by:** `AgentLabApp` (fields `pending_feedback`, `reply_offsets`, `action_log`)
- **joins:** [agent.md](../agents/agent.md) (`AgentKind`), [lab.md](../workspace/lab.md) (`LabKind`, Command Lab), [sqlite-store.md](sqlite-store.md) (`ensure_overseers`, protected deletes), [app-shell.md](../ui/app-shell.md) (event drain), [workflow.md](workflow.md) (`CreateWorkflow`/`TriggerWorkflow`)
- **looks-like-but-is-not:** not an MCP server or tool. Overseers have no tools beyond their CLI's own; action blocks are plain text that the app interprets after the turn.

## If you change this

- **Hits:**
  - [app-shell.md](../ui/app-shell.md): a new `Effect` needs an arm in `apply_overseer_effects`.
  - [agent-window.md](../ui/agent-window.md): the Actions tab.
  - `src/overseer/knowledge/actions.md`: keep the schema and examples in step with `OverseerAction`.
  - [stream-protocol.md](stream-protocol.md): `TurnRequest.task_session` and `SessionResetReason`.
  - [tests/overseer.rs](../../../tests/overseer.rs).
- **Does not hit:** [provider-adapters.md](provider-adapters.md) (no adapter change; injection is app-side)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::drain_runtime_events` | runs the executor on `TurnCompleted` of an overseer (not for workflow turns) |
| SQLite `labs`/`agents`/`lab_links`/`workflows`/`app_settings`/`agent_memories` | written by applied actions and the Memory tab, through the same `Store` calls |

## See

- Source: [src/overseer/mod.rs](../../../src/overseer/mod.rs), [src/overseer/actions.rs](../../../src/overseer/actions.rs), [src/overseer/executor.rs](../../../src/overseer/executor.rs), [src/overseer/log.rs](../../../src/overseer/log.rs)
- Tests: [tests/overseer.rs](../../../tests/overseer.rs)
