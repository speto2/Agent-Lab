---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Tokio runtime thread, command/event channels, TurnRunner, discovery poller, and scheduler ticker
entity: src/runtime/manager.rs
---

# Runtime Manager

The dedicated background Tokio thread (`spawn_runtime`), its UI-facing handle (`RuntimeHandle`), and `TurnRunner` coordinating CLI turns, cancellations, discovery polling, and workflow scheduling.

## Why this shape

`eframe`/`egui` owns the synchronous UI thread, while CLI turns, timers, and file/subprocess discovery are async. Isolating a multi-threaded Tokio runtime behind unbounded `mpsc` channels (`RuntimeCommand` in, `RuntimeEvent` out) plus a shared `egui::Context` repaint handle keeps the UI non-blocking and wakes frames only when events arrive.

## Shape

- `RuntimeCommand` (`src/runtime/manager.rs`): `SendPrompt`, `CancelAgent { agent_id, through }`, `ResetSession { agent_id, through }`, `RefreshDiscovery`, `ReleaseHermesQueue`, `TriggerWorkflow`, `SetSchedulerEnabled(bool)`, `SetSessionPolicy(SessionPolicy)`, `SetTerminalActive { agent_id, active }`, `ScanSlashCommands { agent_id, provider, lab_root, scan_id }` (`spawn_slash_scan`: `slash::scan_claude_commands` or `slash::scan_agy_commands` on `spawn_blocking`, answers `SlashCommandsDiscovered { from_cli: false, scan_id: Some(scan_id) }`), `ScanCapabilities { lab_roots }` (`spawn_capability_scan` on `spawn_blocking`, answers `CapabilitiesDiscovered`), `RegisterAgyBrowser { host, port }` (runs `browser::run_agy_register` on `spawn_blocking` only when clicked in Settings, answering `RuntimeEvent::AgyBrowserRegistered`), and CDP watcher controls (`SetBrowserEndpoint { host, port }`, `BrowserSubscribe { target_id }`, `BrowserUnsubscribe`, `BrowserPause(bool)`). While an agent is in `TurnRunner.terminal_agents`, `run_turn` emits `TurnFailed` and refuses (chat and workflow steps alike); see [interactive-terminal.md](interactive-terminal.md).
- Folder browsing (`src/runtime/folders.rs`, `src/runtime/file_manager.rs`): `RuntimeCommand::ListFolder { lab_id, path }` answers `RuntimeEvent::FolderListed { lab_id, path, result }`; `RuntimeCommand::RevealPath { lab_id, path }` opens the folder in the system file manager and answers `RuntimeEvent::RevealFailed { path, message }` when it cannot (`src/runtime/file_manager.rs`).
- `session_is_stale(last_active, now, policy, last_context_tokens)` (`src/runtime/manager.rs`): pure guard returning `true` when `idle_reset_secs > 0`, `last_context_tokens >= min_context_tokens`, and `now - last_active >= idle_reset_secs`.
- `TurnRunner` (`src/runtime/manager.rs`): holds `session_policy: Mutex<SessionPolicy>`, keeps `slots: Arc<TurnSlots>` (below), applies `TurnRequest.task_session` in `apply_session_policy` (`Some(Fresh)` clears `session_id` in request and store and emits `SessionReset { reason: NewTask }` if a session existed; `Some(Continue)` skips the idle check; `None` resets stale sessions with `SessionReset { reason: Idle { secs } }`, skipped for `raw_prompt`, busy, terminal-open, or sessionless agents), fills `TurnRequest.auto_compact_window` for Claude, runs a silent follow-up `agy -p /compact` (throwaway channel, status stays `Thinking`, the turn still cancellable) after `agy` turns exceeding `auto_compact_tokens` (resets `last_context_tokens` to 0 on success; 300s per-agent cooldown after failure/timeout), calls `AgentUsageStats::touch` when a spawned CLI turn fails (so follow-ups keep their session without changing token/turn counts), persists `AgentUsageStats` on completion, triggers `spawn_usage_refresh`, and implements `StepExecutor` for workflows.
- Provider gate: `run_alone` refuses a turn whose `Provider::run_blocker()` is set, before `apply_session_policy`, so no CLI starts and the stored session stays. Chat, overseer tasks and workflow steps all pass this gate.
- Hermes sessions (`src/runtime/manager/hermes_sessions.rs`): one `HermesSession` record per agent holds the session ID, the launch options it was created with, the token totals at its last completed turn, and whether a turn ever completed.
  - Different launch options start a fresh session, also under `TaskSession::Continue`. A session without a completed turn gets the full instructions again.
  - Hermes reports totals for the whole session, so the usage of a turn is `TurnUsage::since(recorded totals)`. The totals live in the Hermes gateway process: a lower total means it restarted, and is used as is. Tokens of a stopped or failed turn are counted with the next completed one.
  - The context size is unknown (`last_context_tokens` stays 0), so the idle reset fires for Hermes only when its minimum context is 0.
- One Hermes turn at a time (`src/runtime/hermes_queue.rs`, `src/runtime/manager/hermes_run.rs`): the model server has one slot, so all Hermes turns of all Labs share one `HermesQueue`. `claude` and `agy` never enter it.
  - `TurnRunner::wait_for_hermes` runs in `run_alone` after the refusals and before `start_hermes_turn`, so a queued turn that is stopped starts no `hermes` and keeps its session. It shows `AgentStatus::Waiting` with the queue place.
  - Order: first come, first served, but turns for the last used model may go first. The front turn is overtaken at most 3 times, and not at all after it waited 10 minutes.
  - The `HermesSlot` is a guard: dropping it frees the slot or the queue place. It is held until the CLI has exited. After `RuntimeEvent::HermesTurnLost` the turn may still run in the gateway, so the slot stays taken for 30 more minutes (`HermesLimits::lost_turn`). The waiting agents show the reason and the time left (`Waiting.held_until`), and the user can end the hold with **Start now anyway** (`RuntimeCommand::ReleaseHermesQueue`). That never frees a slot whose turn is known to run.
  - Loading: `hermes_server::model_state` asks `GET /health` before the CLI starts; an unreachable server or an invalid address fails the turn at once. While the model is not loaded, `wait_for_model` shows `AgentStatus::Loading` and applies its own limit of 300 s. The step limit starts when the server reports `ready` or the first work arrives. When the state is unknown (no address set, or no usable answer), it starts at the first work or after 300 s.
- `TurnSlots` (`src/runtime/turn_slots.rs`): one slot per agent, so only one CLI runs for it at a time.
  - `register` refuses a turn that is older than the newest one or that a cancel already covers, and signals the running turn. `TurnTicket::wait_for_cli` then waits until the old process has exited and its events are sent.
  - `cancel(through)` and `reset_session(through)` apply to every turn up to that `TurnId`, also one that has not registered yet.
  - `save_session` writes `session_id` only for the newest turn, and only if no reset covers it. It returns whether it did.
  - A turn that fails for any reason, also a refused one, ends with `TurnFailed` and `StatusChanged(Error)` (`fail_turn`). A turn that times out is cancelled and awaited, not dropped.
  - `TurnRunner.launch_cli` starts the provider CLI (`launch_cli`). It is a field so that `src/runtime/manager/tests.rs` can use a fake CLI whose exit the test controls.
- `spawn_runtime` (`src/runtime/manager.rs`): spawns initial discovery + 60s periodic `spawn_discovery` loop + 5s scheduler loop (each tick calls `claim_due_workflows`, which advances `next_run_at` before `execute_workflow` is spawned, to prevent double-firing) + single background `cdp::run_cdp_watcher` task sharing a latest-frame-wins `LatestBrowserFrameSlot` exposed via `RuntimeHandle::take_latest_browser_frame()` (see [browser-watcher.md](browser-watcher.md)) + main command dispatcher. `RunningWorkflowGuard` (`src/runtime/manager.rs`) keeps a set of in-flight workflow ids: a scheduled or manual trigger for a workflow that is already running is skipped (released on drop, so a panic also frees it).

## Connected to

- **owns:** Tokio runtime thread, `TurnSlots`, periodic discovery & scheduler loops
- **owned-by:** `AgentLabApp.runtime` (`src/app.rs`)
- **joins:** [provider-adapters.md](provider-adapters.md) (`run_agy_turn`, `run_claude_turn`, `run_hermes_turn`), [stream-protocol.md](stream-protocol.md) (`RuntimeEvent`, `TurnRequest`), [workflow.md](workflow.md) (`execute_workflow`), [sqlite-store.md](sqlite-store.md) (`Store` clone)
- **looks-like-but-is-not:** `spawn_usage_refresh` (`src/runtime/manager.rs`) emits `DiscoveryUpdated` with empty `agy_models` and `mcps` vectors—it only refreshes quota/stats, not full MCP/model discovery.

## If you change this

- **Hits:** [app-shell.md](../ui/app-shell.md) (must handle every `RuntimeEvent` variant in `drain_runtime_events` and send matching `RuntimeCommand`s), [workflow.md](workflow.md) (`StepExecutor` impl), [provider-adapters.md](provider-adapters.md) (cancellation and event bridge contract)
- **Does not hit:** [world-canvas.md](../ui/world-canvas.md) or [station-and-world-sim.md](../workspace/station-and-world-sim.md) (they only see state after `app.rs` drains events)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp` (`src/app.rs`) | sends `RuntimeCommand`, drains `RuntimeEvent`, registers `egui::Context` |
| `Store` (`src/db/store.rs`) | read/written directly from `TurnRunner` and scheduler loop |
| `agy` / `claude` / `hermes` CLIs | spawned via `provider-adapters` |

## See

- Source: [src/runtime/manager.rs](../../../src/runtime/manager.rs), [src/runtime/manager/hermes_sessions.rs](../../../src/runtime/manager/hermes_sessions.rs), [src/runtime/manager/hermes_run.rs](../../../src/runtime/manager/hermes_run.rs), [src/runtime/hermes_queue.rs](../../../src/runtime/hermes_queue.rs)
- Process: [run-agent-turn.md](../../processes/run-agent-turn.md), [discover-and-poll-usage.md](../../processes/discover-and-poll-usage.md)
