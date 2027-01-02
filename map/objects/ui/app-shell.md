---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Top-level eframe::App state container, frame loop, RuntimeEvent drain, and UI action dispatcher
entity: src/app.rs
---

# App Shell

The top-level `eframe::App` coordinator (`AgentLabApp` in `src/app.rs`) plus native startup bootstrap (`src/main.rs`), bridging SQLite, the async Tokio runtime, 2D simulation, and all `egui` views.

## Why this shape

`egui` uses immediate-mode rendering where every view returns typed action enums (`TopBarAction`, `SidebarAction`, `CanvasAction`, `AgentWindowAction`, dialog actions, `WorkflowPanelAction`). Funneling all mutations and `RuntimeEvent` drains through `AgentLabApp::update()` keeps a single source of truth on the UI thread without interior-mutability locks across widgets.

**UI action rule.** Every UI module stays stateless with respect to persistence and async I/O: widgets borrow domain slices, mutate only local draft structs (`AgentWindowState`, `LabDialogState`, `WorkflowPanelState`), and emit typed `*Action` enums that `AgentLabApp::update()` applies atomically.

## Shape

- Entry (`src/main.rs`): initializes `tracing`, opens `Store` at `ProjectDirs::from("dev", "agent-lab", "AgentLab")/agent_lab.db`, calls `bootstrap_if_empty(cwd)`, loads `scheduler_enabled`, spawns Tokio runtime, launches `1440x900` (`min 960x640`) `eframe` window.
- Overseer startup (`src/main.rs`): after `bootstrap_if_empty`, `Store::ensure_overseers(data_local_dir()/overseer)` and `overseer::knowledge::write_command_lab_files` (regenerates `CLAUDE.md` and `.claude/skills/agent-lab/SKILL.md`; legacy memory files are no longer created). `AgentLabApp::new` runs `store.import_legacy_memory(&overseer_root)` (renames imported files to `*.migrated`), prunes expired unlocked memories, loads `agent_memories`, and reads `auto_watch_default` from `app_settings`.
- State: holds `Store`, `RuntimeHandle`, domain collections (`labs`, `links`, `agents`, `custom_presets`, `statuses`, `messages`, `activities`, `status_times`, `usage_stats`, `workflows`, `runs`, `agent_memories`), `last_memory_prune`, discovery snapshots (`agy_quota`, `agy_models`, `mcps`, `claude_stats`, `claude_rate_limits`), `sim: WorldSim`, `camera: CanvasCamera`, `canvas_interaction`, `theme_config: ThemeConfig`, `app_settings: AppSettings`, and open panel/dialog states (`settings_open`, `settings_panel_state`, `persona_dialog`, etc.).
- Modules: `src/app.rs` holds the state, hydration, cleanup and `update()`. Child modules hold the rest: `src/app/events.rs` (`drain_runtime_events`), `src/app/turns.rs` (`start_turn`, slash scans), `src/app/overseer.rs` (overseer replies, effects, auto-watch), `src/app/terminals.rs`, `src/app/folder_panel.rs` (folder tree panel: toggle, close, draw and `TreeAction` handling), `src/app/profiles.rs` (capability catalog merge and scans, profile manager actions, fresh session) and `src/app/remote.rs` (remote server lifecycle, paired devices and request drain; `src/app/remote/` holds its reads and actions).
- Hydration (`src/app.rs`): loads all labs/links/agents/workflows/usage stats, 40 recent runs, 100 recent messages per agent, unexpired `claude_rate_limits_json`, persisted `theme_config_json`, and persisted `app_settings_json` from `app_settings`.
- Frame order in `update()` (`src/app.rs`): (0) register theme & app settings (`theme::apply_all`) & repaint `egui::Context` once -> (1) `drain_runtime_events()`, then `sync_remote_access()` and `drain_remote_requests()` ([remote-access.md](../runtime/remote-access.md)) -> (2) `sim.step()` + repaint scheduling (16ms active / 40ms or 100ms low-power idle) -> (3) Top bar -> (4) Sidebar -> (4b) Right Settings panel -> (5) Central World Canvas (runs one-time `fit_labs`) -> (6) Floating Agent Windows -> (7–9) Modals (Lab, Add Agent, Connect Labs) -> (10) Workflows panel -> (11) Flush dirty theme & app settings on pointer release -> (12) Capability profile manager -> (13) Roles & Personalities dialog.
- Event drain (`src/app/events.rs`): skips events for agents that no longer exist (`runtime_event_agent`, an exhaustive match including `SubAgentSpawned`, `AgyBrowserRegistered`, and global CDP watch events), handles `AgyBrowserRegistered` (records Settings panel feedback text and refreshes discovery on success), handles `BrowserStatus`, `BrowserTargets` (runs `cdp::attribute_browser_targets` using `in_flight_browser_tools` tracked across `ToolStarted`/`ToolFinished`/`TurnCompleted`/`TurnFailed` to update `follow_agent` windows), and `BrowserTargetClosed` (drops textures and shows closed-tab error banner), and drains the latest coalesced frame via `runtime.take_latest_browser_frame()` into the single active watcher window (`active_browser_watcher_agent`). `reconcile_browser_watcher()` calls `resolve_active_browser_watcher()` to maintain one explicit active Browser tab owner (handing off cleanly on close/tab switch/delete, supporting `BrowserTakeWatch` takeover), subscribes/pauses/unsubscribes the single CDP watcher from that owner, and drops textures on all inactive/closed/non-Browser windows and in `forget_agent`. Handles `SessionReset` (clears in-memory `session_id` + `agy_persona_pending`, posts System message, keeps transcript) and `SessionCompacted` (posts System message), applies `FolderListed` listings to the open folder tree (`src/app/folder_panel.rs`) and stores `RevealFailed` in `reveal_error` (shown as a notice), upserts tool records by `call_id` (`upsert_tool_call`), records sub-agent satellites on `SubAgentSpawned` (`sim.record_subagent_spawned`, logging one `SUBAGENT` activity per new key), merges streaming deltas into active assistant `ChatMessage`, caps `activities` at 150/agent, preserves existing `agy_models`/`mcps` when `spawn_usage_refresh` sends empty vecs, and persists `claude_rate_limits_json`. `forget_agent` also removes `sim.sub_agents`, `in_flight_browser_tools`, and `browser_target_owners` for the deleted agent. Sends `RuntimeCommand::SetSessionPolicy` and `RuntimeCommand::SetBrowserEndpoint` and updates `dispatch_guard.set_max_depth` on startup and in `UpdateAppSettings`, dispatches `RuntimeCommand::RegisterAgyBrowser` from `SettingsPanelAction::RegisterBrowserWithAgy` (failing closed if `browser_cdp_host` is non-loopback), runs `preflight_terminal_browser` in `start_terminal` before spawning an `Attach` interactive PTY, and populates `TurnRequest.browser_mcp` in `start_turn` only when `agent.browser_access == BrowserAccess::Attach`. Store write failures from UI actions are logged via `log_db`; theme changes are written when the slider is released or the dialog closes, not every frame.
- Capability profiles: `capabilities: Arc<CapabilityState>` holds the profiles and catalog and is shared with every agent window. A scan runs at startup and each time the manager opens. `CapabilitiesDiscovered` and Claude MCP discovery only add names (`merge_capabilities`), and the catalog is saved only when it changed or the last save failed (`save_problem`). `delete_profile` also clears the id in agents, open Config drafts and the Add Agent draft.
- Overseer replies: on `TurnCompleted` of an overseer (not `is_workflow`), `handle_overseer_reply` runs the executor on the text after the last tool call and applies `Effect`s (dispatch turns, packets, reports, theme, scheduler, forgets, `MemoryChanged` cache reloads). `update()` also runs a daily prune tick for expired unlocked memories. `start_turn` is the one headless-turn path for chat prompts (origin depth 0) and overseer dispatches. See [overseer.md](../runtime/overseer.md).

## Connected to

- **owns:** All in-memory UI state, `WorldSim`, `CanvasCamera`, `RuntimeHandle`, `Store` handle
- **owned-by:** `eframe::run_native` (`src/main.rs`)
- **joins:** Every other cluster — dispatches actions from [world-canvas.md](world-canvas.md), [agent-window.md](agent-window.md), [top-bar-and-panels.md](top-bar-and-panels.md), [dialogs-and-pickers.md](dialogs-and-pickers.md) and [theme-and-settings.md](theme-and-settings.md) into [sqlite-store.md](../runtime/sqlite-store.md) and [runtime-manager.md](../runtime/runtime-manager.md)
- **looks-like-but-is-not:** `AgentLabApp` mirrors `usage_stats` in memory on `TurnCompleted` (`src/app/events.rs`) while `TurnRunner` writes them to SQLite (`src/runtime/manager.rs`); both call `AgentUsageStats::record_turn`.

## If you change this

- **Hits:** Any new `RuntimeEvent` or UI `*Action` enum variant must be handled here; changing startup hydration order affects first-frame `fit_labs` and restored `claude_rate_limits`.
- **Does not hit:** [stream-protocol.md](../runtime/stream-protocol.md) parsers or [provider-adapters.md](../runtime/provider-adapters.md) CLI flags

## Surfaces

| Surface | Role |
|---|---|
| `src/main.rs` | constructs and hands off to `eframe` |
| `src/ui/*` | renders panels/canvas and returns action vecs |
| `RuntimeHandle` / `Store` | async command/event bus and write-through persistence |

## See

- Source: [src/app.rs](../../../src/app.rs), [src/main.rs](../../../src/main.rs), [src/lib.rs](../../../src/lib.rs)
- Process: [persist-and-hydrate.md](../../processes/persist-and-hydrate.md)
