# ADR 0010: Per-Task Session Choice and Failed-Turn Activity

- **Status:** Accepted
- **Date:** 2026-12-25
- **Area:** `src/model/agent.rs`, `src/model/stats.rs`, `src/runtime/protocol.rs`, `src/runtime/manager.rs`, `src/overseer/actions.rs`, `src/overseer/executor.rs`, `src/overseer/snapshot.rs`, `src/app/turns.rs`, `src/app/overseer.rs`, `src/app/events.rs`

## Context

1. Before this change, `SendTask` had no way to tell Agent Lab whether a worker should keep its conversation or start fresh. Only the global idle-reset rule decided.
2. In measured database history (37 overseer tasks across 2026-12-20 to 2026-12-26), most tasks that kept a session were genuine follow-ups (13 of 18), while 2 follow-up tasks lost their session by mistake because the previous turn had timed out and failed turns did not update `AgentUsageStats.last_active`.
3. Overseers could not see each worker's session size or idle time in their snapshot.

## Decision

1. **Optional `session` field defaults to today's idle rule.** `TaskSession` (`"fresh"` | `"continue"`) is carried as `Option<TaskSession>` on `SendTask`, `Effect::Dispatch`, and `TurnRequest.task_session`. Leaving the field out (`None`) preserves the existing idle-reset rule so follow-ups are not broken when an overseer omits it, and user prompts, workflow steps, and auto-watch turns stay unchanged.
2. **Runtime owns the reset.** `TurnRunner::run_alone` (`apply_session_policy`) handles `Some(TaskSession::Fresh)` by clearing `req.agent.session_id` and the stored session and emitting `RuntimeEvent::SessionReset { reason: SessionResetReason::NewTask }` when a session existed; `Some(TaskSession::Continue)` skips the idle check; `None` runs the idle check and emits `SessionResetReason::Idle { secs }`. The app does not call `AgentLabApp::reset_session`, because that also marks earlier turns as stopped by the user and clears pending approvals, whereas `run_alone` already holds the agent's CLI slot so no older turn is running.
3. **Fresh sessions are for workers only.** The executor rejects `SendTask` with `"session": "fresh"` when targeting a Lab Overseer (whether by Lab name or agent id), so a Lab Overseer never forgets in-progress coordination work. `"continue"` is allowed for both workers and Lab Overseers; `"continue"` on an agent with no stored session still dispatches and reports `(it had no session, so it starts fresh)`.
4. **Failed turns count as activity only after the CLI starts.** `AgentUsageStats::touch` updates only `last_active` without changing token totals or turn counts. `run_cli_turn` flips a `cli_started` flag only after `cmd.spawn()` succeeds (never on browser preflight, spawn, terminal-open, or queued-cancel failures). `TurnRunner::run_alone` calls `touch_usage_stats` only when `cli_started` is true, and skips saving (with a warning) if loading existing stats fails so totals are never overwritten with zeros. `RuntimeEvent::TurnFailed` carries `cli_started: bool` so `AgentLabApp` mirrors `touch_usage` in memory under the exact same condition.
5. **At most one `SendTask` per target agent per reply.** `process_reply` tracks already-dispatched target ids within one reply and rejects any second `SendTask` to the same agent with a clear feedback reason. Without this, sending `"fresh"` then `"continue"` to the same worker in one reply would let the second turn replace the first before the runtime cleared the old session, causing the second turn to resume the old session and leaving app memory and SQLite out of sync.
6. **No automatic handoff summary.** A fresh worker receives its normal `effective_system_prompt`, CLI-loaded rules/memory, any `pending_feedback`, and the overseer's task prompt. Worker lines in `[Agent Lab snapshot]` show `session=<size> idle=<time>` or `session=none`, and the knowledge packs instruct overseers when to pick `"fresh"` vs `"continue"` and what context a `"fresh"` prompt must include.

## Consequences

- `fresh` tasks never resume the old conversation on either `claude` (no `--resume`) or `agy` (no `--conversation`, with `[System Persona & Instructions]` injected). The chat transcript is preserved and gets a `New task: started a fresh session` system note.
- `continue` tasks resume the stored session even past the idle limit.
- After any failed or timed-out CLI turn (including workflow steps), the idle clock restarts so immediate follow-ups do not lose their session.
- No database migration or new user setting is required.
