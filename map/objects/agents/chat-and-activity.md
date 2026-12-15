---
type: object
cluster: agents
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Per-agent ChatMessage transcript, ToolCallRecord timeline items, and live ActivityEntry log
entity: src/model/chat.rs
---

# Chat and Activity

Per-agent conversation history (`ChatMessage`), structured tool-call chips embedded in assistant messages (`ToolCallRecord`), and the live ephemeral activity feed (`ActivityEntry`).

## Why this shape

Embedding `tool_calls: Vec<ToolCallRecord>` directly on the streaming assistant `ChatMessage` keeps tool execution inline with the response that triggered it and serializes cleanly as a single JSON column in SQLite, while `ActivityEntry` stays an in-memory rolling log for the Status tab without bloating the database.

## Shape

- `MessageRole`: `User | Assistant | System | WorkflowHandoff` (`src/model/chat.rs:8-24`).
- `ToolCallStatus`: `Running | Completed | Failed | Blocked` (`src/model/chat.rs:27-32`).
- `ToolCallRecord`: `id`, `name`, `summary`, `station: StationKind`, `status: ToolCallStatus`, `started_at`, `finished_at` (`src/model/chat.rs:35-43`).
- `ChatMessage`: `id`, `agent_id`, `role`, `content`, `tool_calls`, `timestamp`, `streaming: bool` (`#[serde(default)]`, `src/model/chat.rs:46-69`).
- `ActivityEntry`: `timestamp`, `kind`, `detail`, `station: Option<StationKind>` (`src/model/chat.rs:72-77`).

## Connected to

- **owns:** `ToolCallRecord` items inside `ChatMessage`
- **owned-by:** [agent.md](agent.md) (`agent_id`), SQLite `messages` table (`ChatMessage` only)
- **joins:** [station-and-world-sim.md](../workspace/station-and-world-sim.md) (`StationKind` badge per tool call)
- **looks-like-but-is-not:** `ActivityEntry` is never persisted to SQLite (capped ring in `AgentLabApp.activities`); `ChatMessage` is persisted via `Store::upsert_message`.

## If you change this

- **Hits:** [sqlite-store.md](../runtime/sqlite-store.md) (`messages` table stores `tool_calls` as JSON), [app-shell.md](../ui/app-shell.md) (`drain_runtime_events`, `ensure_streaming_assistant_message`, `push_activity`), [panels-and-windows.md](../ui/panels-and-windows.md) (`show_chat_tab`, `show_status_tab`)
- **Does not hit:** [provider-adapters.md](../runtime/provider-adapters.md) (CLI adapters emit `RuntimeEvent`s, never construct `ChatMessage` directly)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | persists/clears `ChatMessage` rows |
| `AgentLabApp` (`src/app.rs`) | appends streaming deltas, tool updates, and `ActivityEntry` items |
| `agent_window.rs` (`src/ui/agent_window.rs`) | renders Chat and Status & Activity tabs |

## See

- Source: [src/model/chat.rs](../../../src/model/chat.rs)
- Tests: [tests/db_store.rs](../../../tests/db_store.rs)
