---
type: object
cluster: agents
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Per-agent SQLite token stats, live agy quota snapshots, and Claude local/stream usage telemetry
entity: src/model/stats.rs
---

# Usage and Quotas

Three distinct telemetry models: per-agent accumulated token stats (`AgentUsageStats`), live Antigravity subscription quota buckets (`AgyQuotaSnapshot`), and Claude local activity plus stream rate-limit windows (`ClaudeUsageSnapshot`).

## Why this shape

`agy` and `claude` expose subscription limits completely differently: `agy` returns structured 5h/weekly quota buckets via `agy usage --json`, whereas `claude` provides local daily counts in `~/.claude/` files and emits live rate-limit utilization inside `stream-json` events. Keeping per-agent token accounting separate from provider-wide quota snapshots prevents conflating local counters with subscription windows.

## Shape

- `TurnUsage` & `AgentUsageStats` (`src/model/stats.rs`): per-agent `input_tokens`, `output_tokens`, `thinking_tokens`, `cache_read_tokens`, `total_turns`, `total_tool_calls`, `total_duration_secs`, `last_active`, `last_context_tokens` (migration v9); `TurnUsage` adds `#[serde(default)]` `cache_creation_tokens` and per-call `context_tokens`; `record_turn()` saturating-adds every turn and updates `last_context_tokens` when `context_tokens > 0`; `touch()` updates only `last_active` so failed/timed-out CLI turns count as activity without changing token or turn counts.
- Hermes reports session totals, not turn values: `TurnUsage::since(earlier)` gives the turn's share, or the reported value when any counter went down (the Hermes gateway restarted). `HermesSession` keeps those totals. Hermes has no thinking tokens, context size or subscription quota, and the Usage tab says so.
- `AgyQuotaSnapshot` -> `QuotaGroup` -> `QuotaBucket` (`src/model/stats.rs`): `remaining_fraction` guarded by `is_finite().clamp(0.0, 1.0)` to avoid NaN UI geometry.
- `ModelOption` (`src/model/stats.rs`): discovered/selectable `(id, label, provider)`.
- `ClaudeUsageSnapshot` (`src/model/stats.rs`): `prompts_today`, `sessions_today`, `prompts_7d`, `sessions_7d`, `recent_days: Vec<ClaudeDailyActivity>`, and `rate_limits: Vec<ClaudeRateLimitWindow>` (`active_rate_limits(now)` filters expired windows).

## Connected to

- **owns:** `QuotaGroup`/`QuotaBucket` (in `AgyQuotaSnapshot`), `ClaudeDailyActivity`/`ClaudeRateLimitWindow` (in `ClaudeUsageSnapshot`)
- **owned-by:** `Store` (`usage_stats` table for `AgentUsageStats`), `AgentLabApp` (in-memory provider snapshots)
- **joins:** [agent.md](agent.md) (`agent_id` key), [stream-protocol.md](../runtime/stream-protocol.md) (parsers populate all three structs)
- **looks-like-but-is-not:** `AgentUsageStats` is cumulative local SQLite history for one agent; it does not reset when `AgyQuotaSnapshot` or `ClaudeRateLimitWindow` windows reset.

## If you change this

- **Hits:** [stream-protocol.md](../runtime/stream-protocol.md) (`parse_usage_obj`, `parse_agy_usage_json`, `parse_claude_stats_json_as_of`, `parse_claude_history_jsonl_as_of`, `parse_rate_limit_event`), [sqlite-store.md](../runtime/sqlite-store.md) (`usage_stats` table), [top-bar-and-panels.md](../ui/top-bar-and-panels.md) (`show_top_bar`), [agent-window.md](../ui/agent-window.md) (`show_usage_tab`), [app-shell.md](../ui/app-shell.md) (merging `ClaudeRateLimitUpdated` into snapshot)
- **Does not hit:** [station-and-world-sim.md](../workspace/station-and-world-sim.md) or [world-canvas.md](../ui/world-canvas.md) (canvas never reads usage structs)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | persists `AgentUsageStats` per agent |
| `protocol.rs` / `agy.rs` / `claude.rs` | parses CLI JSON and `~/.claude/` files into snapshots |
| `top_bar.rs` / `agent_window.rs` | renders top-bar quota pills and Usage & Stats tab |

## See

- Source: [src/model/stats.rs](../../../src/model/stats.rs)
- Tests: [tests/protocol_parsing.rs](../../../tests/protocol_parsing.rs), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
