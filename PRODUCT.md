# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Solo developer orchestrating multiple local `agy` (Google Antigravity) and `claude` (Claude Code) CLI agents simultaneously during long coding and overnight Night Shift sessions on a Linux desktop.

## Product Purpose

Agent Lab is a native Linux desktop multi-agent workspace harness (`eframe`/`egui`, `tokio`, `rusqlite`) that gives a solo developer spatial visibility and direct control over concurrent local AI coding agents without API keys or a web browser. Success means being able to monitor agent locations, tool usage, MCP health, cross-lab handoffs, and quota consumption at a glance during extended sessions without eye strain.

## Positioning

A local-first, subscription-native spatial floorplan for CLI agents: instead of juggling opaque terminal tabs, each project workspace is a draggable, resizable Lab room with physical stations (Folders, MCP services, Tool workbenches), moving agent avatars, animated cross-lab handoff conduits, and floating chat/inspector windows backed by SQLite.

## Operating Context

- Long-duration solo coding sessions and overnight Night Shift scheduled workflows on a Linux desktop.
- Direct integration with local `agy` and `claude` CLIs on `PATH`, reading local MCP configs and usage/quota files (`~/.gemini/antigravity-cli/mcp/`, `~/.claude/history.jsonl`, `~/.claude/stats-cache.json`).
- All Labs, Agents, chat transcripts, usage stats, workflows, run history, and app settings persisted locally in SQLite.

## Capabilities and Constraints

- **Stack**: Native Rust desktop app (`eframe`/`egui`, `tokio`, `rusqlite`). Not a web app; all rendering uses `egui` widgets and custom `egui::Painter` canvas drawing.
- **Core features to preserve**: Zoomable 2D multi-lab canvas with pan/zoom and minimap; Lab rooms with Folder/MCP/Tool stations; moving agent avatars with status pills and tether beams; floating draggable agent windows (Chat, Status & Activity, Usage & Stats, Config); cross-lab visual conduits with animated handoff packets; Workflows & Night Shift scheduler; Top Bar, Left Sidebar, and Lab/Agent/Link dialogs.
- **Persistence constraint**: `Store::init_schema()` creates the baseline tables, then applies append-only `MIGRATIONS` tracked by `PRAGMA user_version`; new settings should use the existing `app_settings` key-value table, and table changes need a new migration.
- **Theme configurability**: Default theme must be void black main window/panes with a terminal green canvas grid and comfortable, non-glaring legible text; theme/color settings must be user-configurable in the UI and persisted in SQLite.

## Brand Commitments

- Name: **Agent Lab**
- Binding default aesthetic constraints from owner:
  - Main window and pane backgrounds: **void black** by default.
  - Main window background canvas grid: **terminal green** by default.
  - Text colors: clearly visible and legible without being too bright or glaring during long sessions.

## Evidence on Hand

- Working Rust codebase in `src/` (`model/`, `db/`, `runtime/`, `sim/`, `ui/`, `app.rs`) and integration tests in `tests/` (`db_store.rs`, `protocol_parsing.rs`, `ui_rendering.rs`, `workflow_engine.rs`).
- System map in `map/`.

## Product Principles

1. **Spatial clarity over tab sprawl**: Every running agent's project, active tool/MCP, and handoff state should be readable at a glance on the 2D floorplan.
2. **Sustained-session ergonomics**: Visual contrast must stay legible for hours without harsh glare or fatiguing pure-white text on black.
3. **Functional layout stability**: Visual craft elevates scannability and polish without disrupting established workspace geometry or muscle memory.
4. **Local-first durability**: User preferences (including theme settings) and workspace state persist cleanly in local SQLite.
