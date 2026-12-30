---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Local CLI subprocess runners for agy, claude and hermes, and discovery fetchers for agy and claude
entity: src/runtime/agy.rs
---

# Provider Adapters

The local CLI runners and discovery modules: `src/runtime/agy.rs` (`agy` CLI), `src/runtime/claude.rs` (`claude` CLI) and `src/runtime/hermes.rs` (`hermes` CLI, no discovery).

## Why this shape

Agent Lab intentionally avoids API keys and SDK wrappers, driving the user's installed `agy` and `claude` binaries directly over stdio. Keeping each CLI's flag grammar, session-resume flags, and local discovery files in its own adapter isolates vendor CLI changes from the rest of the app.

## Shape

- **`agy` adapter (`src/runtime/agy.rs`):**
  - `build_agy_args` (`src/runtime/agy.rs`) builds the argument list; `run_agy_turn_with` (`src/runtime/agy.rs`) prepares/resets the per-agent profile folder (`prepare_agy_profile_dir`, failing open with `RuntimeEvent::TurnWarning` on error) when `capability_limits` has plugin/skill excludes, runs `preflight_browser` whenever `agent.browser_access == BrowserAccess::Attach` and `browser_mcp` is set (including `raw_prompt` slash commands; runtime auto-compact sets `browser_mcp = None`), then spawns `agy`. Model/effort/mode/`--add-dir`/profile folder/merged `--settings` come from `agy_session_flags`, shared with `build_agy_interactive_args` for the Terminal tab. Exactly one `--settings` flag is emitted via composable `agy_permission_denies` + `agy_settings_json`: `BrowserAccess::Off` always includes `mcp(labbrowser/*)` (blocking `labbrowser` even under `--dangerously-skip-permissions`), merged with any profile-denied MCP servers (`mcp(<server>/*)` or qualified `mcp(<plugin>_<server>/*)`). Flags: `agy --output-format stream-json`, `--conversation <sid>`, `--model`, `--effort`, permission flags (`--mode plan|accept-edits|auto`, `--sandbox --mode auto`, or `--dangerously-skip-permissions`), `--add-dir` (including optional `req.agy_profile_dir`), optional `--settings`, and `-p <prompt>` (prepending `[System Persona & Instructions]` on first turns — or when `req.force_system_prompt` is set after a first-turn slash command — and `[Active Role & Personality]`/`[Agent Lab]` on resumed turns unless `req.raw_prompt` is true for slash commands). Forwards any `ParsedStreamItem::SlashCommands` as `RuntimeEvent::SlashCommandsDiscovered { from_cli: true }`, and tracks per-step `ParsedStreamItem::ContextTokens` (`input_tokens + cache_read_tokens` from the last `DONE` `step_update`) into `TurnOutcome.usage.context_tokens`.
  - Discovery (`src/runtime/agy.rs`): `agy usage --json`, `agy models`, `agy plugin list --json` (`fetch_agy_plugins`), `agy mcp list` plus plugin directories scanned from `~/.gemini/antigravity-cli/mcp/`.
- **`claude` adapter (`src/runtime/claude.rs`):**
  - `build_claude_args` (`src/runtime/claude.rs`) builds the argument list (ending with `-- <prompt>` so variadic flags like `--mcp-config`, `--allowedTools`, and `--add-dir` never consume the prompt); `run_claude_turn` (`src/runtime/claude.rs`) runs `preflight_browser` when `agent.browser_access == BrowserAccess::Attach` and `browser_mcp` is set then spawns `claude`. Sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` when `req.auto_compact_window` is `Some(n)` with `n >= 100_000`. Tracks per-call `ParsedStreamItem::ContextTokens` from the last `assistant` event's `usage` into `TurnOutcome.usage.context_tokens`. Model/effort/persona/permission/`--add-dir`/browser MCP flags come from `claude_session_flags` (`src/runtime/claude.rs`), shared with `build_claude_interactive_args` for the Terminal tab. Defense-in-depth: `claude_session_flags` emits `--mcp-config <json>`, `--allowedTools mcp__labbrowser` (without `--strict-mcp-config`), and the `new_page`/`isolatedContext` browser hint only when `agent.browser_access == BrowserAccess::Attach`, `req.browser_mcp` is `Some`, and the CDP host passes loopback validation (`labbrowser` runs pinned `npx -y chrome-devtools-mcp@1.17.0 --browser-url=http://<host>:<port> --no-usage-statistics --no-performance-crux`). Flags: `claude -p --output-format stream-json --verbose --include-partial-messages`, `--resume <sid>`, `--model`, `--effort`, `--append-system-prompt`, permission flags (`--permission-mode plan|acceptEdits|auto`, Sandbox = `--settings` with `CLAUDE_SANDBOX_SETTINGS` plus `--permission-mode auto` to match agy's `--sandbox --mode auto`, or `--dangerously-skip-permissions`), `--add-dir`, optional `--mcp-config`/`--allowedTools`, `-- <prompt>`. Not `--restricted`: that flag removes Bash/WebFetch instead of sandboxing them.
  - Exactly one `--settings` flag: `claude` uses only the last one, so a second flag would silently drop the sandbox. `claude_settings_json(sandbox, limits)` (`src/runtime/claude.rs`) is the only producer and merges the sandbox with `TurnRequest.capability_limits`: `skillOverrides` (`user-invocable-only`), `permissions.deny` (`Agent(name)`), `enabledPlugins` (`false`), `deniedMcpServers`, and `disableClaudeAiConnectors` when the profile selects no claude.ai connector and at least one is known. Without limits the arguments are the same as before profiles existed. `agy` ignores the limits.
- **`hermes` adapter (`src/runtime/hermes.rs`):** checked against the source and live results of Hermes `1.1.2` (`HERMES_TESTED_VERSION`); another version gives one `TurnWarning` per app run.
  - `HermesLaunch` is what a session is created with: provider name (`AppSettings.hermes_provider`), model, effort, `--yolo` (Bypass only) and folder. Hermes refuses to resume with other values, so `build_hermes_args` always repeats all of them: `chat [--resume <sid>] --provider <p> -m <m> --reasoning <e> [--yolo] --format stream-json --in <dir> --query-file -`. The prompt goes to stdin (`hermes_prompt`: same headers as `agy` through `agy::prompt_with_headers`, plus a `[Folders]` list). Never pass `--source` (it switches off the automatic stop) or `--api-key`.
  - Session ID: `init` carries an empty one. It is read live from the stderr line `Session: <id>`; the ID in `result` is newer and wins.
  - `turn_failure`: an error or non-zero exit code in `result`, a non-zero process exit, or no `result` at all fails the turn, even after streamed text. Hermes turns never emit `PermissionBlocked`; a refused command (`"status": "blocked"`) becomes `ToolDenied`.
  - Stop (`stop_turn` in `src/runtime/turn.rs`): SIGINT, up to 2 s to exit and report its session ID, then SIGKILL. The gateway interrupts a turn only once it runs, so the SIGINT waits until the first `text`/`tool_use` or 1 s after `Session:` (`HERMES_SETTLE_TIME`), whichever is first. Tests change that second through `HermesLaunch.settle_time`, which is neither saved nor a user setting. Without `Session:` it waits up to 10 s. `accept_interrupts` resets SIGINT to its default in the Hermes child only, because an ignored SIGINT would be inherited from whatever started Agent Lab. The agent's turn slot stays held until the CLI has exited. When Hermes could not be stopped by that rule (no `Session:` in time, or it died within that second), a `TurnWarning` says `HERMES_STOP_UNCERTAIN`. The 1 s comes from a few live runs on an idle server with the model loaded: it makes a missed stop unlikely, not impossible.
  - `HERMES_YOLO_MODE` and `HERMES_ACCEPT_HOOKS` are removed from the child, because they would switch approvals off behind the shown permission mode. The API key is never read or passed.
  - `HermesTurnLost` (`report_lost_turn` in `src/runtime/turn.rs`): sent when the CLI is gone but the gateway may still run the turn, that is after `Session:` and without a sign that it ended or was interrupted. Hermes prints `Session:` before it submits the prompt, so without that line nothing runs.
  - Text: blank lines before the first text of a reply are dropped. A `write_file` result has no output or error field, so `written_file` shows "Wrote N bytes to <path>".
  - `src/runtime/hermes_server.rs`: `model_state(address, model)` reads `GET /health` of `AppSettings.hermes_server` over plain HTTP, without a key, and returns `NotLoaded`, `Loading`, `Ready` or `Unknown`. `server_endpoint` accepts only `http://host[:port]` with nothing or `/v1` behind it. A user name, `?`, `#`, another path or https is refused with a reason that never repeats the address. `/v1/models` needs a key, so Agent Lab knows neither the context size nor whether other programs use the server.
- **Browser helper (`src/runtime/browser.rs`):** re-exports `BROWSER_MCP_NAME = "labbrowser"` (defined in `src/model/agent.rs`), defines `CHROME_DEVTOOLS_MCP_VERSION = "1.17.0"`, `validate_loopback_host` (strictly restricts CDP host to `127.0.0.1`, `::1`, or `localhost`, failing closed on `0.0.0.0` and any non-loopback address), `BrowserMcp`, `claude_mcp_config_json`, `AGY_DENY_BROWSER_SETTINGS`, `chrome_launch_command` (always loopback-only with a dedicated `--user-data-dir` and POSIX single-quote escaping via `terminal::shell_quote`), `agy_register_args` / `run_agy_register` (explicit Settings button only, writing `~/.gemini/config/mcp_config.json` via `agy mcp add`), `npx_on_path`, `endpoint_reachable`, `preflight_browser`, and `preflight_terminal_browser`.
  - Forwards the init line's `ParsedStreamItem::SlashCommands` as `RuntimeEvent::SlashCommandsDiscovered { from_cli: true }`. `claude -p` expands a leading `/skill args` itself; the adapter passes the prompt unchanged.
  - Discovery (`src/runtime/claude.rs`): `claude mcp list`, plus local stats preferring `~/.claude/history.jsonl` enriched with tool-call counts from `~/.claude/stats-cache.json`.
- **Shared turn runner (`src/runtime/turn.rs`):** `run_agy_turn`, `run_claude_turn` and `run_hermes_turn` only build the command; `run_cli_turn` does the browser preflight, spawn, optional stdin text, stream loop, cancellation and `TurnOutcome`. Put behavior the CLIs share there, once.
- All adapters run inside `req.lab.root_path`, strip inherited host-IDE hook env vars (`ORCA_*`, etc.) via `strip_host_hook_env()`, set `GIT_OPTIONAL_LOCKS=0` via `apply_cli_env_overrides()` / `CLI_ENV_OVERRIDES` (also applied to `run_discovery_command`, `TerminalSession::spawn`, and `run_agy_register_with`), capture stderr in a separate task, support immediate `child.kill()` via `cancel_rx` (Hermes: SIGINT first), and (except Hermes) emit `PermissionBlocked` if stream items or final error match `looks_like_permission_block()`.
- Process hygiene: turn and discovery children use `kill_on_drop(true)`, so app exit kills the CLI; a cancel or manager timeout kills it and waits for its exit; stdout is read with `read_line_lossy` (invalid UTF-8 is replaced, not fatal) and a real read error calls `start_kill()` before `wait()`. Discovery commands go through `run_discovery_command` with `DISCOVERY_TIMEOUT` (30s).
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
| `hermes` binary | spawned by `hermes.rs`; it reads its own `~/.hermes` settings and key, Agent Lab does not |
| `manager.rs` | invokes runners and discovery functions |

## See

- Source: [src/runtime/agy.rs](../../../src/runtime/agy.rs), [src/runtime/claude.rs](../../../src/runtime/claude.rs), [src/runtime/hermes.rs](../../../src/runtime/hermes.rs), [src/runtime/hermes_server.rs](../../../src/runtime/hermes_server.rs), [src/runtime/browser.rs](../../../src/runtime/browser.rs)
- Tests: [tests/hermes_turns.rs](../../../tests/hermes_turns.rs) (fake `hermes` in [tests/fixtures/fake_hermes.sh](../../../tests/fixtures/fake_hermes.sh))
- Process: [run-agent-turn.md](../../processes/run-agent-turn.md), [discover-and-poll-usage.md](../../processes/discover-and-poll-usage.md)
