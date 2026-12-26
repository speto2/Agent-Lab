---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-15
verified_ref: working-tree
description: Dispatch loop guard (depth and rate limits) and the auto-watch event batching that wakes a Lab Overseer
entity: src/overseer/guard.rs
---

# Overseer Guard and Auto-Watch

What limits and what wakes overseers: the loop guard on dispatched tasks (`src/overseer/guard.rs`) and auto-watch, which starts a Lab Overseer turn after worker events (`src/overseer/watch.rs`).

## Why this shape

Overseers can send tasks to agents whose results wake overseers, so without a depth and rate limit two agents could trigger each other forever. Auto-watch turns carry the depth of the event that caused them, so both paths stop at the same limit.

## Shape

- **Loop guard** (`src/overseer/guard.rs`): `DispatchGuard` holds `TaskOrigin { sender, depth }` per agent, a rolling 60 s send window per overseer, and configurable `max_depth` (default `DEFAULT_MAX_CHAIN_DEPTH` = 10, hand-written `Default`, clamped `1..=50` via `set_max_depth`).
  - A user turn is depth 0. Each dispatch is the sender's depth + 1.
  - A dispatch is rejected when the depth would exceed `guard.max_depth()` (default 10), or after `MAX_TASKS_PER_MINUTE` (10) tasks per overseer.
  - A task is never sent back to its sender, or to a busy, approval-waiting or terminal-open target.
  - The origin is taken on `TurnCompleted` / `TurnFailed` (`src/app/events.rs`).
  - `PermissionBlocked` keeps a copy (`note_blocked`). `approve_once` (`src/app/turns.rs`) resends with it, so the LO still hears about the finished task and the depth does not restart at 0. `forget_blocked` drops the copy when the request is closed, stopped or followed by another turn; `set_origin` clears it too.
- **Auto-watch** (`src/overseer/watch.rs`, app side `note_watch_event` `src/app/overseer.rs`, `poll_auto_watch` `src/app/overseer.rs`):
  - **Triggers.** An event is queued for a Lab's overseer in seven cases:
    - a worker's turn fails (`TurnFailed`, except `Turn cancelled by user`);
    - a worker's turn is blocked by a permission: one event per turn, sent when it happens (`AgentTurn::block_reported`), at the depth of the turn's origin or, once that is taken, of its blocked copy (`interrupted_origin`);
    - the user stops a worker (see **User stops**);
    - a worker is deleted while it runs or waits for approval (`report_worker_deleted`, called by `forget_agent`); the Environment Overseer is told too when it sent the task (`tell_env_overseer`);
    - a worker finishes a task that this Lab's LO sent (the origin sender on `TurnCompleted`), unless that turn was blocked;
    - a blocked task from this Lab's LO is closed without a rerun, or waits too long (see **Blocked tasks**);
    - a worker sends its LO a report (`WatchKind::WorkerReport`).
  - **Current turn.** `AgentLabApp::agent_turns` keeps one `AgentTurn` per agent (`src/app/turns.rs`): `id`, `running`, `block_reported`, `stopped_through` and `session_reset_through`.
    - `follow_turn` checks the `TurnId` of each event in `drain_runtime_events`. An older turn is ignored, except its token counts (`count_replaced_turn`). A higher id is adopted through `begin_turn`.
    - `begin_turn` also runs in `start_turn`. It settles what the last turn left open: a pending stop, a held task, its origin, its streaming message, reply offset and browser tools.
    - `running` is false during `agy` compaction, although the status is still `Thinking`.
  - **Blocked tasks.** When a blocked task's turn ends in a watched Lab, `hold_blocked_task` keeps its reply in `AgentLabApp::blocked_tasks` instead of queuing `TaskDone`. `approve_once` drops it, so only the approved run reports `TaskDone`. `close_blocked_task` queues `BlockedTaskClosed` when the request is dismissed, the agent is switched to Auto, the session is reset or another turn starts. `poll_auto_watch` queues `BlockedTaskWaiting` once after `UNAPPROVED_REMINDER` (10 minutes).
  - **User stops.** `stop_agent` (`src/app/overseer.rs`) is the one path for Stop on the PC and on a phone.
    - It sets `stopped_through` to a fresh `TurnId` and sends it with `CancelAgent`. A turn with an id up to that one counts as stopped (`AgentTurn::was_stopped`), so the mark never needs clearing.
    - The end of a stopped turn (`TurnFailed`, or a final `NeedsApproval`) queues `StoppedByUser` through `report_user_stop` instead of a failure or a held task. A turn that still completes reports its normal result.
    - An agent that waits for approval after its turn ended is reported at once and set to `Idle`.
    - When the Environment Overseer sent the task, it gets the same text in its chat and pending feedback, without a turn.
    - "New Session" goes through `reset_session` (`src/app/turns.rs`), which sends `ResetSession`: a running turn is stopped the same way, compaction is only cancelled, and `SessionBound` of any turn from before the click is ignored.
    - A turn that is replaced without a stop is still silent.
  - **Who is watched.** `should_watch` passes only workers in a Standard Lab with `Lab::effective_auto_watch` on that has an LO. The LO's own events never trigger.
  - **Batching.** Events for one Lab collect for `AUTO_WATCH_DEBOUNCE` (20 s) counted from the first event, so a steady stream cannot starve the LO. A batch keeps at most `MAX_EVENTS_PER_BATCH` (8) events, newest kept. `update()` polls each frame.
  - **When the batch is due:**
    - If the LO is busy, waits for approval or has a live terminal, the batch waits (`Readiness::Wait`).
    - If auto-watch was switched off or the LO is gone, the batch is dropped.
    - Otherwise one LO turn starts with `[Auto-watch] ...` (`compose_watch_prompt`). Its origin depth is `max(1, deepest event depth)`, so watch-driven dispatch chains still stop at `guard.max_depth()`.
  - **Cleanup.** Deleting a Lab clears its queued events. Deleting an agent clears its queued events, except `StoppedByUser` and `BlockedTaskClosed`, and drops its held blocked task.

## Connected to

- **owns:** `DispatchGuard`, `TaskOrigin`, the auto-watch event queue, held blocked tasks (`BlockedTask`)
- **owned-by:** [app-shell.md](../ui/app-shell.md) (`dispatch_guard`, `auto_watch_default`)
- **joins:** [overseer.md](overseer.md) (`SendTask`, `ReportToOverseer`), [lab.md](../workspace/lab.md) (`Lab::effective_auto_watch`)
- **looks-like-but-is-not:** Auto-watch is not the workflow scheduler ([workflow.md](workflow.md)): it reacts to worker events, not to time.

## If you change this

- **Hits:** [overseer.md](overseer.md) (dispatch rejections), `src/app/events.rs` (`settle_turn_status`), `src/app/turns.rs` (`approve_once`, `dismiss_approval`, `begin_turn`), [app-shell.md](../ui/app-shell.md) (`note_watch_event`, `poll_auto_watch`), [theme-and-settings.md](../ui/theme-and-settings.md) (`max_chain_depth`), [tests/overseer.rs](../../../tests/overseer.rs)
- **Does not hit:** [provider-adapters.md](provider-adapters.md), [stream-protocol.md](stream-protocol.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::drain_runtime_events` | takes task origins and queues watch events |
| `AgentLabApp::update` | polls due batches each frame |

## See

- Source: [src/overseer/guard.rs](../../../src/overseer/guard.rs), [src/overseer/watch.rs](../../../src/overseer/watch.rs)
- Tests: [tests/overseer.rs](../../../tests/overseer.rs)
