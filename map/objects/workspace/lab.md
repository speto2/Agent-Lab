---
type: object
cluster: workspace
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Lab room on the 2D canvas, its workspace folders, and discovered MCP services
entity: src/model/lab.rs
---

# Lab

A project workspace room on the 2D blueprint canvas (`Lab`), together with its attached folders and MCP service discovery records (`DiscoveredMcp`).

## Why this shape

`Lab` bundles filesystem scope (`root_path`, `extra_dirs`), MCP filtering (`pinned_mcps`), and canvas room geometry (`canvas_pos`, `canvas_size`, `accent_color`) in one persisted row so moving/resizing a room or mounting folders immediately updates both rendering and agent `--add-dir` CLI arguments.

## Shape

- `Lab`: `id: Uuid`, `name`, `root_path: PathBuf`, `extra_dirs: Vec<PathBuf>`, `canvas_pos: [f32; 2]`, `canvas_size: [f32; 2]` (default `[520.0, 360.0]`), `accent_color: [u8; 3]`, `pinned_mcps: Vec<String>`, `notes`, `created_at`, `collapsed: bool` (persisted via SQLite migration `v3`, collapsing a Lab room into a `78px`-tall compact summary card) (`src/model/lab.rs`).
- `Lab::all_folders()` returns `[root_path]` plus deduplicated `extra_dirs` (`src/model/lab.rs`).
- `LabKind`: `Standard | Command` (`src/model/lab.rs:10`), stored as plain text `standard|command` (migration v4); `Lab.kind` and `Lab.auto_watch: Option<bool>` (per-Lab Lab Overseer auto-watch override, `None` = global default, migration v6) carry `#[serde(default)]` (`src/model/lab.rs:55-59`). `Lab::new_command_lab` (`src/model/lab.rs:82`) builds the single **Command Lab** (amber `COMMAND_LAB_ACCENT`). The Command Lab holds only the Environment Overseer, cannot be deleted (`Store::delete_lab` returns `DbError::Protected`), keeps its generated name and folder on Lab-dialog save, has no Delete/Add Agent buttons, and is excluded from Add Agent, Config-tab, Connect Labs and workflow Lab pickers, shared-folder auto-detection, `--add-dir` linking (`resolve_linked_dirs`, `collect_linked_dirs_for_lab`) and git polling. Creating a Standard Lab in the Lab dialog also creates its Lab Overseer (provider picked in the dialog, `AgentLabApp::create_lab_overseer`, `src/app.rs:1296`).
- `Lab::effective_auto_watch(global_default)` (`src/model/lab.rs:96`): the Lab's `auto_watch` override, else the global default (`app_settings` `overseer.auto_watch_default`); always false for the Command Lab. Used by the canvas watch lines and the auto-watch loop.
- `LabGitStatus`: in-memory git telemetry (`branch`, `dirty_count`, `is_git_repo`) polled every 15s by `manager.rs` via `git status --porcelain=v1 --branch` and rendered in the Lab header (`src/model/lab.rs`, `src/runtime/protocol.rs`, `src/runtime/manager.rs`).
- `DiscoveredMcp`: `name`, `provider`, `transport`, `status: McpStatus` (`Connected | NeedsAuth | Disabled | Unknown`), `endpoint` (`src/model/lab.rs`). Empty `pinned_mcps` shows all non-disabled MCPs matching providers of agents in the lab.
- Saving the (non-modal) Lab dialog keeps the lab's current `canvas_pos`/`canvas_size`/`collapsed` and triggers `RuntimeCommand::RefreshGitStatuses`; Add Agent and Connect Labs check the lab still exists and that the DB write succeeded before touching memory.

## Connected to

- **owns:** Agents (`AgentConfig.lab_id`), computed `StationLayout`s inside the room
- **owned-by:** SQLite `labs` table (`Store`), in-memory `AgentLabApp.labs`
- **joins:** [lab-link-and-conduit.md](lab-link-and-conduit.md) (`LabLink` endpoints & linked folders), [station-and-world-sim.md](station-and-world-sim.md) (`compute_lab_stations`), [workflow.md](../runtime/workflow.md) (optional `Workflow.lab_id`; deleting a Lab detaches its workflows)
- **looks-like-but-is-not:** `StationKind::Folder` is a visual station anchor inside a Lab, not a Lab itself; `AgentConfig.extra_dirs` is per-agent rather than per-lab.

## If you change this

- **Hits:** [sqlite-store.md](../runtime/sqlite-store.md) (`labs` schema & upsert/load), [station-and-world-sim.md](station-and-world-sim.md) (`compute_lab_stations`, `collect_linked_dirs_for_lab`), [stream-protocol.md](../runtime/stream-protocol.md) (`TurnRequest::all_lab_folders` / `extra_dirs_dedup`), [world-canvas.md](../ui/world-canvas.md) (room drag/resize & rendering), [panels-and-windows.md](../ui/panels-and-windows.md) (`LabDialogState`)
- **Does not hit:** [chat-and-activity.md](../agents/chat-and-activity.md) (messages key off `agent_id`, not `lab_id`), [usage-and-quotas.md](../agents/usage-and-quotas.md) (usage is per-agent or provider-global)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | reads / writes `labs` table; deletes cascade agents & links |
| `AgentLabApp` (`src/app.rs`) | holds live `Vec<Lab>` and persists drag/edit mutations |
| `WorldSim` (`src/sim/world.rs`) | computes station layouts and shared-folder conduits |
| `canvas.rs` / `lab_dialog.rs` / `sidebar.rs` | renders rooms, creates/edits labs |

## See

- Source: [src/model/lab.rs](../../../src/model/lab.rs)
- Tests: [tests/db_store.rs](../../../tests/db_store.rs)
