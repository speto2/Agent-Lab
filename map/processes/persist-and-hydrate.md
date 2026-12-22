---
type: process
status: verified
verified_date: 2026-12-22
verified_ref: working-tree
description: Startup SQLite schema/bootstrap/hydration and write-through persistence from UI and Tokio threads
consumes: [../objects/runtime/sqlite-store.md]
produces: [../objects/ui/app-shell.md, ../objects/workspace/lab.md, ../objects/agents/agent.md, ../objects/runtime/workflow.md]
---

# persist-and-hydrate

Opens and initializes the local SQLite WAL database on launch, hydrates `AgentLabApp`, and writes every durable mutation through synchronously from both the UI and runtime threads.

## Input -> Movement -> Output

Input is the local SQLite database path resolved by `directories::ProjectDirs` plus user/runtime mutations during a session. Movement runs `CREATE TABLE IF NOT EXISTS`, seeds a starter Lab if empty, hydrates `AgentLabApp` in-memory collections, and routes every subsequent create/edit/delete or turn/workflow update through `Store::upsert_*` / `delete_*`. Output is a crash-safe on-disk workspace state surviving restarts without a manual Save action.

## Why this shape

Write-through persistence on every mutation eliminates "unsaved changes" state and guarantees the background Tokio scheduler (`execute_workflow`) always reads the same Labs, Agents, Links, and Workflows that the user just edited in the UI.

## Steps

1. `main()` resolves DB path via `ProjectDirs::from("dev", "agent-lab", "AgentLab")` -> `data_local_dir()/agent_lab.db` (fallback `.agent_lab.db`) and calls `Store::open(&db_path)` (`src/main.rs:16-20`).
2. `Store::init_schema` enables `PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;` and ensures all 8 tables and 2 indexes exist, then applies pending `MIGRATIONS` tracked by `PRAGMA user_version` (`src/db/store.rs:51-154`, `841-870`).
3. `Store::bootstrap_if_empty(cwd)` checks `labs`; if empty, creates `"Main Lab"` plus `Nova` (`Agy`) and `Forge` (`Claude`) (`src/main.rs:22-27`, `src/db/store.rs:162-183`).
3b. `Store::ensure_overseers(data_local_dir()/overseer)` makes sure the Command Lab, its Environment Overseer and (once, while the v5 backfill key is set) every Lab's Lab Overseer exist (`src/main.rs:36`, `src/db/store.rs:924`).
4. `main()` reads `app_settings["scheduler_enabled"]`, calls `resync_cron_next_runs` so saved future cron runs follow the current local time zone (before the runtime, whose first scheduler tick is immediate), clones `Store` into `spawn_runtime`, and passes `Store` into `AgentLabApp::new` (`src/main.rs:42-74`).
5. `AgentLabApp::new` hydrates all labs, links, agents, workflows, usage stats, last 40 workflow runs, last 100 messages per agent, and unexpired `app_settings["claude_rate_limits_json"]` (`src/app.rs:233-324`).
6. During execution, **UI thread** writes labs (including drag/resize release), links, agent configs/deletes, user & finalized assistant messages, workflows, `scheduler_enabled`, and `claude_rate_limits_json` (`src/app.rs:265`, `290-294`, `329`, `442`, `551`, `635`, `707-885`), while **Tokio thread** writes `session_id`, `usage_stats`, `workflows` (`last_run_at`/`next_run_at`), and `workflow_runs` (`src/runtime/manager.rs:114`, `152`, `164`; `src/runtime/scheduler.rs:144`, `172`, `245`, `253`, `270`, `287`, `307`, `313`).

## If you change this

- **Hits:** [sqlite-store.md](../objects/runtime/sqlite-store.md), [app-shell.md](../objects/ui/app-shell.md), [runtime-manager.md](../objects/runtime/runtime-manager.md), [tests/db_store.rs](../../tests/db_store.rs)
- **Does not hit:** [world-canvas.md](../objects/ui/world-canvas.md) rendering or [station-and-world-sim.md](../objects/workspace/station-and-world-sim.md) layout

## Surfaces

| Surface | Role |
|---|---|
| `ProjectDirs` DB (`~/.local/share/agentlab/agent_lab.db` on Linux) | durable SQLite WAL store |
| `AgentLabApp` (`src/app.rs`) | startup hydration and UI write-through |
| `TurnRunner` & `execute_workflow` | background session, usage, and workflow run persistence |

## See

- Objects: [sqlite-store.md](../objects/runtime/sqlite-store.md), [app-shell.md](../objects/ui/app-shell.md), [workflow.md](../objects/runtime/workflow.md)
- Source: [src/main.rs](../../src/main.rs), [src/db/store.rs](../../src/db/store.rs), [src/app.rs](../../src/app.rs)
- Tests: [tests/db_store.rs](../../tests/db_store.rs)
