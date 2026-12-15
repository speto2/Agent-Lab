# Agent Lab

A native Linux desktop multi-agent workspace harness written in **Rust (`eframe`/`egui`)**, running strictly on your local **Google Antigravity (`agy`)** and **Claude Code (`claude`)** subscriptions (no API keys, no web browser).

## Features
- **Zoomable 2D Multi-Lab Canvas**: Each project/workspace is a draggable, resizable **Lab** room on a dark blueprint floorplan with pan/zoom and a bottom-right minimap.
- **Visual Lab Stations**:
  - **Folders**: Primary workspace root + `--add-dir` extra folders + shared linked Lab folders.
  - **MCPs & Services**: Live-discovered from `agy mcp list`, Antigravity plugin MCPs, and `claude mcp list` with real-time health status dots.
  - **Tool Workbenches**: Code, Shell, Web, Git, Thinking Desk, and Idle Lounge.
- **Moving Agent Avatars**: Agents smoothly walk to the exact Folder, MCP service, or Tool workbench they are actively using, with live status pills and tether beams.
- **Floating Inspector & Chat Windows**: Click any avatar to open its draggable window with **Chat**, **Status & Activity**, **Usage & Stats** (including live `agy` 5h/weekly quota bars and Claude local stats), and **Config** tabs.
- **Cross-Lab Visual Conduits**: Automatically visualizes Shared Folders, Manual Lab Links, and Multi-Agent Workflow Handoffs between Labs, with animated data packets traveling across conduits during handoffs.
- **Workflows & Night Shift Scheduler**: One-click tasks, interval & 5-field cron schedules, and chained multi-agent handoffs (`{{input}}`, `{{prev.output}}`, `{{step.N.output}}`).

## Quick Start
```bash
# Development run
cargo run

# Release build
cargo build --release
./target/release/agent-lab
```

## Local Data
All Labs, Agents, chat transcripts, usage stats, workflows, and run history are stored locally in SQLite at:
`~/.local/share/agentlab/agent_lab.db`

The schema version is tracked with SQLite `PRAGMA user_version`; Agent Lab applies pending migrations (`MIGRATIONS` in `src/db/store.rs`) on startup.
