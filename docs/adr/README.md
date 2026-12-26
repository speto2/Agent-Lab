# Architecture Decision Records

Non-obvious architectural and behavioral decisions extracted from code comments and design choices in Agent Lab.

| ADR | Title | Area |
|---|---|---|
| [0001](0001-sqlite-schema-migrations.md) | Append-only SQLite schema migrations via `PRAGMA user_version` | `src/db/store.rs` |
| [0002](0002-overseer-hierarchy-and-startup-invariants.md) | Overseer hierarchy, startup ordering, and derived conduits | `src/main.rs`, `src/db/store.rs`, `src/model/lab.rs`, `src/sim/world.rs` |
| [0003](0003-agent-memory-retention-and-legacy-import.md) | Agent memory auto-pruning scope and legacy file migration | `src/db/store.rs`, `src/model/agent.rs` |
| [0004](0004-agy-deferred-persona-header.md) | Deferred `[System Persona & Instructions]` header for `agy` | `src/db/store.rs` |
| [0005](0005-fixed-ring-agent-layout-and-station-resolution.md) | Fixed concentric ring layout and station resolution | `src/sim/world.rs`, `src/model/chat.rs` |
| [0006](0006-browser-watcher-frame-coalescing-and-single-active-tab.md) | Browser watcher frame coalescing and single-active watch tab | `src/runtime/cdp.rs`, `src/runtime/manager.rs`, `src/ui/browser_view.rs`, `src/app.rs` |
| [0007](0007-local-time-cron-and-startup-resync.md) | Local-time cron matching and startup resync | `src/runtime/scheduler.rs`, `src/main.rs` |
| [0008](0008-remote-web-access.md) | Remote web access, device pairing and accepted port risk | `src/remote/`, `src/app/remote.rs`, `src/app/turns.rs` |
| [0009](0009-capability-profiles.md) | Capability profiles, one `--settings` flag and the fail-open catalog | `src/model/capability.rs`, `src/runtime/claude.rs`, `src/runtime/capabilities.rs` |
| [0010](0010-task-session-choice.md) | Per-task session choice and failed-turn activity | `src/model/agent.rs`, `src/model/stats.rs`, `src/runtime/manager.rs`, `src/overseer/` |
