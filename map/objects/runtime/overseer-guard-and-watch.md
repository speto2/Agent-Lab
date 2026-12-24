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

- **Loop guard** (`src/overseer/guard.rs`): `DispatchGuard` holds `TaskOrigin { sender, depth }` per agent, a rolling 60 s send window per overseer, and configurable `max_depth` (default `DEFAULT_MAX_CHAIN_DEPTH` = 10, hand-written `Default`, clamped `1..=20` via `set_max_depth`).
  - A user turn is depth 0. Each dispatch is the sender's depth + 1.
  - A dispatch is rejected when the depth would exceed `guard.max_depth()` (default 10), or after `MAX_TASKS_PER_MINUTE` (10) tasks per overseer.
  - A task is never sent back to its sender, or to a busy, approval-waiting or terminal-open target.
  - The origin is taken on `TurnCompleted` / `TurnFailed` (`src/app/events.rs`).
  - `PermissionBlocked` keeps a copy (`note_blocked`). `approve_once` (`src/app/turns.rs`) resends with it, so the LO still hears about the finished task and the depth does not restart at 0. The agent's next `set_origin` clears the copy.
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

## Connected to

- **owns:** `DispatchGuard`, `TaskOrigin`, the auto-watch event queue
- **owned-by:** [app-shell.md](../ui/app-shell.md) (`dispatch_guard`, `auto_watch_default`)
- **joins:** [overseer.md](overseer.md) (`SendTask`, `ReportToOverseer`), [lab.md](../workspace/lab.md) (`Lab::effective_auto_watch`)
- **looks-like-but-is-not:** Auto-watch is not the workflow scheduler ([workflow.md](workflow.md)): it reacts to worker events, not to time.

## If you change this

- **Hits:** [overseer.md](overseer.md) (dispatch rejections), [app-shell.md](../ui/app-shell.md) (`note_watch_event`, `poll_auto_watch`), [theme-and-settings.md](../ui/theme-and-settings.md) (`max_chain_depth`), [tests/overseer.rs](../../../tests/overseer.rs)
- **Does not hit:** [provider-adapters.md](provider-adapters.md), [stream-protocol.md](stream-protocol.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::drain_runtime_events` | takes task origins and queues watch events |
| `AgentLabApp::update` | polls due batches each frame |

## See

- Source: [src/overseer/guard.rs](../../../src/overseer/guard.rs), [src/overseer/watch.rs](../../../src/overseer/watch.rs)
- Tests: [tests/overseer.rs](../../../tests/overseer.rs)
