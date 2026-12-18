---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Tokio runtime thread, command/event channels, TurnRunner, discovery poller, and scheduler ticker
entity: src/runtime/manager.rs
---

# Runtime Manager

The dedicated background Tokio thread (`spawn_runtime`), its UI-facing handle (`RuntimeHandle`), and `TurnRunner` coordinating CLI turns, cancellations, discovery polling, and workflow scheduling.

## Why this shape

`eframe`/`egui` owns the synchronous UI thread, while CLI turns, timers, and file/subprocess discovery are async. Isolating a multi-threaded Tokio runtime behind unbounded `mpsc` channels (`RuntimeCommand` in, `RuntimeEvent` out) plus a shared `egui::Context` repaint handle keeps the UI non-blocking and wakes frames only when events arrive.

## Shape

- `RuntimeCommand` (`src/runtime/manager.rs:19-49`): `SendPrompt`, `CancelAgent`, `RefreshDiscovery`, `TriggerWorkflow`, `SetSchedulerEnabled(bool)`, `SetTerminalActive { agent_id, active }`, `ScanSlashCommands { agent_id, provider, lab_root, scan_id }` (`spawn_slash_scan`: `slash::scan_claude_commands` or `slash::scan_agy_commands` on `spawn_blocking`, answers `SlashCommandsDiscovered { from_cli: false, scan_id: Some(scan_id) }`). While an agent is in `TurnRunner.terminal_agents`, `run_turn` emits `TurnFailed` and refuses (chat and workflow steps alike); see [interactive-terminal.md](interactive-terminal.md).
- `RuntimeHandle` (`src/runtime/manager.rs:72-92`): holds `cmd_tx`, `event_rx`, and `Arc<Mutex<Option<egui::Context>>>`.
- `TurnRunner` (`src/runtime/manager.rs:94-252`): tracks `active_cancels: AsyncMutex<HashMap<Uuid, (turn_token, oneshot::Sender<()>)>>` (cancels any prior run for the same agent before spawning a new one; a finishing turn removes only the entry carrying its own token, so it cannot drop the sender of the turn that replaced it), forwards inner stream events (persisting `SessionBound` immediately), enforces `timeout_secs`, persists `AgentUsageStats` on completion, triggers `spawn_usage_refresh`, and implements `StepExecutor` for workflows.
- `spawn_runtime` (`src/runtime/manager.rs:278-423`): spawns initial discovery + 60s periodic `spawn_discovery` loop + 5s scheduler loop (each tick calls `claim_due_workflows`, which advances `next_run_at` before `execute_workflow` is spawned, to prevent double-firing) + main command dispatcher. `RunningWorkflowGuard` (`src/runtime/manager.rs:48`) keeps a set of in-flight workflow ids: a scheduled or manual trigger for a workflow that is already running is skipped (released on drop, so a panic also frees it).

## Connected to

- **owns:** Tokio runtime thread, `active_cancels` map, periodic discovery & scheduler loops
- **owned-by:** `AgentLabApp.runtime` (`src/app.rs`)
- **joins:** [provider-adapters.md](provider-adapters.md) (`run_agy_turn`, `run_claude_turn`), [stream-protocol.md](stream-protocol.md) (`RuntimeEvent`, `TurnRequest`), [workflow.md](workflow.md) (`execute_workflow`), [sqlite-store.md](sqlite-store.md) (`Store` clone)
- **looks-like-but-is-not:** `spawn_usage_refresh` (`src/runtime/manager.rs:456-474`) emits `DiscoveryUpdated` with empty `agy_models` and `mcps` vectors—it only refreshes quota/stats, not full MCP/model discovery.

## If you change this

- **Hits:** [app-shell.md](../ui/app-shell.md) (must handle every `RuntimeEvent` variant in `drain_runtime_events` and send matching `RuntimeCommand`s), [workflow.md](workflow.md) (`StepExecutor` impl), [provider-adapters.md](provider-adapters.md) (cancellation and event bridge contract)
- **Does not hit:** [world-canvas.md](../ui/world-canvas.md) or [station-and-world-sim.md](../workspace/station-and-world-sim.md) (they only see state after `app.rs` drains events)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp` (`src/app.rs`) | sends `RuntimeCommand`, drains `RuntimeEvent`, registers `egui::Context` |
| `Store` (`src/db/store.rs`) | read/written directly from `TurnRunner` and scheduler loop |
| `agy` / `claude` CLIs | spawned via `provider-adapters` |

## See

- Source: [src/runtime/manager.rs](../../../src/runtime/manager.rs)
- Process: [run-agent-turn.md](../../processes/run-agent-turn.md), [discover-and-poll-usage.md](../../processes/discover-and-poll-usage.md)
