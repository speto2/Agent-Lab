---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Thread-safe SQLite Store (WAL mode), 11 tables, first-run bootstrap, and write-through CRUD
entity: src/db/store.rs
---

# SQLite Store

Thread-safe persistence layer (`Store`) wrapping a `rusqlite::Connection` in `Arc<Mutex<Connection>>` against the XDG local data DB (`ProjectDirs::from("dev", "agent-lab", "AgentLab")` -> `~/.local/share/agentlab/agent_lab.db` on Linux, fallback `.agent_lab.db`, `src/main.rs`) or in-memory for tests.

## Why this shape

Both the UI thread (`AgentLabApp`) and the background Tokio runtime (`TurnRunner` and `execute_workflow`) need synchronous write-through access to the same local SQLite database. Wrapping a single WAL-mode connection in `Arc<Mutex<Connection>>` makes `Store` cheaply `Clone`-able with zero async DB driver overhead.

## Shape

- Constructors (`src/db/store.rs`): `Store::open(path)` (creates parent dirs, runs `init_schema`) and `Store::open_in_memory()`.
- Migrations (`src/db/store.rs`): after the baseline tables, `run_migrations(conn, MIGRATIONS)` applies each not-yet-applied entry in its own transaction and bumps `PRAGMA user_version`; `schema_version()` reads it. `MIGRATIONS[0]` is the v1 baseline (no-op); `MIGRATIONS[1]` (v2) adds nullable `workflows.lab_id`. `add_column_if_missing` is the idempotent `ALTER TABLE ... ADD COLUMN` helper. A DB newer than the build is left untouched with a warning.
- Overseer & feature migrations: v4 `labs.kind TEXT NOT NULL DEFAULT 'standard'`, v5 `agents.kind TEXT NOT NULL DEFAULT 'worker'` + backfill-pending key, v6 `labs.auto_watch INTEGER` (NULL = global default), v7 `agent_presets` table + `agents.role_id` / `agents.personality_id`, v8 `agent_memories` table (indexed on `agent_id`) + `agents.memory_auto_prune INTEGER NOT NULL DEFAULT 1`, v9 `usage_stats.last_context_tokens INTEGER NOT NULL DEFAULT 0`, v10 `agents.browser_access TEXT NOT NULL DEFAULT 'off'`, v11 nullable `agents.avatar_image BLOB` (256×256 PNG bytes), v12 `capability_profiles` table + nullable `agents.capability_profile_id`, v13 `workflows.origin_depth INTEGER NOT NULL DEFAULT 0`, v14 `hermes_sessions` table. `tests/db_store.rs` asserts `schema_version() == MIGRATIONS.len()`.
- Durability: `PRAGMA synchronous = NORMAL` with WAL, so a commit does not wait for the disk. Commits survive an app crash and the database cannot be corrupted by it, but a power loss or OS crash can roll back the last commits. This covers everything in the database, including settings and paired devices.
- Schema: `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;` and 12 tables:
  1. `labs` (room geometry + JSON `extra_dirs`, `accent_rgb`, `pinned_mcps`)
  2. `lab_links` (explicit `LabLink`s)
  3. `agents` (`AgentConfig` + `session_id`, `role_id`, `personality_id`, `memory_auto_prune`, `browser_access`, nullable `avatar_image` BLOB, nullable `capability_profile_id`)
  4. `messages` (indexed on `(agent_id, timestamp)`; `tool_calls_json`; `load_messages` returns the newest `limit` rows in chronological order, ties on `timestamp` broken by `rowid` = insertion order)
  5. `usage_stats` (keyed by `agent_id`)
  6. `workflows` (`trigger_json`, `steps_json`, `last_run_at`, `next_run_at`, nullable `lab_id` added by migration v2)
  7. `workflow_runs` (indexed on `started_at DESC`; `step_runs_json`)
  8. `app_settings` (key/value: `scheduler_enabled`, `claude_rate_limits_json`, `theme_config_json`, `claude_capability_catalog_json`, `agy_capability_catalog_json`)
  9. `agent_presets` (user-created custom Role & Personality presets; `delete_custom_preset` nulls out `agents.role_id`/`personality_id` in one transaction)
  10. `agent_memories` (per-agent notes: `id`, `agent_id`, `note`, `locked`, `source`, `created_at`, `updated_at`; indexed on `agent_id`). CRUD/maintenance: `list_memories`, `load_all_memories`, `get_memory`, `add_memory`, `add_memory_at`, `update_memory`, `set_memory_locked`, `delete_memories`, `prune_memories` (unlocked notes older than cutoff for agents with `memory_auto_prune = 1`), and idempotent `import_legacy_memory(root)` (renames imported files to `*.migrated`).
  11. `capability_profiles` (`id`, `name`, `selections_json`, `created_at`; unreadable `selections_json` loads as `All` with `unreadable = true`, and `upsert_capability_profile` refuses such a profile with `DbError::Protected`, so the stored data stays). `delete_capability_profile` sets `agents.capability_profile_id` to NULL in the same transaction.
  12. `hermes_sessions` (one row per Hermes agent: `session_id`, `launch` JSON, `totals_json`, `completed`), read and written through `hermes_session` / `save_hermes_session` by the runtime only.
- `upsert_agent` keeps the stored `agents.provider` text when the agent is `Provider::Unsupported`, so a provider name from a newer version survives edits made here.
- `bootstrap_if_empty(default_root)` (`src/db/store.rs`): seeds `"Main Lab"` with two starter agents (`Nova` on `Agy`, `Forge` on `Claude`) when `labs` is empty.
- `ensure_overseers(overseer_root)` (`src/db/store.rs`), called from `main()` after `bootstrap_if_empty` (`src/main.rs`) and never from `init_schema`: keeps exactly one Command Lab (oldest kept, extras demoted to Standard; name and root forced to `data_local_dir()/overseer`, folder created; new one placed left of the Labs' bounding box) and exactly one Environment Overseer in it (extras demoted to Worker; missing one created as `claude` + `Plan`); keeps at most one Lab Overseer per Lab. **LO backfill rule:** migration v5 inserts `app_settings['overseer.lo_backfill_pending']` (`LO_BACKFILL_PENDING_KEY`, `src/db/store.rs`); only while that key exists does `ensure_overseers` give each Standard Lab without an LO one, then deletes the key. So existing Labs (and the fresh-install Main Lab) get an LO once, and an LO the user deletes later stays deleted. Settings key `overseer.auto_watch_default` (`AUTO_WATCH_DEFAULT_KEY`, default ON) via `auto_watch_default()` / `set_auto_watch_default()`.
- Guards: `delete_lab` refuses the Command Lab and `delete_agent` refuses the EO with `DbError::Protected` (`src/db/store.rs`); the app's delete arms skip all in-memory cleanup when the store refuses (`AgentLabApp::forget_lab`, `src/app.rs`).
- Note on deletion: `delete_agent()` deletes `messages`, `usage_stats`, `agent_memories`, `hermes_sessions`, and `agents`; `delete_lab()` deletes its agents' `messages`, `usage_stats`, `agent_memories`, and `hermes_sessions`, then `lab_links`, sets attached `workflows.lab_id` to NULL (workflows survive, unassigned), then deletes `agents` and `labs`. Both run in one transaction (tables do not declare SQL `FOREIGN KEY ... ON DELETE CASCADE`).

## Connected to

- **owns:** All 11 SQLite tables in `~/.local/share/agentlab/agent_lab.db`
- **owned-by:** Created in `main()` (`src/main.rs`), passed into `AgentLabApp::new` and cloned into `spawn_runtime`
- **joins:** Persists [lab.md](../workspace/lab.md), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md), [agent.md](../agents/agent.md), [chat-and-activity.md](../agents/chat-and-activity.md), [usage-and-quotas.md](../agents/usage-and-quotas.md), [workflow.md](workflow.md)
- **looks-like-but-is-not:** `AgyQuotaSnapshot`, `DiscoveredMcp`s, `ActivityEntry` logs, and `AgentSimState` are never stored here (note: `ClaudeRateLimitWindow`s *are* cached in `app_settings` under `claude_rate_limits_json`, `src/app.rs`).

## If you change this

- **Hits:** Existing user DBs at `~/.local/share/agentlab/agent_lab.db` (change an existing table only by appending to `MIGRATIONS`; never edit a shipped entry), [app-shell.md](../ui/app-shell.md), [runtime-manager.md](runtime-manager.md), [tests/db_store.rs](../../../tests/db_store.rs)
- **Does not hit:** [provider-adapters.md](provider-adapters.md), [world-canvas.md](../ui/world-canvas.md)

## Surfaces

| Surface | Role |
|---|---|
| `ProjectDirs` DB (`~/.local/share/agentlab/agent_lab.db` on Linux) | on-disk SQLite WAL database (`src/main.rs`) |
| `AgentLabApp` (`src/app.rs`) | loads initial state & writes UI mutations |
| `TurnRunner` & `execute_workflow` | updates `session_id`, `usage_stats`, `workflows`, `workflow_runs` |

## See

- Source: [src/db/store.rs](../../../src/db/store.rs), [src/main.rs](../../../src/main.rs)
- Process: [persist-and-hydrate.md](../../processes/persist-and-hydrate.md)
- Tests: [tests/db_store.rs](../../../tests/db_store.rs)
