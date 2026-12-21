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

The `egui` chrome surrounding the 2D canvas: dynamic Observatory Star-Chart theme & typography system (`theme.rs`), collapsible right-side Settings panel (`settings_panel.rs`), top HUD bar (`top_bar.rs`), collapsible navigator (`sidebar.rs`), floating per-agent inspector/chat windows (`agent_window.rs`), modal dialogs (`lab_dialog.rs`), and workflow builder/history window (`workflow_panel.rs`).

## Why this shape

Every UI module stays stateless with respect to persistence and async I/O: widgets borrow domain slices, mutate only local draft structs (`AgentWindowState`, `LabDialogState`, `WorkflowPanelState`), and emit typed `*Action` enums that `AgentLabApp::update()` applies atomically.

## Shape

- `src/ui/theme.rs`: `ThemeConfig` (presets: `Observatory Void` default, `Phosphor CRT`, `Classic Blueprint`, plus customizable brand accent & semantic colors; persisted via `app_settings` key `theme_config_json`), `AppSettings` (`TypographyConfig`, `UiDensity`, canvas/workspace toggles, `session_idle_reset_enabled`/`_secs`, `idle_reset_min_context_tokens`, `auto_compact_enabled`/`_tokens`, `max_chain_depth`, `browser_cdp_host` (`127.0.0.1`, loopback-only), `browser_cdp_port` (`4444`), `browser_profile_dir: Option<PathBuf>`, `try_browser_mcp()`, `browser_mcp_raw()`, and `session_policy()`; persisted via `app_settings_json`), `ThemePalette` (`theme::palette()`), `apply_all(ctx, &theme, &settings)`, calibrated `LAB_ACCENT_PALETTE` (6), `AVATAR_COLOR_PALETTE` (8), semantic color mappers, and `pill()` badge helper.
- `src/ui/settings_panel.rs`: `show_settings_panel` collapsible right `SidePanel` (`SettingsPanelAction::UpdateTheme` / `UpdateAppSettings` / `SetSchedulerEnabled` / `SetGlobalAutoWatch` / `RegisterBrowserWithAgy` / `Close`) with three tabs: `Theme & Colors`, `Typography`, and `Workspace` (includes `SESSIONS & TOKENS` controls and `BROWSER (CHROME CDP)` loopback-validated endpoint fields, dedicated Chrome profile dir + POSIX-quoted copyable launch command, and an explicit `"Register browser with agy"` button displaying the exact `agy mcp add` command and result text; fails closed with a red error and hides launch/register actions on non-loopback hosts).
- `src/ui/persona_dialog.rs`: `show_persona_dialog` modal (`Roles & Personalities`) for browsing built-in Roles/Personalities, duplicating them, and creating/editing/deleting custom ones; also exports reusable `show_role_picker` and `show_personality_picker` used by `lab_dialog.rs` (Add Agent & New Lab Overseer) and `agent_window.rs` (Config tab).
- `src/ui/top_bar.rs`: `TopBarAction` (`NewLab`, `ConnectLabs`, `ToggleWorkflows`, `TogglePersonaManager`, `FitView`, `RefreshDiscovery`, `ToggleSidebar`, `ToggleSettings`, `SetSchedulerEnabled`), Night Shift toggle, active/attention pills, Claude usage/rate-limit pill, and `format_agy_quota_pill()` (orders `5h` before `weekly`).
  - Overseer: `show_top_bar` takes `pending_approvals`; when > 0 a `"N to approve"` button emits `TopBarAction::OpenApprovals`, which opens the first pending overseer's Actions tab.
- `src/ui/sidebar.rs:9-272`: `SidebarAction` (`FocusLab`, `OpenAgent`, `OpenAddAgent`, `RunWorkflow`, `EditWorkflow`, `OpenWorkflowPanel`); lists Labs with their agents and attached workflows (`Workflow.lab_id`), then unassigned workflows, and 5 most recent runs. `workflow_row()` renders Run + clickable name (opens editor).
- `src/ui/agent_window.rs`: floating Observatory Dossier `egui::Window` per open agent (`560x620`, min `420x400`) with a dossier header (painted `AvatarShape` + provider/overseer pills + live status beacon + Stop), segmented tab bar with active 2px accent rule & badges, compact live telemetry ribbon (station, turns, tokens, permission mode, session), and 5 tabs: `Chat` (hairline-separated trace stream, vertical collapsible tool-call timelines with durations, `src/ui/markdown.rs` lightweight Markdown renderer with copyable fenced code blocks, per-message Copy, Jump-to-latest bar, approval banner, and framed command dock; Send disabled while a terminal is live; for both Claude and `agy` agents, typing `/` opens the `src/ui/slash_popup.rs` suggestion list above the composer — arrows move, Tab/Enter fill `/name `, Enter on a full name sends, Esc closes; keys are consumed before the `TextEdit` (stable id `composer_id`) and `keep_keys_in_field` sets a focus-lock filter so egui does not move or drop focus), `Terminal` (`show_terminal_tab`, drawn by `src/ui/terminal_view.rs`; see [interactive-terminal.md](../runtime/interactive-terminal.md)), `Status` (current state card + vertical live `ActivityEntry` timeline), `Usage` (4-up KPI tiles + token breakdown + tick-marked custom quota bars for `agy` & Claude rate limits + 7-day volume bars), and `Config` (sectioned cards for Identity, Runtime & Model, Permissions including `Browser Access` combo with red logged-in-profile warning when `Attach` and enforced gating for both Claude and `agy`, Instructions & Extra Folders + sticky unsaved-changes save bar). The draft is taken with a `config_baseline`; on save `merge_saved_agent` (`src/app.rs`) keeps the live `session_id` (dropped only on provider change or a Claude agent moving to a lab with a different folder) and keeps the live `permission_mode` and `browser_access` unless the user changed them versus the baseline.
  - `src/ui/markdown.rs`: zero-dependency lightweight Markdown block & inline parser + `egui` renderer (`show_markdown`, `parse_blocks`, `parse_inline`) for chat messages (fenced code blocks with language header & Copy button, inline code chips, headings, bold/italic, links, bullet/numbered lists, blockquotes, horizontal rules; handles unclosed streaming fences safely).
  - Overseer agents (`AgentConfig::is_overseer`) get an **Actions** tab (`AgentTab::Actions`, `show_actions_tab`; label `Actions (N)` while N are pending). It lists that overseer's `ActionLogEntry`s, pending first: `APPLIED` / `PENDING` / `REJECTED` pill, time, `OverseerAction::describe()`, message. Pending items have **Approve** / **Reject** (`AgentWindowAction::ApproveAction` / `RejectAction`, applied by `AgentLabApp::resolve_pending_action`, which re-validates first). Applied items with a target have **Go to** (`JumpToTarget`). Config tab: overseers show their Lab read-only and an **Automatically remove old memories (45 days)** checkbox (`AgentConfig::memory_auto_prune`), the EO has no Delete button, an LO's is "Delete Overseer" (not re-created on restart); the Lab picker never lists the Command Lab.
  - All agents get a **Memory** tab (`AgentTab::Memory`, `show_memory_tab`) placed after **Config** (badge shows note count). Tab order: Chat, Terminal, Status, Usage, [Actions], Config, Memory. Shows a meter line (count, KB, token estimate, plus cap/TTL for overseers; warns above `LOCKED_WARN_BYTES`), an "Add note" box (user adds/edits auto-lock with source `you`), and the list (locked first, then newest) with Lock/Unlock, inline Edit (Save/Cancel), and two-click Delete confirmation. `show_agent_window` takes `memories: &[MemoryEntry]` as its last parameter and emits `MemoryAdd`, `MemoryEdit`, `MemoryDelete`, and `MemorySetLocked`.
- `src/ui/lab_dialog.rs:13-785`: 3 modal windows — `show_lab_dialog` (with built-in `FolderPickerState` directory browser, listing cached per directory, and MCP pinning), `show_add_agent_dialog`, and `show_connect_labs_dialog` (lists both explicit and auto-derived conduits).
  - Overseer: `show_lab_dialog(ctx, state, mcps, global_auto_watch)`. The Command Lab dialog shows a read-only name and folder, no Delete button, and the global **Lab Overseer auto-watch (global default)** checkbox (`LabDialogAction::SetGlobalAutoWatch`). A Standard Lab's dialog has an **Auto-watch** choice: Default (on/off) / On / Off (`Lab.auto_watch`). A new Lab's dialog has a **Lab Overseer CLI** picker (`LabDialogState::lo_provider`). On save `merge_saved_lab` (`src/app.rs:140`) keeps live geometry, collapse state and kind, keeps a live `auto_watch` unless the user changed it against `auto_watch_baseline`, and locks the Command Lab's name and folder. Add Agent and Connect Labs pickers leave out the Command Lab.
- `src/ui/workflow_panel.rs:11-635`: `WorkflowPanelTab::Editor` (builder with Lab picker (`Unassigned` or a Lab), trigger editor, `preview_cron_runs`, step list) and `WorkflowPanelTab::History` (expandable `WorkflowRun` & `StepRun` inspector). Save goes through `prepare_for_save` (`src/ui/workflow_panel.rs:619`), which rejects an enabled schedule whose cron/interval yields no next run; saving keeps the stored `last_run_at`.

## Connected to

- **owns:** Ephemeral UI form drafts (`AgentWindowState`, `LabDialogState`, `AddAgentDialogState`, `ConnectLabsDialogState`, `WorkflowPanelState`)
- **owned-by:** [app-shell.md](app-shell.md) (`AgentLabApp::update`)
- **joins:** Reads models from [lab.md](../workspace/lab.md), [agent.md](../agents/agent.md), [chat-and-activity.md](../agents/chat-and-activity.md), [usage-and-quotas.md](../agents/usage-and-quotas.md), [workflow.md](../runtime/workflow.md)
- **looks-like-but-is-not:** None of these modules touch `Store` or `RuntimeHandle` directly; all side effects happen in `src/app.rs` after collecting returned actions. Exception in kind, not in rule: `show_agent_window` borrows the live `TerminalSession` mutably and writes keystrokes to its PTY.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (when adding/changing `*Action` variants or view signatures), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs) (renders `show_top_bar` and `show_agent_window` headless to guard against NaN/non-finite geometry)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md), [provider-adapters.md](../runtime/provider-adapters.md), [station-and-world-sim.md](../workspace/station-and-world-sim.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs:1321-1888`) | invokes every view and handles emitted actions |
| `tests/ui_rendering.rs` | headless egui smoke test for top bar & agent usage tab |

## See

- Source: [src/ui/agent_window.rs](../../../src/ui/agent_window.rs), [src/ui/markdown.rs](../../../src/ui/markdown.rs), [src/ui/terminal_view.rs](../../../src/ui/terminal_view.rs), [src/ui/top_bar.rs](../../../src/ui/top_bar.rs), [src/ui/sidebar.rs](../../../src/ui/sidebar.rs), [src/ui/lab_dialog.rs](../../../src/ui/lab_dialog.rs), [src/ui/workflow_panel.rs](../../../src/ui/workflow_panel.rs), [src/ui/theme.rs](../../../src/ui/theme.rs), [src/ui/settings_panel.rs](../../../src/ui/settings_panel.rs)
- Tests: [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
