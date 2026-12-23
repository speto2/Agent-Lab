---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-15
verified_ref: working-tree
description: Environment Overseer and Lab Overseers - knowledge pack, snapshots, agentlab-actions protocol, executor, loop guard, action log and auto-watch
entity: src/overseer/mod.rs
---

# Overseer

Agents of kind `EnvOverseer` (one, in the Command Lab) and `LabOverseer` (at most one per Standard Lab) steer Agent Lab by ending their final reply with fenced ```` ```agentlab-actions ```` JSON blocks. The app parses, validates and applies these blocks on `TurnCompleted` (`src/overseer/`).

## Why this shape

The CLIs (`claude -p`, `agy`) have no IPC back into the app. Their final text is the only channel the app already receives. So actions ride in that text, and the UI thread applies them in `drain_runtime_events`, which keeps the single-owner rule. The executor is a plain function over an `OverseerWorld` view, so validation and application are tested without a window or a CLI (`tests/overseer.rs`). All loop-guard state (task origin, depth, rate) lives in the app, so `TurnRequest` / `RuntimeEvent` needed no new fields.

## Shape

- **Knowledge pack** (`src/overseer/knowledge.rs`):
  - `ENV_OVERSEER_PACK`, `LAB_OVERSEER_PACK`, `ACTIONS_SCHEMA` and `WORKER_PACK` are embedded with `include_str!` from `src/overseer/knowledge/*.md` (`:16-20`).
  - `write_command_lab_files` regenerates `CLAUDE.md` and `.claude/skills/agent-lab/SKILL.md` in the Command Lab folder on every start. Legacy `memory.md` and `lab_memory/` are no longer created (their constants remain for one-time import into SQLite).
  - `effective_system_prompt(agent, custom_presets, worker, memories)` builds the per-turn system prompt (pack + Role/Personality + custom instructions); `active_behavior_reminder(agent, custom_presets)` returns the compact Role/Personality block for resumed `agy` turns:
    - Lab Overseers and an `agy` EO get pack + Role/Personality + custom instructions.
    - A `claude` EO gets Role/Personality + custom instructions; it reads the pack from its cwd files.
    - Workers get Role/Personality + custom instructions, then `worker_pack(WorkerContext)` when `worker` is `Some`, then `## Notes from the user (keep in mind)` from `memories` (capped at `WORKER_NOTES_MAX_BYTES` = 2 KB, newest kept). `WorkerContext::for_agent(agent, labs, agents)` builds it; only headless chat turns (`start_turn`) pass it. Workflow steps and `start_terminal` pass `None`, because the app does not parse those replies; workflow steps load `memories` from `Store`.
    - `worker_reminder(ctx)` is a one-line version that `start_turn` prepends as `[Agent Lab]` to resumed `agy` worker turns (agy sees the system prompt only on a conversation's first turn).
  - `compose_overseer_prompt` prefixes `[Agent Lab feedback]` (if any) and `[Agent Lab snapshot]` to `[Request]`.
- **Memory policy** (`src/overseer/memory.rs`): pure functions for `normalize_note` (collapse whitespace, strip leading `YYYY-MM-DD` date prefixes), `is_duplicate`, `check_remember`, `check_replace`, `render_for_snapshot`, and `format_worker_notes`. Limits: `MAX_NOTE_CHARS` = 300 (`MAX_USER_NOTE_CHARS` = 2000 for user edits), `SOFT_NOTES` = 15, `HARD_NOTES` = 25, `UNLOCKED_BUDGET_BYTES` = 2560, `LOCKED_WARN_BYTES` = 1536, `MEMORY_TTL_DAYS` = 45, `MAX_REMEMBER_PER_REPLY` = 2, `SNAPSHOT_MEMORY_MAX_BYTES` = 4096, `WORKER_NOTES_MAX_BYTES` = 2048. Caps count unlocked notes only; locked notes belong to the user and are immune to overseer edits/deletes and TTL expiry.
- **Snapshots** (`src/overseer/snapshot.rs`):
  - `build_env_snapshot` emits the structured Memory section first (so `cap_snapshot` never truncates it in large environments), then every Lab, agent (kind, provider, permission, status, last message), link, workflow, scheduler, theme, and auto-watch default.
  - `build_lab_snapshot` covers one Lab header, then the structured Memory section, then that Lab's agents.
  - Both show `Memory u/25 notes, x/2.5 KB, auto-removal after 45 days` (or `auto-removal off`), plus `MAINTENANCE REQUIRED` when at or above `SOFT_NOTES` or 80% of the byte budget. Both are capped at `SNAPSHOT_MAX_BYTES` (8 KB) on a char boundary and end with `TRUNCATION_MARKER` when cut.
- **Protocol** (`src/overseer/actions.rs`):
  - `OverseerAction` is a `#[serde(tag = "action")]` enum with `CreateLab`, `EditLab`, `DeleteLab`, `CreateAgent`, `EditAgent`, `DeleteAgent`, `LinkLabs`, `UnlinkLabs`, `SendTask`, `CreateWorkflow`, `TriggerWorkflow`, `SetScheduler`, `SetTheme`, `SetAutoWatch`, `Remember`, `ForgetMemory`, `ReplaceMemory`, and `ReportToOverseer`.
  - `parse_actions` (`:206`) reads every block, whether it holds one object or an array. Bad JSON, unknown actions, missing fields and unclosed fences become error strings. It skips other fences and never panics.
  - `final_reply` (`:194`) slices the text after the byte offset where the last tool call started. The app records that offset in `reply_offsets` on `ToolStarted` (`src/app/events.rs`), so blocks quoted earlier in a turn never run.
- **Executor** (`src/overseer/executor.rs`): `process_reply` parses replies of any known agent; unknown agents are ignored. `execute_action` (`:155`) checks scope, then resolves names, then validates, then checks for destructive actions, then applies them.
  - **Scope:**
    - The EO can do everything except change the Command Lab or itself, and it cannot use `ReportToOverseer`.
    - A Lab Overseer is limited to `SendTask` and `EditAgent` on its own Lab's workers (`EditAgent` without `permission_mode`), plus `Remember`, `ForgetMemory`, `ReplaceMemory`, and `ReportToOverseer`.
    - `Remember` is policy-gated (`check_remember`) and limited to `MAX_REMEMBER_PER_REPLY` (2) per reply. `ForgetMemory` and `ReplaceMemory` apply immediately for EO and LO on their own unlocked notes only, re-reading the row directly from `Store` so a fresh user lock always wins. Memory is keyed **per agent** (a re-created LO starts empty).
    - A worker may only use `ReportToOverseer`. It goes to the LO of the worker's own Lab (rejected with "your Lab has no Lab Overseer" if there is none); an LO's report goes to the EO. Summaries are capped at `MAX_REPORT_CHARS` (2000). `Effect::Report` carries the sender's turn `depth` from the guard.
  - **Name resolution:** an id is tried first, then the exact name, then a case-insensitive name. Unknown and ambiguous names are rejected with the name in the message. A `SendTask` target can be an agent, or a Lab, which means that Lab's LO.
  - **Destructive actions** become `ActionOutcome::Pending` and only apply with `approved = true`. They are `DeleteLab`, `DeleteAgent`, `UnlinkLabs`, and any create or edit that switches to `bypass`.
  - **Store first, then memory.** `EditAgent` uses `merge_saved_agent(existing, updated, Some(existing), ..)`. `CreateWorkflow` reuses `workflow_panel::prepare_for_save`. `CreateLab` also creates the Lab's LO.
  - `Effect` lists the work only the app can do: `Dispatch`, `Packet`, `Report`, `TriggerWorkflow`, `SchedulerChanged`, `ThemeChanged`, `LabCreated` / `LabRemoved`, `AgentCreated` / `AgentEdited` / `AgentRemoved`, and `MemoryChanged(agent_id)`.
- **Loop guard** (`src/overseer/guard.rs`): `DispatchGuard` holds `TaskOrigin { sender, depth }` per agent, a rolling 60 s send window per overseer, and configurable `max_depth` (default `DEFAULT_MAX_CHAIN_DEPTH` = 10, hand-written `Default`, clamped `1..=20` via `set_max_depth`).
  - A user turn is depth 0. Each dispatch is the sender's depth + 1.
  - A dispatch is rejected when the depth would exceed `guard.max_depth()` (default 10), or after `MAX_TASKS_PER_MINUTE` (10) tasks per overseer.
  - A task is never sent back to its sender, or to a busy, approval-waiting or terminal-open target.
  - The origin is taken on `TurnCompleted` / `TurnFailed` (`src/app/events.rs`).
- **App side** (`src/app/overseer.rs`, `src/app/events.rs`, `src/app/turns.rs`):
  - `handle_overseer_reply` runs `process_reply` for every non-workflow `TurnCompleted` (overseers and workers), posts one `System` summary message (`Overseer actions:` or, for workers, `Agent Lab actions:`), appends the feedback lines to `pending_feedback` (prepended to the next turn), logs the entries, and calls `apply_overseer_effects`.
  - A `Dispatch` becomes `start_turn` with the prompt `[Task from <overseer>]` and the origin set.
  - A `Report` posts to the receiver's transcript and feedback. It does **not** start an EO turn. A report to an LO also calls `note_watch_event(.., WatchKind::WorkerReport(summary), depth)`, so an LO with auto-watch on wakes for it.
  - Workers also read their `pending_feedback` (e.g. a rejected report) as an `[Agent Lab feedback]` prefix on their next chat turn.
  - `SetTheme` sets `theme_dirty` and `theme_reapply`, which `update()` applies with `ctx`.
  - `forget_agent` clears the guard, feedback, offsets and log entries of a deleted agent.
- **Action log** (`src/overseer/log.rs`): `ActionLogEntry` (`:40`, with `ActionStatus` and `LogTarget`) lives in memory only (`push_entries` keeps pending entries and caps the log at 300). Pending items do not survive a restart.
- **Approval** (`AgentLabApp::resolve_pending_action`, `src/app/overseer.rs`): **Approve** calls `execute_action(.., approved = true)`, which re-resolves the action, so a target deleted meanwhile is rejected and never applied. **Reject** marks the entry rejected. Both post a `System` line and feed it back to the overseer's next turn. The pending count shows on the top bar (`N to approve`) and on the Command Lab header pill (`CanvasTelemetry::pending_approvals`). The global auto-watch default is toggled in the Command Lab's Lab dialog, and per-Lab overrides in each Standard Lab's dialog.
- **Auto-watch** (`src/overseer/watch.rs`, app side `note_watch_event` `src/app/overseer.rs`, `poll_auto_watch` `src/app/overseer.rs`):
  - **Triggers.** An event is queued for a Lab's overseer in four cases:
    - a worker's turn fails (`TurnFailed`, except `Turn cancelled by user`);
    - a worker starts waiting for approval (the first move into `NeedsApproval`, not repeats);
    - a worker finishes a task that this Lab's LO sent (the origin sender on `TurnCompleted`);
    - a worker sends its LO a report (`WatchKind::WorkerReport`).
  - **Who is watched.** `should_watch` passes only workers in a Standard Lab with `Lab::effective_auto_watch` on that has an LO. The LO's own events never trigger.
  - **Batching.** Events for one Lab collect for `AUTO_WATCH_DEBOUNCE` (20 s) counted from the first event, so a steady stream cannot starve the LO. A batch keeps at most `MAX_EVENTS_PER_BATCH` (8) events, newest kept. `update()` polls each frame.
  - **When the batch is due:**
    - If the LO is busy, waits for approval or has a live terminal, the batch waits (`Readiness::Wait`).
    - If auto-watch was switched off or the LO is gone, the batch is dropped.
    - Otherwise one LO turn starts with `[Auto-watch] ...` (`compose_watch_prompt`). Its origin depth is `max(1, deepest event depth)`, so watch-driven dispatch chains still stop at `guard.max_depth()`.
  - **Cleanup.** Deleting a Lab or an agent clears its queued events.

## Connected

- **owns:** `src/overseer/*`, the Command Lab folder files (`CLAUDE.md`, `SKILL.md`)
- **owned-by:** `AgentLabApp` (fields `pending_feedback`, `dispatch_guard`, `reply_offsets`, `action_log`, `agent_memories`, `last_memory_prune`, `auto_watch_default`)
- **joins:** [agent.md](../agents/agent.md) (`AgentKind`), [lab.md](../workspace/lab.md) (`LabKind`, Command Lab), [sqlite-store.md](sqlite-store.md) (`ensure_overseers`, protected deletes), [app-shell.md](../ui/app-shell.md) (event drain), [workflow.md](workflow.md) (`CreateWorkflow`/`TriggerWorkflow`)
- **looks-like-but-is-not:** not an MCP server or tool. Overseers have no tools beyond their CLI's own; action blocks are plain text that the app interprets after the turn.

## If you change this

- **Hits:**
  - [app-shell.md](../ui/app-shell.md): a new `Effect` needs an arm in `apply_overseer_effects`.
  - [panels-and-windows.md](../ui/panels-and-windows.md): the Actions tab.
  - `src/overseer/knowledge/actions.md`: keep the schema and examples in step with `OverseerAction`.
  - [tests/overseer.rs](../../../tests/overseer.rs).
- **Does not hit:** [provider-adapters.md](provider-adapters.md) (no adapter change; injection is app-side), [stream-protocol.md](stream-protocol.md) (`TurnRequest`/`RuntimeEvent` unchanged)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::drain_runtime_events` | runs the executor on `TurnCompleted` of an overseer (not for workflow turns) |
| Command Lab folder (`data_local_dir()/overseer`) | generated pack files (rewritten every start); legacy `memory.md` / `lab_memory/*.md` renamed to `*.migrated` after one-time import |
| SQLite `labs`/`agents`/`lab_links`/`workflows`/`app_settings`/`agent_memories` | written by applied actions and the Memory tab, through the same `Store` calls |

## See

- Source: [src/overseer/mod.rs](../../../src/overseer/mod.rs), [src/overseer/actions.rs](../../../src/overseer/actions.rs), [src/overseer/executor.rs](../../../src/overseer/executor.rs), [src/overseer/guard.rs](../../../src/overseer/guard.rs), [src/overseer/knowledge.rs](../../../src/overseer/knowledge.rs), [src/overseer/memory.rs](../../../src/overseer/memory.rs), [src/overseer/snapshot.rs](../../../src/overseer/snapshot.rs), [src/overseer/log.rs](../../../src/overseer/log.rs), [src/overseer/watch.rs](../../../src/overseer/watch.rs)
- Tests: [tests/overseer.rs](../../../tests/overseer.rs)
