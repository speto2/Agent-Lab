---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-21
verified_ref: working-tree
description: Top HUD bar with quota pills, collapsible sidebar navigator, and the workflow builder/history window
entity: src/ui/top_bar.rs
---

# Top Bar and Panels

The app-level chrome around the canvas: top HUD bar (`top_bar.rs`), collapsible navigator (`sidebar.rs`), and workflow builder/history window (`workflow_panel.rs`).

## Why this shape

Follows the UI action rule in [app-shell.md](app-shell.md): these views borrow Labs, agents, runs and quotas, and return `TopBarAction`, `SidebarAction` or `WorkflowPanelAction`.

## Shape

- `src/ui/top_bar.rs`: `TopBarAction` (`NewLab`, `ConnectLabs`, `ToggleWorkflows`, `TogglePersonaManager`, `FitView`, `RefreshDiscovery`, `ToggleSidebar`, `ToggleSettings`, `SetSchedulerEnabled`), Night Shift toggle, active/attention pills, Claude usage/rate-limit pill, and `format_agy_quota_pill()` (orders `5h` before `weekly`).
  - Overseer: `show_top_bar` takes `pending_approvals`; when > 0 a `"N to approve"` button emits `TopBarAction::OpenApprovals`, which opens the first pending overseer's Actions tab.
- `src/ui/sidebar.rs`: `SidebarAction` (`FocusLab`, `OpenAgent`, `OpenAddAgent`, `RunWorkflow`, `EditWorkflow`, `OpenWorkflowPanel`, `ToggleLabFolded`, `MoveLabUp`, `MoveLabDown`, `MoveSectionUp`, `MoveSectionDown`) and `SidebarState` (persisted in `app_settings` under `SIDEBAR_STATE_KEY = "sidebar_state_json"`, falling back cleanly on invalid/old data). Default section order top-to-bottom is `RECENT RUNS` (hidden when empty), `WORKFLOWS` (unassigned workflows + Manage), and `LABS & AGENTS` (each Lab can be folded to header-only with compact error/approval/busy hints and moved up/down without affecting canvas coordinates; new Labs append at the end and deleted Labs are pruned). `workflow_row()` renders Run + clickable name (opens editor).
- `src/ui/workflow_panel.rs`: `WorkflowPanelTab::Editor` (builder with Lab picker (`Unassigned` or a Lab), trigger editor, `preview_cron_runs`, step list showing `PermissionMode::agy_write_warning` when an `agy` step runs in `Plan`/`Sandbox`, offering only the modes the step agent's provider can run and explaining a refused one on Hermes) and `WorkflowPanelTab::History` (expandable `WorkflowRun` & `StepRun` inspector). Save goes through `prepare_for_save` (`src/ui/workflow_panel.rs`), which rejects an enabled schedule whose cron/interval yields no next run; saving keeps the stored `last_run_at`.

## Connected to

- **owns:** `WorkflowPanelState` (workflow draft)
- **owned-by:** [app-shell.md](app-shell.md) (`AgentLabApp::update`)
- **joins:** [workflow.md](../runtime/workflow.md), [usage-and-quotas.md](../agents/usage-and-quotas.md), [lab.md](../workspace/lab.md)
- **looks-like-but-is-not:** The Night Shift toggle only emits `SetSchedulerEnabled`; the scheduler loop itself is in [runtime-manager.md](../runtime/runtime-manager.md).

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (when adding/changing `*Action` variants or view signatures), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs) (renders `show_top_bar` headless to guard against NaN/non-finite geometry)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md), [provider-adapters.md](../runtime/provider-adapters.md), [station-and-world-sim.md](../workspace/station-and-world-sim.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs`) | invokes each view and handles emitted actions |
| `src/overseer/executor.rs` | reuses `workflow_panel::prepare_for_save` for `CreateWorkflow` |

## See

- Source: [src/ui/top_bar.rs](../../../src/ui/top_bar.rs), [src/ui/sidebar.rs](../../../src/ui/sidebar.rs), [src/ui/workflow_panel.rs](../../../src/ui/workflow_panel.rs)
- Tests: [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
