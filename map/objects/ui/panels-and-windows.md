---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Theme tokens, TopBar HUD, Sidebar navigator, floating AgentWindow, Lab/Agent/Link dialogs, and WorkflowPanel
entity: src/ui/agent_window.rs
---

# Panels and Windows

The `egui` chrome surrounding the 2D canvas: dynamic Observatory Star-Chart theme system (`theme.rs`), Theme & Surface Settings modal (`theme_dialog.rs`), top HUD bar (`top_bar.rs`), collapsible navigator (`sidebar.rs`), floating per-agent inspector/chat windows (`agent_window.rs`), modal dialogs (`lab_dialog.rs`), and workflow builder/history window (`workflow_panel.rs`).

## Why this shape

Every UI module stays stateless with respect to persistence and async I/O: widgets borrow domain slices, mutate only local draft structs (`AgentWindowState`, `LabDialogState`, `WorkflowPanelState`), and emit typed `*Action` enums that `AgentLabApp::update()` applies atomically.

## Shape

- `src/ui/theme.rs`: `ThemeConfig` (presets: `Observatory Void` default, `Phosphor CRT`, `Classic Blueprint`; persisted via `app_settings` key `theme_config_json`), `ThemePalette` (`theme::palette()`), `apply_theme(ctx, &config)`, calibrated `LAB_ACCENT_PALETTE` (6), `AVATAR_COLOR_PALETTE` (8), semantic color mappers, and `pill()` badge helper.
- `src/ui/theme_dialog.rs`: `show_theme_dialog` modal (`ThemeDialogAction::Update` / `Close`) with presets, sRGB pickers for canvas/pane/grid, Grid Intensity & Text Brightness sliders, Grid Reticles toggle, and Reset to Default.
- `src/ui/top_bar.rs`: `TopBarAction` (`NewLab`, `ConnectLabs`, `ToggleWorkflows`, `FitView`, `RefreshDiscovery`, `ToggleSidebar`, `ToggleThemeSettings`, `SetSchedulerEnabled`), Night Shift toggle, active/attention pills, Claude usage/rate-limit pill, and `format_agy_quota_pill()` (orders `5h` before `weekly`).
- `src/ui/sidebar.rs:9-234`: `SidebarAction` (`FocusLab`, `OpenAgent`, `OpenAddAgent`, `RunWorkflow`, `OpenWorkflowPanel`); lists Labs with agents, saved workflows, and 5 most recent runs.
- `src/ui/agent_window.rs:14-951`: floating `egui::Window` per open agent (`520x560`, min `400x380`) with 4 tabs: `Chat` (streaming transcript + tool chips + approval bar + prompt box), `Status & Activity` (live `ActivityEntry` feed), `Usage & Stats` (per-agent tokens + `agy` quota bars + Claude stats/rate limits), and `Config` (edits `AgentConfig` draft, provider, model, permission, effort, extra dirs, reset/delete).
- `src/ui/lab_dialog.rs:13-785`: 3 modal windows — `show_lab_dialog` (with built-in `FolderPickerState` directory browser and MCP pinning), `show_add_agent_dialog`, and `show_connect_labs_dialog` (lists both explicit and auto-derived conduits).
- `src/ui/workflow_panel.rs:11-609`: `WorkflowPanelTab::Editor` (builder with trigger editor, `preview_cron_runs`, step list) and `WorkflowPanelTab::History` (expandable `WorkflowRun` & `StepRun` inspector).

## Connected to

- **owns:** Ephemeral UI form drafts (`AgentWindowState`, `LabDialogState`, `AddAgentDialogState`, `ConnectLabsDialogState`, `WorkflowPanelState`)
- **owned-by:** [app-shell.md](app-shell.md) (`AgentLabApp::update`)
- **joins:** Reads models from [lab.md](../workspace/lab.md), [agent.md](../agents/agent.md), [chat-and-activity.md](../agents/chat-and-activity.md), [usage-and-quotas.md](../agents/usage-and-quotas.md), [workflow.md](../runtime/workflow.md)
- **looks-like-but-is-not:** None of these modules touch `Store` or `RuntimeHandle` directly; all side effects happen in `src/app.rs` after collecting returned actions.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (when adding/changing `*Action` variants or view signatures), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs) (renders `show_top_bar` and `show_agent_window` headless to guard against NaN/non-finite geometry)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md), [provider-adapters.md](../runtime/provider-adapters.md), [station-and-world-sim.md](../workspace/station-and-world-sim.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs:474-894`) | invokes every view and handles emitted actions |
| `tests/ui_rendering.rs` | headless egui smoke test for top bar & agent usage tab |

## See

- Source: [src/ui/agent_window.rs](../../../src/ui/agent_window.rs), [src/ui/top_bar.rs](../../../src/ui/top_bar.rs), [src/ui/sidebar.rs](../../../src/ui/sidebar.rs), [src/ui/lab_dialog.rs](../../../src/ui/lab_dialog.rs), [src/ui/workflow_panel.rs](../../../src/ui/workflow_panel.rs), [src/ui/theme.rs](../../../src/ui/theme.rs), [src/ui/theme_dialog.rs](../../../src/ui/theme_dialog.rs)
- Tests: [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
