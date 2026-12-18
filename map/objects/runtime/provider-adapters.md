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
  - `build_agy_args` (`src/runtime/agy.rs:22-82`) builds the argument list; `run_agy_turn` (`src/runtime/agy.rs`) spawns it. Model/effort/mode/`--add-dir` come from `agy_session_flags`, shared with `build_agy_interactive_args` for the Terminal tab. Flags: `agy --output-format stream-json`, `--conversation <sid>`, `--model`, `--effort`, permission flags (`--mode plan|accept-edits|auto`, `--sandbox --mode auto`, or `--dangerously-skip-permissions`), `--add-dir`, and `-p <prompt>` (prepending `[System Persona & Instructions]` on first turns — or when `req.force_system_prompt` is set after a first-turn slash command — and `[Active Role & Personality]`/`[Agent Lab]` on resumed turns unless `req.raw_prompt` is true for slash commands). Forwards any `ParsedStreamItem::SlashCommands` as `RuntimeEvent::SlashCommandsDiscovered { from_cli: true }`, and tracks per-step `ParsedStreamItem::ContextTokens` (`input_tokens + cache_read_tokens` from the last `DONE` `step_update`) into `TurnOutcome.usage.context_tokens`.
  - Discovery (`src/runtime/agy.rs:356-399`): `agy usage --json`, `agy models`, `agy mcp list` plus plugin directories scanned from `~/.gemini/antigravity-cli/mcp/`.
- **`claude` adapter (`src/runtime/claude.rs`):**
  - `build_claude_args` (`src/runtime/claude.rs:25-44`) builds the argument list; `run_claude_turn` (`src/runtime/claude.rs`) spawns it. Sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` when `req.auto_compact_window` is `Some(n)` with `n >= 100_000`. Tracks per-call `ParsedStreamItem::ContextTokens` from the last `assistant` event's `usage` into `TurnOutcome.usage.context_tokens`. Model/effort/persona/permission/`--add-dir` come from `claude_session_flags` (`src/runtime/claude.rs:74`), shared with `build_claude_interactive_args` (`src/runtime/claude.rs:51`) for the Terminal tab. Flags: `claude -p --output-format stream-json --verbose --include-partial-messages`, `--resume <sid>`, `--model`, `--effort`, `--append-system-prompt`, permission flags (`--permission-mode plan|acceptEdits|auto`, Sandbox = `--settings CLAUDE_SANDBOX_SETTINGS --permission-mode auto` to match agy's `--sandbox --mode auto`, or `--dangerously-skip-permissions`), `--add-dir`. Not `--restricted`: that flag removes Bash/WebFetch instead of sandboxing them.
  - Forwards the init line's `ParsedStreamItem::SlashCommands` as `RuntimeEvent::SlashCommandsDiscovered { from_cli: true }`. `claude -p` expands a leading `/skill args` itself; the adapter passes the prompt unchanged.
  - Discovery (`src/runtime/claude.rs:375-421`): `claude mcp list`, plus local stats preferring `~/.claude/history.jsonl` enriched with tool-call counts from `~/.claude/stats-cache.json`.
- Both adapters run inside `req.lab.root_path`, strip inherited host-IDE hook env vars (`ORCA_*`, etc.) via `strip_host_hook_env()`, capture stderr in a separate task, support immediate `child.kill()` via `cancel_rx`, and emit `PermissionBlocked` if stream items or final error match `looks_like_permission_block()`.
- Process hygiene: turn and discovery children use `kill_on_drop(true)`, so a manager timeout or app exit kills the CLI; stdout is read with `read_line_lossy` (invalid UTF-8 is replaced, not fatal) and a real read error calls `start_kill()` before `wait()`. Discovery commands go through `run_discovery_command` with `DISCOVERY_TIMEOUT` (30s).
- Tool dedupe: a per-turn `seen_tools` map (call id -> summary, station) counts each call id once; `ToolStarted` is re-emitted for the same id only when summary or station changed (Claude's empty-input `content_block_start` is refined by the full `assistant` message). The fallback id `"call"` is always treated as new.

## Connected to

- **owns:** CLI flag mapping, subprocess lifecycle, external `~/.claude/` and `~/.gemini/antigravity-cli/mcp/` reads
- **owned-by:** [runtime-manager.md](runtime-manager.md) (`TurnRunner`, `spawn_discovery`, `spawn_usage_refresh`)
- **joins:** [stream-protocol.md](stream-protocol.md), [agent.md](../agents/agent.md) (`Provider`, `PermissionMode`, `EffortLevel`)
- **looks-like-but-is-not:** Neither adapter writes to SQLite; `TurnRunner` handles session persistence and usage stat recording.

## If you change this

- **Hits:** [interactive-terminal.md](interactive-terminal.md) (session flags are shared with the interactive builders), [stream-protocol.md](stream-protocol.md) (if CLI output flags/schema change), [agent.md](../agents/agent.md) (if new `PermissionMode` or `EffortLevel` variants are added)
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
