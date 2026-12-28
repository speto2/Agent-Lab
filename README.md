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
- **Slash Commands & Skills in Chat (Claude & `agy` agents)**: Type `/` in an agent's chat box to pick a skill or command (`/review src/app.rs`). Claude agents discover commands from the CLI's session init and `~/.claude` + Lab `.claude`; `agy` agents discover skills from workspace `.agents`/`.agent`/`_agents`/`_agent`, `~/.gemini/config` (`skills/`, enabled `plugins/*/skills/`, and deprecated `workflows/`/`global_workflows/`) and cross-tool `~/.agents/skills`. Slash commands are sent exactly as typed so the CLI expands them (`agy -p` does this unless run with `--disable-slash-commands`).
- **Cross-Lab Visual Conduits**: Automatically visualizes Shared Folders, Manual Lab Links, and Multi-Agent Workflow Handoffs between Labs, with animated data packets traveling across conduits during handoffs.
- **Workflows & Night Shift Scheduler**: One-click tasks, interval & 5-field cron schedules (in the machine's local time), and chained multi-agent handoffs (`{{input}}`, `{{prev.output}}`, `{{step.N.output}}`).
- **Collapsible Navigator Sidebar**: Reorderable sections (default: Recent Runs, Workflows, Labs & Agents), foldable Lab cards with compact error/approval status hints, and reorderable Labs — all persisted across restarts without affecting canvas positions.
- **Overseers**:
  - **Command Lab and Environment Overseer (EO).** A protected **Command Lab** holds the EO. It is created on every launch if it is missing, and it cannot be deleted.
  - **Lab Overseers (LOs).** Every Standard Lab gets an LO. You pick its CLI (`claude` or `agy`) when you create the Lab, and you can change the CLI of the EO and of any LO in its Config tab.
  - **Actions.** Overseers act by ending a reply with a fenced `agentlab-actions` JSON block. The EO can create and edit Labs and agents, link Labs, send tasks, create and trigger workflows, and change the scheduler or theme. An LO sends tasks to its own workers, creates and triggers workflows scoped to its own Lab and workers (subject to the loop guard), and reports to the EO. A worker can send its LO a report the same way (`ReportToOverseer`, its only allowed action); the worker's system prompt names its Lab and LO and shows the block. Reports work in chat turns only, not in workflow steps or the interactive terminal.
  - **Approvals.** Deletes, unlinks and switches to `bypass` wait in the overseer's **Actions** tab until you approve them. The top bar and the Command Lab header show how many are waiting.
  - **Loop guard.** A dispatch chain stops after 10 hops by default (1 to 50, in Settings), and each overseer can send at most 10 tasks per minute.
  - **Auto-watch.** An LO reacts on its own when a worker fails, waits for approval, finishes a task the LO sent, sends the LO a report, or is stopped by you. A task blocked by a permission counts as finished only after you approve it and it runs again; if you dismiss the request, or leave it for 10 minutes, the LO is told that the task is not finished. When you stop a worker, start a new session while it works, or delete one that is working or waiting for approval, the LO is told not to send the work again unless you ask. Events are batched for 20 s. Turn this on or off for all Labs in the Command Lab dialog, or for one Lab in that Lab's dialog.
  - **Knowledge pack.** `CLAUDE.md`, `.claude/skills/agent-lab/SKILL.md` and `memory.md` are written to the Command Lab folder (`~/.local/share/agentlab/overseer`).
- **Remote Access**: Check on agents, message them, stop turns and approve requests from your own phone or laptop. Off by default. See [Remote Access](#remote-access).

## Quick Start
```bash
# Development run
cargo run

# Release build (fastest; use this one for daily use)
cargo build --release
./target/release/agent-lab
```

## Remote Access
Agent Lab can serve a small web page to your own devices over [Tailscale](https://tailscale.com). Agent Lab must be running and the PC awake.

1. In the Tailscale admin console, turn on MagicDNS and HTTPS certificates. This publishes the PC's machine name in public certificate logs.
2. In Agent Lab, open **Settings**, then **Remote**, and switch remote access on.
3. Share the page with your Tailscale network. The first command must show nothing on port 443:
   ```bash
   tailscale serve status
   sudo tailscale serve --bg --https=443 http://127.0.0.1:47600
   ```
4. Open the address it prints on your phone or laptop. Create a pairing code in **Settings > Remote** and enter it on that device.

To cut off one device, use **Remove** next to it. To stop sharing, run `sudo tailscale serve --https=443 off`.

Never use `tailscale funnel` (it publishes the page to the internet) or `tailscale set --operator` (it lets any local program change what is shared). A program running as your user on the PC can still take over the port and read a device's token; [ADR 0008](docs/adr/0008-remote-web-access.md) explains this accepted risk.

## Local Data
All Labs, Agents, chat transcripts, usage stats, workflows, and run history are stored locally in SQLite at:
`~/.local/share/agentlab/agent_lab.db`

The schema version is tracked with SQLite `PRAGMA user_version`; Agent Lab applies pending migrations (`MIGRATIONS` in `src/db/store.rs`) on startup.

## Known Limitations
- **Permission modes (`agy`)**: With agy 1.6.4 and toolPermission=always-proceed, Plan and Sandbox do not stop file writes. Use a claude agent for read-only work.

## License
Agent Lab is licensed under the [MIT License](LICENSE).
