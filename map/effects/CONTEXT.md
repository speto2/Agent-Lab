# Change-Impact Index (`effects`)

Before editing `src/`, find the change class below, open only the listed cards, and follow their `See` links into code. Do not read cards under **Usually untouched** unless your scope expands.

## If you are changing...

| Change | Open these cards | Tests to run / update | Usually untouched |
|---|---|---|---|
| **CLI provider flags, models, permission modes, or effort levels** | [agent.md](../objects/agents/agent.md), [provider-adapters.md](../objects/runtime/provider-adapters.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [panels-and-windows.md](../objects/ui/panels-and-windows.md), [run-agent-turn.md](../processes/run-agent-turn.md) | [protocol_parsing.rs](../../tests/protocol_parsing.rs), [db_store.rs](../../tests/db_store.rs) (if persisted on `AgentConfig`) | `world-canvas`, `lab-link-and-conduit`, `workflow` |
| **NDJSON `stream-json` parsing or tool-to-station classification** | [stream-protocol.md](../objects/runtime/stream-protocol.md), [provider-adapters.md](../objects/runtime/provider-adapters.md), [station-and-world-sim.md](../objects/workspace/station-and-world-sim.md), [chat-and-activity.md](../objects/agents/chat-and-activity.md) | [protocol_parsing.rs](../../tests/protocol_parsing.rs) | `sqlite-store`, `workflow`, `lab` |
| **Adding/renaming a `StationKind` or Lab interior layout** | [station-and-world-sim.md](../objects/workspace/station-and-world-sim.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [world-canvas.md](../objects/ui/world-canvas.md), [sqlite-store.md](../objects/runtime/sqlite-store.md) (check `messages.tool_calls_json` JSON serde) | [protocol_parsing.rs](../../tests/protocol_parsing.rs), [ui_rendering.rs](../../tests/ui_rendering.rs) | `provider-adapters`, `workflow`, `usage-and-quotas` |
| **Adding/changing a SQLite column, table, or `app_settings` key** | [sqlite-store.md](../objects/runtime/sqlite-store.md), [persist-and-hydrate.md](../processes/persist-and-hydrate.md), [app-shell.md](../objects/ui/app-shell.md), plus the owning model card | [db_store.rs](../../tests/db_store.rs) | `world-canvas`, `provider-adapters` |
| **Cross-Lab links, `--add-dir` sharing, or Conduit packets** | [lab-link-and-conduit.md](../objects/workspace/lab-link-and-conduit.md), [lab.md](../objects/workspace/lab.md), [world-canvas.md](../objects/ui/world-canvas.md), [workflow.md](../objects/runtime/workflow.md), [runtime-manager.md](../objects/runtime/runtime-manager.md) | [db_store.rs](../../tests/db_store.rs), [workflow_engine.rs](../../tests/workflow_engine.rs) | `usage-and-quotas`, `chat-and-activity` |
| **Workflow triggers, templates, routing, or Night Shift scheduler** | [workflow.md](../objects/runtime/workflow.md), [runtime-manager.md](../objects/runtime/runtime-manager.md), [execute-workflow.md](../processes/execute-workflow.md), [panels-and-windows.md](../objects/ui/panels-and-windows.md), [app-shell.md](../objects/ui/app-shell.md) | [workflow_engine.rs](../../tests/workflow_engine.rs), [db_store.rs](../../tests/db_store.rs) | `station-and-world-sim`, `usage-and-quotas` |
| **Quota / usage polling, rate limits, or top-bar/Usage tab display** | [usage-and-quotas.md](../objects/agents/usage-and-quotas.md), [discover-and-poll-usage.md](../processes/discover-and-poll-usage.md), [provider-adapters.md](../objects/runtime/provider-adapters.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [panels-and-windows.md](../objects/ui/panels-and-windows.md) | [protocol_parsing.rs](../../tests/protocol_parsing.rs), [ui_rendering.rs](../../tests/ui_rendering.rs) | `world-canvas`, `workflow`, `lab-link-and-conduit` |
| **UI panels, modals, chat window, or canvas interactions** | [app-shell.md](../objects/ui/app-shell.md), [world-canvas.md](../objects/ui/world-canvas.md), [panels-and-windows.md](../objects/ui/panels-and-windows.md) | [ui_rendering.rs](../../tests/ui_rendering.rs) | `provider-adapters`, `sqlite-store` (unless adding persisted state) |
| **Lab deletion / Agent deletion cleanup semantics** | [sqlite-store.md](../objects/runtime/sqlite-store.md), [lab.md](../objects/workspace/lab.md), [agent.md](../objects/agents/agent.md), [app-shell.md](../objects/ui/app-shell.md), [persist-and-hydrate.md](../processes/persist-and-hydrate.md) | [db_store.rs](../../tests/db_store.rs) | `provider-adapters`, `stream-protocol` |

## Cross-cutting invariants to watch

- **No schema migration framework:** `Store::init_schema()` (`src/db/store.rs:51-153`) runs `CREATE TABLE IF NOT EXISTS` only, with no `ALTER TABLE` migrations. Any new column on an existing table needs an idempotent `ALTER TABLE` guard or existing user DBs will fail on load.
- **Partial discovery overwrite guard:** `spawn_usage_refresh()` emits `RuntimeEvent::DiscoveryUpdated` with empty `agy_models` and `mcps` (`src/runtime/manager.rs:393-412`); `AgentLabApp::drain_runtime_events` (`src/app.rs:295-300`) must keep guarding non-empty lists from being wiped.
- **Delete asymmetry:** `Store::delete_lab()` (`src/db/store.rs:259-269`) deletes `lab_links`, `agents`, and `labs`, leaving `messages` and `usage_stats` rows behind; `Store::delete_agent()` (`src/db/store.rs:450-457`) deletes both.
- **Single-owner UI mutation:** Background tasks never mutate `AgentLabApp` directly; every state change crosses `RuntimeEvent` -> `drain_runtime_events` (`src/app.rs:146-326`).

## Backwards walk (outside consumers & runtime boundaries)

- **External repo consumers:** None known pointing into `/home/ty/Documents/Agent Lab` (confirmed by owner 2026-12-14). Renaming internal Rust modules or `map/` files does not break outside repos.
- **Live external runtime surfaces the binary reads/writes:**
  - SQLite DB (WAL): `ProjectDirs::from("dev", "agent-lab", "AgentLab")` -> `~/.local/share/agentlab/agent_lab.db` on Linux, fallback `.agent_lab.db` (`src/main.rs:16-20`). Note: `README.md` documents `agent-lab`, not `agentlab`.
  - Local CLIs on `PATH`: `agy` (`--output-format stream-json`, `models`, `quota`, `mcp list`) and `claude` (`-p --output-format stream-json`).
  - Local files read for discovery/usage: `~/.gemini/antigravity-cli/mcp/` (`src/runtime/agy.rs:331`), `~/.claude/history.jsonl` and `~/.claude/stats-cache.json` (`src/runtime/claude.rs:305-334`).
  - Workspace directories configured in `Lab.folders` (passed via `--add-dir` / `cwd` to spawned CLI agents).
