---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: TurnRequest/Outcome, RuntimeEvent bus, stream-json/discovery parsers, and tool-to-station classifier
entity: src/runtime/protocol.rs
---

# Stream Protocol

The shared runtime contract (`TurnRequest`, `TurnOutcome`, `RuntimeEvent`, `ParsedStreamItem`), NDJSON `stream-json` parser, discovery output parsers, and `classify_tool_station()` router.

## Why this shape

Both `agy` and `claude` emit variations of NDJSON `stream-json` and plain-text/JSON discovery output. Concentrating all pure parsing and station classification in `src/runtime/protocol.rs` keeps subprocess orchestration thin and makes every parser unit-testable without spawning real CLIs.

## Shape

- `SessionPolicy` (`src/runtime/protocol.rs`): `idle_reset_secs` (0 = off, default 300), `min_context_tokens` (default 30_000), `auto_compact_tokens` (0 = off, default 400_000).
- `TurnId` (`src/runtime/protocol.rs`): process-wide number that only goes up; `TurnId::fresh()` is taken by `start_turn` and by each workflow step.
- `TurnRequest` (`src/runtime/protocol.rs`): `turn_id`, `agent`, `lab`, `linked_dirs`, `prompt` (what the CLI gets), `user_prompt` (the text as typed, offered again by "Approve once"; empty for workflow steps and terminals), `permission_override`, `timeout_secs`, `is_workflow`, `behavior_reminder`, `worker_reminder`, `raw_prompt` (bypasses `agy` persona/reminder prompt wrapping for slash commands), `force_system_prompt`, `auto_compact_window: Option<u64>`, `browser_mcp: Option<BrowserMcp>` (populated only when `agent.browser_access == BrowserAccess::Attach`), `capability_limits: Option<CapabilityLimits>` (what the agent's profile switches off; read only by the Claude adapter), `task_session: Option<TaskSession>` (`Fresh` / `Continue` from overseer `SendTask`, `None` for idle rule), `hermes: Option<HermesLaunch>` (filled by `TurnRunner` for Hermes only). `extra_dirs_dedup()` combines `lab.extra_dirs + linked_dirs + agent.extra_dirs`, filtering out `lab.root_path` and non-existent paths.
- `TurnOutcome` (`src/runtime/protocol.rs`): `final_text`, `session_id`, `usage`, `duration_secs`, `permission_blocked`.
- `RuntimeEvent` (`src/runtime/protocol.rs`): 29 variants. Those that belong to a turn also carry its `turn_id` (`runtime_event_turn` in `src/app.rs`); the rest are agent-wide or global. They carry streaming text, tool lifecycle, `ToolDenied { agent_id, turn_id, call_id, reason }` (a refused Hermes command: marks the call `Blocked`, never asks for approval), `HermesTurnLost { agent_id, turn_id }` (the turn may still run in the Hermes gateway), `SubAgentSpawned { agent_id, key, label, kind, background }`, session binding, `SessionReset { agent_id, turn_id, reason: SessionResetReason }` (`Idle { secs }`, `NewTask` or `SettingsChanged`), `SessionCompacted { agent_id, before, after: Option<u64> }`, permission blocks, turn completion/failure (`TurnFailed` carries `cli_started: bool`), discovery updates, Claude rate-limit windows, workflow runs, handoff packets, Lab git statuses, `FolderListed { lab_id, path, result }` (folder tree panel listing, carrying `Result<FolderListing, ListError>`), `RevealFailed { path, message }` (external file manager reveal failure), `SlashCommandsDiscovered { agent_id, commands, from_cli }`, `CapabilitiesDiscovered { found, rule_mentions }` (`rule_mentions` is `Some` only for a folder scan that could read the global `CLAUDE.md`), `AgyBrowserRegistered(Result<String, String>)`, and live CDP watch control events (`BrowserTargets`, `BrowserStatus`, `BrowserTargetClosed { target_id }`, `BrowserDecodeError { target_id, message }`). Decoded screencast frames bypass the unbounded `RuntimeEvent` channel via `LatestBrowserFrameSlot` on `RuntimeHandle`.
- `SubAgentSpawn` and `extract_subagent_spawns(call_id, tool_name, args)` (`src/runtime/protocol.rs`): detects Claude `Agent`/`Task` tool calls (case-insensitive), extracting `key` (`call_id`), `label` (`description` -> `subagent_type` -> `"sub-agent"`), `kind`, and `background` (`run_in_background`).
- `classify_tool_station()` (`src/runtime/protocol.rs`): priority order is (0) Skill invocations, (1) MCP tools (`call_mcp_tool`, `mcp__*`, `mcp_*`, `server:tool`) — browser MCP servers (`labbrowser`, `chrome-devtools`, `playwright`, `claude-in-chrome`) classify to `StationKind::ToolBrowser` BEFORE generic `StationKind::Mcp(..)`, (2) Git commands, (3) Terminal/shell, (4) Web/browser/HTTP (`ToolWeb`), (5) File tools -> longest matching folder via `find_matching_folder()` (`src/runtime/protocol.rs`; component-wise `Path::starts_with`, so `/work/app2` does not match `/work/app`; only relative paths fall back to the root folder), fallback `ToolCode`.
- `parse_stream_json_line()` (`src/runtime/protocol.rs`): handles Claude (`system` init -> `ParsedStreamItem::SlashCommands` via `slash::commands_from_init` and `ParsedStreamItem::Capabilities` via `capabilities::catalog_from_init`, `stream_event`, `assistant` -> emits `ParsedStreamItem::ContextTokens`, `user` tool_result -> emits `ParsedStreamItem::SubAgentBackgrounded` before `ToolResult` when `tool_use_result.isAsync` or `status == "async_launched"`, `rate_limit_event`, `result`) and `agy` (`{"event":"init"|"step_update"|"result"|"error"}` envelopes with nested `init`/`step_update`/`result` payloads — forwarding `init` `slash_commands`/`skills` if present, emitting `ParsedStreamItem::SubAgents` when `subagent_info.subagents` is non-empty keyed by `step-{step_index}:{index}`, and emitting `ContextTokens` on `DONE` `step_update` with `usage` — plus legacy flat `tool_call`/`text_delta`/untyped final envelopes). `parse_usage_obj` also reads `cache_creation_input_tokens`.
- `strip_host_hook_env()` (`src/runtime/protocol.rs`): strips inherited `ORCA_*`, `ANTIGRAVITY_SOURCE_METADATA`, and Orca `CLAUDE_CODE_PLUGIN_DIRS` env vars from spawned CLI processes so host-IDE status hooks/notifications do not fire on Agent Lab turns.
- Subprocess helpers: `DISCOVERY_TIMEOUT` (`src/runtime/protocol.rs`), `run_discovery_command` (`src/runtime/protocol.rs`; timeout + `kill_on_drop`), `read_line_lossy` (`src/runtime/protocol.rs`; cancel-safe inside `select!`, keeps the partial-line buffer, lossy UTF-8).
- Slash commands (`src/runtime/slash.rs`): `SlashCommandInfo`, `SlashCatalog::merged` (init list is authoritative for names; folder scan fills descriptions), `slash_invocation` (first word is a known command, or command-shaped when none known, so paths stay plain text), `builtin_slash_commands` (per-provider built-ins accepted before the CLI list arrives), `composer_query`/`filter_commands` for the composer list, `scan_claude_commands` (`<lab>/.claude` then `~/.claude`, `skills/*/SKILL.md` + `commands/*.md` frontmatter), and `scan_agy_commands` (`<lab>/{.agents,.agent,_agents,_agent}` then `~/.gemini/config` then `~/.agents/skills`; `skills/*/SKILL.md`, enabled `plugins/*/skills/*/SKILL.md` respecting `plugin.json` `disabled` and `config.json` `plugins.<dir>.enabled`, and deprecated `workflows/*.md` / `global_workflows/*.md`). Frontmatter parsing skips a UTF-8 BOM and joins multi-line plain scalars; command file stems must be command-shaped. `SlashCommandsDiscovered.scan_id` echoes the folder scan it answers (`None` for a CLI list).
- Capability discovery (`src/runtime/capabilities.rs`): `catalog_from_init` (skills, sub-agents, MCP servers and plugins of an init line, without `@builtin` and `@inline` plugins), `scan_capabilities` (skills, commands and `agents/*.md` frontmatter names in `~/.claude` and each Lab's `.claude`), `read_rule_mentions` (`src/runtime/capabilities/rule_mentions.rs`: names in backticks or bold in `~/.claude/CLAUDE.md`, `~/.claude/rules/**/*.md`, and each Lab's `CLAUDE.md`, `AGENTS.md` and `.claude/rules/`; a rule with `paths:` counts only when a Lab has a matching file, or when the walk stops at `MAX_WALKED_ENTRIES_PER_LAB`), and `load_capability_state(store)`, which falls back to Full, logs, and fills `CapabilityState::load_problems` when something cannot be loaded.
- `parse_hermes_stream_line()` (`src/runtime/hermes.rs`): the separate parser for Hermes events (`text`, `tool_use`, `tool_result`, `result`). `ParsedStreamItem::MissedText` comes only from it: with `replay_gap`, `missing_text` adds what the stream left out.
- Discovery parsers (`src/runtime/protocol.rs`): `parse_agy_usage_json` (tolerates banner lines), `parse_agy_models_output`, `parse_agy_mcp_list`, `parse_claude_mcp_list`, `parse_claude_stats_json_as_of`, `parse_claude_history_jsonl_as_of`.

## Connected to

- **owns:** `TurnRequest`, `TurnOutcome`, `RuntimeEvent`, `ParsedStreamItem`, all pure parsers
- **owned-by:** `runtime` module
- **joins:** [provider-adapters.md](provider-adapters.md), [station-and-world-sim.md](../workspace/station-and-world-sim.md) (`StationKind`), [usage-and-quotas.md](../agents/usage-and-quotas.md)
- **looks-like-but-is-not:** `ParsedStreamItem` is internal between `protocol.rs` and `agy.rs`/`claude.rs`; UI code only consumes `RuntimeEvent`.

## If you change this

- **Hits:** [provider-adapters.md](provider-adapters.md) (consumes `ParsedStreamItem`, emits `RuntimeEvent`), [app-shell.md](../ui/app-shell.md) (matches every `RuntimeEvent`), [tests/protocol_parsing.rs](../../../tests/protocol_parsing.rs)
- **Does not hit:** [sqlite-store.md](sqlite-store.md) (`RuntimeEvent` and `ParsedStreamItem` are never persisted directly)

## Surfaces

| Surface | Role |
|---|---|
| `agy.rs` / `claude.rs` | calls stream & discovery parsers and station classifier |
| `manager.rs` / `scheduler.rs` / `app.rs` | passes `TurnRequest` and `RuntimeEvent` |
| `tests/protocol_parsing.rs` | exercises all parsers and station routing |

## See

- Source: [src/runtime/protocol.rs](../../../src/runtime/protocol.rs), [src/runtime/capabilities.rs](../../../src/runtime/capabilities.rs), [src/runtime/capabilities/rule_mentions.rs](../../../src/runtime/capabilities/rule_mentions.rs)
- Tests: [tests/protocol_parsing.rs](../../../tests/protocol_parsing.rs)
