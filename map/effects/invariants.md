# Invariants and Outside Boundaries

Cross-cutting rules that no single card owns, and what outside the repository the binary touches. Opened from [CONTEXT.md](CONTEXT.md).

## Cross-cutting invariants to watch

- **Append-only schema migrations:** `Store::init_schema()` (`src/db/store.rs`) creates the baseline tables, then `run_migrations` applies pending entries of `MIGRATIONS` (`src/db/store.rs`), tracked by `PRAGMA user_version`. Change an existing table only by appending a migration (use `add_column_if_missing`, `src/db/store.rs`); never edit or reorder a shipped entry.
- **Partial discovery overwrite guard:** `spawn_usage_refresh()` emits `RuntimeEvent::DiscoveryUpdated` with empty `agy_models` and `mcps` (`src/runtime/manager.rs`); `AgentLabApp::drain_runtime_events` (`src/app/events.rs`) must keep guarding non-empty lists from being wiped.
- **Cascading deletes are manual:** tables declare no `FOREIGN KEY ... ON DELETE CASCADE`. `Store::delete_lab()` and `Store::delete_agent()` delete child rows (`messages`, `usage_stats`, `agent_memories`, `hermes_sessions`, `lab_links`, `agents`) in one transaction; a new per-agent table must be added to both. In memory, `AgentLabApp::forget_agent` cancels the agent's turn and drops its state (including `agent_memories`).
- **Protected rows:** `Store::delete_lab` refuses the Command Lab and `Store::delete_agent` refuses the Environment Overseer (`DbError::Protected`); UI delete arms must skip in-memory cleanup on `Err` (`AgentLabApp::forget_lab`). Any new path that lists Labs for user choice (pickers, linking, `--add-dir`, git polling, shared-folder detection) must decide whether the Command Lab (`Lab::is_command()`) belongs there; by default it does not.
- **Stale drafts must not clobber live fields:** editor drafts (agent Config, workflow, Lab dialog) are snapshots; on save, `merge_saved_agent` keeps live `session_id`/`permission_mode`, workflow save keeps `last_run_at`, Lab save keeps canvas geometry. A new field changed outside the editor needs the same merge.
- **Single-owner UI mutation:** Background tasks never mutate `AgentLabApp` directly; every state change crosses `RuntimeEvent` -> `drain_runtime_events` (`src/app/events.rs`). Remote HTTP requests are the one other way in: they cross `RemoteInbox` -> `drain_remote_requests` (`src/app/remote.rs`), and a request whose caller already timed out must never run.
- **An unknown provider never runs as another one:** `Provider::from_str_lossy` returns `Unsupported` for a name it does not know, `Store::upsert_agent` keeps that stored name, and `TurnRunner::run_alone` and `prepare_terminal` refuse the agent. A new `Provider` match must handle `Unsupported` explicitly, not with a wildcard.
- **A Hermes session keeps its launch options:** Hermes refuses to resume with a changed provider, model, effort, `--yolo` or folder. Put every new launch option in `HermesLaunch` (`src/runtime/hermes.rs`), so that a change starts a fresh session instead of failing the turn.
- **One `--settings` flag for `claude` and `agy`:** only the last flag counts, so a second one silently drops the sandbox (`claude`) or `labbrowser` deny (`agy`). Add new inline settings to `claude_settings_json` (`src/runtime/claude.rs`) or `agy_permission_denies` / `agy_settings_json` (`src/runtime/agy.rs`), never as another flag.
- **Overseer actions never auto-apply destructive changes:** `DeleteLab`, `DeleteAgent`, `UnlinkLabs` and any switch to `bypass` return `ActionOutcome::Pending` from `overseer::executor::execute_action` and apply only with `approved = true` (user Approve, on the PC or from a paired device through `run_remote_action`). Keep any new destructive action on that path, and keep every remote route except ping and pairing behind a device token: agents can call the port too.

## Backwards walk (outside consumers & runtime boundaries)

- **External repo consumers:** None known pointing into `/home/ty/Documents/Agent Lab` (confirmed by owner 2026-12-14). Renaming internal Rust modules or `map/` files does not break outside repos.
- **Live external runtime surfaces the binary reads/writes:**
  - SQLite DB (WAL): `ProjectDirs::from("dev", "agent-lab", "AgentLab")` -> `~/.local/share/agentlab/agent_lab.db` on Linux, fallback `.agent_lab.db` (`src/main.rs`).
  - Local CLIs on `PATH`: `agy` (`--output-format stream-json`, `models`, `usage --json`, `mcp list`, `plugin list --json`) `claude` (`-p --output-format stream-json`) and `hermes` (`chat --format stream-json`, `--version`; it starts its own gateway, which Agent Lab never stops).
  - Per-agent `agy` capability profile folders: `<data_local_dir>/agy-profiles/<agent_id>/` holding `.agents/plugins.json` and `.agents/skills.json` excludes (reset before each start, swept at startup, removed on delete/Full; `src/runtime/capabilities.rs`).
  - Local files read for discovery/usage: `~/.gemini/antigravity-cli/mcp/` (`src/runtime/agy.rs`), `~/.claude/history.jsonl` and `~/.claude/stats-cache.json` (`src/runtime/claude.rs`).
  - Capability scan: `~/.claude/{skills,commands,agents,rules}` and `~/.claude/CLAUDE.md`, plus the same folders in each Lab's `.claude` and the Lab's `CLAUDE.md` and `AGENTS.md` (`src/runtime/capabilities.rs`). Rules with `paths:` also need the file names in each Lab, without `.git`, `target` and `node_modules`. Read only.
  - Loopback HTTP port `127.0.0.1:47600` (`remote_port`), open only while `remote_enabled` is on (`src/remote/server.rs`).
  - Workspace directories configured in `Lab.folders` (passed via `--add-dir` / `cwd` to spawned CLI agents).
