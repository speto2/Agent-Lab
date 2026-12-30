---
type: process
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: User or workflow prompt -> CLI subprocess -> stream-json events -> avatar motion, chat transcript, and SQLite stats
consumes: [../objects/agents/agent.md, ../objects/workspace/lab.md, ../objects/workspace/lab-link-and-conduit.md]
produces: [../objects/agents/chat-and-activity.md, ../objects/agents/usage-and-quotas.md, ../objects/runtime/sqlite-store.md]
---

# run-agent-turn

Executes one conversational or workflow prompt against a local `agy`, `claude` or `hermes` CLI subprocess, streaming live tool activity to the 2D canvas and persisting the transcript, session handle, and token usage.

## Input -> Movement -> Output

Input is a user prompt from an open agent window (or a rendered workflow step prompt) paired with `AgentConfig`, `Lab`, and resolved `linked_dirs`. Movement spawns `agy` or `claude` in `lab.root_path`, parses NDJSON `stream-json` lines into `RuntimeEvent`s, drives live agent-to-station usage edges, and wakes the UI frame loop. Output is a persisted `ChatMessage`, updated `AgentConfig.session_id`, incremented `AgentUsageStats`, and a post-turn subscription quota refresh.

## Why this shape

Cancelling any prior run for the same `agent_id` and waiting for its process prevents two CLIs from writing the same session, while forwarding events over an unbounded channel with `egui::Context::request_repaint()` keeps the desktop UI responsive at 60 FPS without polling subprocesses on the UI thread.

## Steps

1. UI submits `AgentWindowAction::SendPrompt`; `AgentLabApp::send_prompt_to_agent` persists the user `ChatMessage`, resolves `linked_dirs` via `resolve_linked_dirs`, and sends `RuntimeCommand::SendPrompt(TurnRequest)` (`src/app/turns.rs`, `task_session: None`). Overseer `Effect::Dispatch` calls `start_task_turn` instead, forwarding `session` into `TurnRequest.task_session`. Allowing a blocked turn once goes through `approve_once` instead: same path, `PermissionMode::Auto`, `task_session: None`, and the blocked turn's `TaskOrigin`. The reply of a blocked overseer task is held until then ([overseer-guard-and-watch.md](../objects/runtime/overseer-guard-and-watch.md)).
1b. Before sending, `send_prompt_to_agent` replaces the per-turn copy of `agent.system_prompt` with `overseer::knowledge::effective_system_prompt` (knowledge pack + user persona for Lab Overseers and an `agy` Environment Overseer; persona only for a `claude` EO, which loads `CLAUDE.md`/`SKILL.md` from the Command Lab folder; persona + worker pack naming the Lab and its LO for workers) (`src/app/turns.rs`). Workers get pending feedback as an `[Agent Lab feedback]` prefix, and resumed `agy` workers a one-line `[Agent Lab]` report reminder. For overseers the prompt becomes `[Agent Lab feedback]` + `[Agent Lab snapshot]` (`AgentLabApp::overseer_snapshot`, `src/app/turns.rs`) + `[Request]`; the stored user `ChatMessage` keeps the raw prompt. `start_terminal` applies the same system prompt without the worker pack (`src/app/turns.rs`). Workflow steps (`scheduler.rs`) do not: overseers are not offered as workflow step agents. Exception: `sends_prompt_unchanged` (`src/app.rs`) — a Claude or `agy` agent's slash command (`/skill args` as first word) goes out with no feedback/snapshot header (and sets `TurnRequest.raw_prompt = true` so `build_agy_args` also skips `[System Persona & Instructions]` / `[Active Role & Personality]` / `[Agent Lab]`), because both `claude -p` and `agy -p` only expand a command at the start of the prompt; pending feedback waits for the next normal turn. A CLI-sourced catalog (`from_cli`) is the known list; with a folder scan alone, the name must be in the scan or in `slash::builtin_slash_commands` for the provider (so `/etc is broken` stays plain text); with nothing discovered, any command-shaped name counts. When an `agy` raw slash command opens a fresh session, `agy_persona_step` marks the persona as owed (`agy_persona_pending`, persisted via `Store::set_agy_persona_pending` in `app_settings` so it survives a restart); the next normal turn sets `TurnRequest.force_system_prompt` and clears it. Clearing the chat, changing Lab/provider, or deleting the agent also clears it.
1c. `start_turn`, `start_terminal` and the workflow scheduler set `TurnRequest.capability_limits` from the agent's capability profile (`CapabilityState::limits_for`, `src/model/capability.rs`). A resumed Claude session may still hold what it loaded before a profile change, so the Config tab offers a fresh session.
2. `spawn_runtime` dispatches `TurnRunner::run_turn` on a Tokio task (`src/runtime/manager.rs`).
3. `TurnRunner::run_turn` registers the turn's `TurnId` in `TurnSlots` (`src/runtime/turn_slots.rs`), which cancels any active turn of `agent_id`, and emits `AgentStatus::Thinking`. It waits until the old CLI has exited, and fails if a terminal is open or if `Provider::run_blocker()` gives a reason (unsupported providers). Then `apply_session_policy` checks `req.task_session`: `Some(Fresh)` clears `session_id` in memory and DB and emits `SessionReset { reason: NewTask }` if a session existed; `Some(Continue)` skips the idle check; `None` checks `session_is_stale` (skipped when `raw_prompt`, when it replaces a running turn, or without a session) and emits `SessionReset { reason: Idle { secs } }` when stale. It spawns an event forwarder that persists `SessionBound` immediately and calls `request_repaint()` (`src/runtime/manager.rs`).
3b. A Hermes turn goes through `start_hermes_turn` (`src/runtime/manager/hermes_sessions.rs`) around `apply_session_policy`: it refuses Plan, Sandbox and a missing provider name before any session is touched, starts a fresh session (`SessionReset { reason: SettingsChanged }`) when a launch option changed, and runs a one-turn permission change that changes `--yolo` in a separate session that is not saved.
3c. Between the refusals and the session handling of 3b, a Hermes turn waits in the queue for the one model slot (`Waiting`) and checks the model server (`Loading`), see [runtime-manager.md](../objects/runtime/runtime-manager.md). Neither counts toward `timeout_secs`.
4. Dispatches by `Provider` to `run_agy_turn` (`src/runtime/agy.rs`), `run_claude_turn` (`src/runtime/claude.rs`) or `run_hermes_turn` (`src/runtime/hermes.rs`), which share the stream loop `run_cli_turn` (`src/runtime/turn.rs`), spawning the CLI inside `lab.root_path` with arguments from `build_agy_args` / `build_claude_args` (`--add-dir` from `TurnRequest::extra_dirs_dedup()`). For Claude, passes `CLAUDE_CODE_AUTO_COMPACT_WINDOW` when `auto_compact_window >= 100_000`.
5. Each stdout line passes through `parse_stream_json_line` (`src/runtime/protocol.rs`), or `parse_hermes_stream_line` for Hermes; `ToolUse` items call `classify_tool_station` and emit `StatusChanged(RunningTool)` + `ToolStarted`, moving the avatar via `WorldSim::step`. Claude `Agent`/`Task` calls and `agy` `subagent_info` steps emit `RuntimeEvent::SubAgentSpawned` (deduplicated per key; Claude auto-backgrounded launches upgrade `background` before `ToolFinished`), adding orbiting satellites in `WorldSim.sub_agents` that fade on `ToolFinished` (foreground) or when the agent leaves busy status (background/cancel/exit). Per-call `ContextTokens` updates `usage.context_tokens`.
6. On exit (or timeout/cancel), `TurnRunner` persists `session_id` and `AgentUsageStats` on success — or calls `AgentUsageStats::touch` when the CLI ran and failed, so `last_active` stays fresh without altering counts — emits `TurnCompleted` (or `TurnFailed`), and schedules `spawn_usage_refresh`. For `agy` turns whose context reached `auto_compact_tokens` (and `!raw_prompt`), `TurnRunner` runs a follow-up `agy -p /compact` on a throwaway channel while keeping status `Thinking` and the turn cancellable, emits `SessionCompacted` on success, then sets status to `NeedsApproval` or `Idle`.
7. `AgentLabApp::drain_runtime_events` ignores events of an older turn (`follow_turn`), finalizes and persists the streaming assistant `ChatMessage`, updates in-memory `usage_stats` (or calls `touch_usage` on `TurnFailed`), posts `"New task: started a fresh session"` or the idle-reset note on `SessionReset`, and appends to `activities` (`src/app/events.rs`).
8. For non-workflow turns, `handle_overseer_reply` parses `agentlab-actions` blocks in the final reply: overseer actions within scope, or a worker's `ReportToOverseer` to its Lab Overseer (see [overseer.md](../objects/runtime/overseer.md)).

## If you change this

- **Hits:** [runtime-manager.md](../objects/runtime/runtime-manager.md), [provider-adapters.md](../objects/runtime/provider-adapters.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [app-shell.md](../objects/ui/app-shell.md)
- **Does not hit:** [world-canvas.md](../objects/ui/world-canvas.md) camera/grid code or [workflow.md](../objects/runtime/workflow.md) cron parsing

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp` (`src/app.rs`) | initiates interactive turns and drains `RuntimeEvent` |
| `TurnRunner` (`src/runtime/manager.rs`) | owns subprocess cancellation, timeout, DB usage writes |
| `agy` / `claude` / `hermes` CLIs | external child processes producing `stream-json` |

## See

- Objects: [agent.md](../objects/agents/agent.md), [runtime-manager.md](../objects/runtime/runtime-manager.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [provider-adapters.md](../objects/runtime/provider-adapters.md), [chat-and-activity.md](../objects/agents/chat-and-activity.md)
- Source: [src/app.rs](../../src/app.rs), [src/runtime/manager.rs](../../src/runtime/manager.rs), [src/runtime/agy.rs](../../src/runtime/agy.rs), [src/runtime/claude.rs](../../src/runtime/claude.rs), [src/runtime/hermes.rs](../../src/runtime/hermes.rs)
