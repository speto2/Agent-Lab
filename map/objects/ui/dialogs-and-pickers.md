---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Lab, Add Agent, Connect Labs and Roles & Personalities and Capability Profiles modals, plus shared avatar, color and image pickers
entity: src/ui/lab_dialog.rs
---

# Dialogs and Pickers

The modal dialogs (`lab_dialog.rs`, `persona_dialog.rs`, `profile_dialog.rs`) and the picker widgets they share with the agent Config tab (`avatar_editor.rs`, `color_wheel.rs`, `image_picker.rs`).

## Why this shape

Follows the UI action rule in [app-shell.md](app-shell.md): dialogs edit local drafts and the app merges them on save, so live fields changed meanwhile survive. Pickers are separate modules because Add Agent and the Config tab both use them.

## Shape

- `src/ui/lab_dialog.rs`: 3 modal windows — `show_lab_dialog` (with built-in `FolderPickerState` directory browser, listing cached per directory, and MCP pinning), `show_add_agent_dialog` (with `PermissionMode::agy_write_warning` under Permissions for `agy` in `Plan`/`Sandbox`, shared `Avatar Image` upload/remove row, `Custom` color wheel row, in-app `avatar_picker`, and `apply_provider_switch` preserving custom color/shape/image while updating untouched provider defaults; for Hermes it sets qwen4, Low and Bypass and shows model ID and effort fields instead of the profile picker, see `src/ui/agent_window/hermes.rs`), and `show_connect_labs_dialog` (lists both explicit and auto-derived conduits).
  - Overseer: `show_lab_dialog(ctx, state, mcps, global_auto_watch)`. The Command Lab dialog shows a read-only name and folder, no Delete button, and the global **Lab Overseer auto-watch (global default)** checkbox (`LabDialogAction::SetGlobalAutoWatch`). A Standard Lab's dialog has an **Auto-watch** choice: Default (on/off) / On / Off (`Lab.auto_watch`). A new Lab's dialog has a **Lab Overseer CLI** picker (`LabDialogState::lo_provider`). On save `merge_saved_lab` (`src/app.rs`) keeps live geometry, collapse state and kind, keeps a live `auto_watch` unless the user changed it against `auto_watch_baseline`, and locks the Command Lab's name and folder. Add Agent and Connect Labs pickers leave out the Command Lab. Only Add Agent offers Hermes; without a provider name in Settings it says so (`is_hermes_ready`).
- `src/ui/persona_dialog.rs`: `show_persona_dialog` modal (`Roles & Personalities`) for browsing built-in Roles/Personalities, duplicating them, and creating/editing/deleting custom ones; also exports reusable `show_role_picker` and `show_personality_picker` used by `lab_dialog.rs` (Add Agent & New Lab Overseer) and `agent_window.rs` (Config tab).
- `src/ui/profile_dialog.rs`: `show_profile_dialog` (profile manager with `Claude Code` and `Antigravity (agy)` tabs: New, Duplicate, Save, Delete; per kind All or Only selected, search, Select all / Clear, Claude rule markers, `agy` plugin hooks/rules markers & warnings, MCP plugin attribution, and "Checked with agy 1.6.4") returning `ProfileDialogAction`, and `show_profile_picker` (enabled for both Claude and `agy`), used by Add Agent and the Config tab. A new profile starts from `CapabilityProfile::new_lean`: Claude rule-referenced items and every plugin ticked, `agy` at `All`. An unreadable profile is marked in both; its Save and Duplicate stay disabled until **Replace stored data**. The manager also shows `CapabilityState::load_problems` and `save_problem`.
- `src/ui/avatar_editor.rs`: shared avatar color row (`show_avatar_color_row`: 8 `AVATAR_COLOR_PALETTE` swatches + **Custom** popup button opening the color wheel), avatar image row (`show_avatar_image_row`: circular preview, **Upload Image**, **Remove Image**, decode-error warning), texture cache (`avatar_texture`, calling `load_texture` outside `data_mut`), circular image painting (`paint_circular_avatar_image`), and `avatar_eye_color` luminance contrast helper.
- `src/ui/color_wheel.rs`: sRGB HSV color wheel widget (`show_color_wheel`, `rgb_to_hsv`, `hsv_to_rgb`, `offset_to_hs`, `hs_to_offset`) with brightness slider, preview swatch, hex readout, and egui temp memory so hue survives zero saturation/brightness.
- `src/ui/image_picker.rs`: in-app modal file browser (`ImagePickerState`, `show_image_picker`, `list_image_dir`, `load_avatar_image_file`) for PNG/JPEG files with Home/Up navigation, path input, `is_file()` and 20 MiB guards, and inline error reporting.
- `src/ui/window_resize.rs`: shared resizable floating-window wrapper (`show_resizable_window`, `fit_default_size`) used by all floating resizable windows (`agent_window.rs`, `workflow_panel.rs`, `lab_dialog.rs`, `persona_dialog.rs`, `profile_dialog.rs`, `image_picker.rs`). Replaces egui's built-in `.resizable(true)` with `.resizable(false)` + custom 8-way edge/corner handles and `allocate_exact_size` + `new_child` so clamped left/top drags keep the opposite edge anchored in the same frame and inner content never pushes the window beyond its explicit size.

## Connected to

- **owns:** Form drafts (`LabDialogState`, `AddAgentDialogState`, `ConnectLabsDialogState`, `PersonaDialogState`, `ProfileDialogState`, `ImagePickerState`)
- **owned-by:** [app-shell.md](app-shell.md) (`AgentLabApp::update`)
- **joins:** [lab.md](../workspace/lab.md), [agent.md](../agents/agent.md), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md)
- **looks-like-but-is-not:** The Config tab that edits an existing agent is in [agent-window.md](agent-window.md); Add Agent here only creates one.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (`merge_saved_lab` and dialog actions), [agent-window.md](agent-window.md) (shared pickers), [world-canvas.md](world-canvas.md) (`avatar_texture`), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
- **Does not hit:** [provider-adapters.md](../runtime/provider-adapters.md), [station-and-world-sim.md](../workspace/station-and-world-sim.md)

## Surfaces

| Surface | Role |
|---|---|
| `src/app.rs` | opens dialogs and applies their actions |
| `src/ui/agent_window/config.rs` | uses the role, personality, avatar and image pickers |

## See

- Source: [src/ui/lab_dialog.rs](../../../src/ui/lab_dialog.rs), [src/ui/persona_dialog.rs](../../../src/ui/persona_dialog.rs), [src/ui/profile_dialog.rs](../../../src/ui/profile_dialog.rs), [src/ui/avatar_editor.rs](../../../src/ui/avatar_editor.rs), [src/ui/color_wheel.rs](../../../src/ui/color_wheel.rs), [src/ui/image_picker.rs](../../../src/ui/image_picker.rs), [src/ui/window_resize.rs](../../../src/ui/window_resize.rs)
- Tests: [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
