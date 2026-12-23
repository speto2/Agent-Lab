---
type: process
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Periodic and post-turn discovery of MCP servers, agy models/quotas, and Claude local/stream usage limits
consumes: [../objects/runtime/provider-adapters.md, ../objects/runtime/stream-protocol.md]
produces: [../objects/workspace/lab.md, ../objects/agents/usage-and-quotas.md, ../objects/runtime/sqlite-store.md]
---

# discover-and-poll-usage

Concurrently polls local `agy` and `claude` CLIs plus local config/history files to keep Lab MCP stations, model pickers, and subscription quota pills current.

## Input -> Movement -> Output

Input is a startup trigger, 60-second timer tick, manual top-bar `Refresh`, post-turn completion, or live `rate_limit_event` stream line. Movement runs `tokio::join!` across CLI discovery commands and `~/.claude/` / `~/.gemini/` filesystem reads, parses outputs via `protocol.rs`, and sends `DiscoveryUpdated` or `ClaudeRateLimitUpdated` to the UI thread. Output updates in-memory `agy_quota`, `agy_models`, `mcps`, `claude_stats`, and persists active `claude_rate_limits_json` in `app_settings`.

## Why this shape

Full MCP and model discovery (`agy mcp list`, `claude mcp list`, `agy models`) is slow enough to run every 60 seconds, whereas quota/usage (`spawn_usage_refresh`) runs right after every completed turn so quota bars reflect consumption immediately without clobbering already-discovered MCPs or models.

## Steps

1. Full discovery runs once at runtime startup, every 60 seconds, and on `RuntimeCommand::RefreshDiscovery` via `spawn_discovery` (called from `spawn_runtime`, `src/runtime/manager.rs`).
2. `spawn_discovery` executes 5 async probes in parallel (`tokio::join!`):
   - `fetch_agy_usage` -> `agy usage --json` -> `parse_agy_usage_json` (`src/runtime/agy.rs`, `src/runtime/protocol.rs`)
   - `fetch_agy_models` -> `agy models` -> `parse_agy_models_output` (`src/runtime/agy.rs`, `src/runtime/protocol.rs`)
   - `fetch_agy_mcps` -> `agy mcp list` + subdirs in `~/.gemini/antigravity-cli/mcp/` (`src/runtime/agy.rs`)
   - `fetch_claude_mcps` -> `claude mcp list` -> `parse_claude_mcp_list` (`src/runtime/claude.rs`, `src/runtime/protocol.rs`)
   - `read_claude_local_stats` -> prefers `~/.claude/history.jsonl`, enriches overlapping 7-day tool counts from `~/.claude/stats-cache.json` (`src/runtime/claude.rs`; `parse_claude_stats_json_as_of` and `parse_claude_history_jsonl_as_of` in `src/runtime/protocol.rs`)
3. Post-turn lightweight refresh calls `spawn_usage_refresh` (only `fetch_agy_usage` + `read_claude_local_stats`, leaving `agy_models` and `mcps` empty) (`src/runtime/manager.rs`).
4. During any turn, `rate_limit_event` stream lines parse via `parse_rate_limit_event` (`src/runtime/protocol.rs`) and emit `RuntimeEvent::ClaudeRateLimitUpdated`.
4b. Slash commands per agent (Claude and `agy`): a stream's `init` line yields `SlashCommandsDiscovered { from_cli: true }` when present; the chat composer's `RequestSlashCommands` (and every CLI list, for descriptions) triggers one `RuntimeCommand::ScanSlashCommands` folder scan per agent (`~/.claude` + Lab `.claude` for Claude; Lab `.agents`/`.agent`/`_agents`/`_agent`, `~/.gemini/config` and `~/.agents/skills` skills, enabled plugin skills and deprecated workflows for `agy`). Each scan carries a `scan_id` (`slash_scans` per agent) that the result echoes back. The app keeps a `SlashCatalog` per agent in memory (`slash_catalogs`), dropped when the agent's Lab, Lab root or provider changes and on delete; results for deleted agents, provider switches and scans whose `scan_id` is no longer current are ignored.
5. `AgentLabApp::drain_runtime_events` merges `DiscoveryUpdated` (ignoring empty `agy_models`/`mcps` so partial refreshes preserve them, attaching cached `claude_rate_limits` onto `claude_stats`) and persists unexpired `claude_rate_limits_json` in SQLite `app_settings` (`src/app/events.rs`).

## If you change this

- **Hits:** [provider-adapters.md](../objects/runtime/provider-adapters.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [usage-and-quotas.md](../objects/agents/usage-and-quotas.md), [top-bar-and-panels.md](../objects/ui/top-bar-and-panels.md) (`top_bar.rs`), [agent-window.md](../objects/ui/agent-window.md) (Usage tab), [tests/protocol_parsing.rs](../../tests/protocol_parsing.rs)
- **Does not hit:** [workflow.md](../objects/runtime/workflow.md) execution or [lab-link-and-conduit.md](../objects/workspace/lab-link-and-conduit.md)

## Surfaces

| Surface | Role |
|---|---|
| `agy` / `claude` CLIs | queried for usage, models, and MCP status |
| `~/.gemini/antigravity-cli/mcp/`, `~/.claude/history.jsonl`, `~/.claude/stats-cache.json` | read-only external local files |
| `app_settings` (`claude_rate_limits_json`) | persists live Claude rate-limit windows across restarts |

## See

- Objects: [usage-and-quotas.md](../objects/agents/usage-and-quotas.md), [provider-adapters.md](../objects/runtime/provider-adapters.md), [stream-protocol.md](../objects/runtime/stream-protocol.md), [runtime-manager.md](../objects/runtime/runtime-manager.md)
- Source: [src/runtime/manager.rs](../../src/runtime/manager.rs), [src/runtime/agy.rs](../../src/runtime/agy.rs), [src/runtime/claude.rs](../../src/runtime/claude.rs), [src/runtime/protocol.rs](../../src/runtime/protocol.rs)
- Tests: [tests/protocol_parsing.rs](../../tests/protocol_parsing.rs)
