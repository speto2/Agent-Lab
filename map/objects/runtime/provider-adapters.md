---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Local CLI subprocess runners and discovery fetchers for agy and claude subscriptions
entity: src/runtime/agy.rs
---

# Provider Adapters

The two local CLI runners and discovery modules: `src/runtime/agy.rs` (`agy` CLI) and `src/runtime/claude.rs` (`claude` CLI).

## Why this shape

Agent Lab intentionally avoids API keys and SDK wrappers, driving the user's installed `agy` and `claude` binaries directly over stdio. Keeping each CLI's flag grammar, session-resume flags, and local discovery files in its own adapter isolates vendor CLI changes from the rest of the app.

## Shape

- **`agy` adapter (`src/runtime/agy.rs`):**
  - `build_agy_args` (`src/runtime/agy.rs:20-70`) builds the argument list; `run_agy_turn` (`src/runtime/agy.rs:72-304`) spawns it. Flags: `agy -p --output-format stream-json`, `--conversation <sid>`, `--model`, `--effort`, permission flags (`--mode plan|accept-edits|auto`, `--sandbox --mode auto`, or `--dangerously-skip-permissions`), `--add-dir`, and prepends `[System Persona & Instructions]` into the first turn prompt when `session_id.is_none()`.
  - Discovery (`src/runtime/agy.rs:306-354`): `agy usage --json`, `agy models`, `agy mcp list` plus plugin directories scanned from `~/.gemini/antigravity-cli/mcp/`.
- **`claude` adapter (`src/runtime/claude.rs`):**
  - `build_claude_args` (`src/runtime/claude.rs:21-87`) builds the argument list; `run_claude_turn` (`src/runtime/claude.rs:89-313`) spawns it. Flags: `claude -p --output-format stream-json --verbose --include-partial-messages`, `--resume <sid>`, `--model`, `--effort`, `--append-system-prompt`, permission flags (`--permission-mode plan|acceptEdits|auto`, Sandbox = `--settings CLAUDE_SANDBOX_SETTINGS --permission-mode auto` to match agy's `--sandbox --mode auto`, or `--dangerously-skip-permissions`), `--add-dir`. Not `--restricted`: that flag removes Bash/WebFetch instead of sandboxing them.
  - Discovery (`src/runtime/claude.rs:315-360`): `claude mcp list`, plus local stats preferring `~/.claude/history.jsonl` enriched with tool-call counts from `~/.claude/stats-cache.json`.
- Both adapters run inside `req.lab.root_path`, capture stderr in a separate task, support immediate `child.kill()` via `cancel_rx`, and emit `PermissionBlocked` if stream items or final error match `looks_like_permission_block()`.

## Connected to

- **owns:** CLI flag mapping, subprocess lifecycle, external `~/.claude/` and `~/.gemini/antigravity-cli/mcp/` reads
- **owned-by:** [runtime-manager.md](runtime-manager.md) (`TurnRunner`, `spawn_discovery`, `spawn_usage_refresh`)
- **joins:** [stream-protocol.md](stream-protocol.md), [agent.md](../agents/agent.md) (`Provider`, `PermissionMode`, `EffortLevel`)
- **looks-like-but-is-not:** Neither adapter writes to SQLite; `TurnRunner` handles session persistence and usage stat recording.

## If you change this

- **Hits:** [stream-protocol.md](stream-protocol.md) (if CLI output flags/schema change), [agent.md](../agents/agent.md) (if new `PermissionMode` or `EffortLevel` variants are added)
- **Does not hit:** [world-canvas.md](../ui/world-canvas.md), [sqlite-store.md](sqlite-store.md), [workflow.md](workflow.md) (workflows call `StepExecutor`, which delegates through `TurnRunner`)

## Surfaces

| Surface | Role |
|---|---|
| `agy` binary & `~/.gemini/antigravity-cli/mcp/` | spawned / scanned by `agy.rs` |
| `claude` binary, `~/.claude/history.jsonl`, `~/.claude/stats-cache.json` | spawned / read by `claude.rs` |
| `manager.rs` | invokes runners and discovery functions |

## See

- Source: [src/runtime/agy.rs](../../../src/runtime/agy.rs), [src/runtime/claude.rs](../../../src/runtime/claude.rs)
- Process: [run-agent-turn.md](../../processes/run-agent-turn.md), [discover-and-poll-usage.md](../../processes/discover-and-poll-usage.md)
