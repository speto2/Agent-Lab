---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-21
verified_ref: working-tree
description: Zoomable 2D blueprint floorplan canvas, camera math, interactive Lab rooms, avatars, conduits, and minimap
entity: src/ui/canvas.rs
---

# World Canvas

The interactive 2D blueprint viewport (`show_world_canvas` in `src/ui/canvas.rs`) rendering Lab rooms, stations, animated agent avatars, cross-Lab bezier conduits, handoff packets, HUD, and minimap.

## Why this shape

Custom painting via `egui::Painter` over world-to-screen camera math (`CanvasCamera`) supports smooth pointer-centered zoom (`0.35..=2.0`), room drag/resize, live agent-to-station usage edges, and a clickable minimap while keeping state mutations out of the renderer via `Vec<CanvasAction>` (except live drag/resize mutating `lab.canvas_pos`/`canvas_size` in place and emitting `LabMovedOrResized` on pointer release).

## Shape

- `CanvasCamera` (`src/ui/canvas.rs`): `pan: Vec2`, `zoom: f32`; `world_to_screen`, `screen_to_world`, `fit_labs` (`zoom.clamp(0.45, 1.35)`), `focus_lab` (`zoom = 1.05`).
- `CanvasInteraction` (`src/ui/canvas.rs`): tracks `dragging_lab`, `resizing_lab`, and `last_viewport: Option<Rect>` (used by `Fit View` and `FocusLab`).
- `CanvasAction` (`src/ui/canvas.rs`): `OpenAgent`, `OpenAddAgent`, `OpenEditLab`, `LabMovedOrResized`, `ToggleLabCollapsed`, `RevealFolder { lab_id, path }` (clicking a folder station body; `src/app.rs` sends `RuntimeCommand::RevealPath`), and `ToggleFolderPanel { lab_id, path, at }` (clicking the folder station's chevron). A failed reveal (`RuntimeEvent::RevealFailed`) shows a "Could not open folder" notice via `show_reveal_notice` (`src/ui/reveal_notice.rs`). The Connect Labs dialog opens from the top bar (`TopBarAction`), not from the canvas.
- Folder chevron & panel: each folder station paints a right-edge chevron (`chevron_rect`, `src/ui/canvas/station.rs`, width `16 * zoom`); clicking it emits `ToggleFolderPanel` with the station's top-right corner as `at`. `src/app/folder_panel.rs` holds the open panel (`FolderTree` + `egui::Id` + anchor) and routes `TreeAction`s to `RuntimeCommand`s; `src/ui/folder_tree.rs` (`show_folder_panel`) draws it as a floating `egui::Window` over the canvas. The window is shown after the `CentralPanel` on the same `egui::Context`, so egui's layering keeps panel input from leaking to the canvas (`tests/folder_panel_canvas.rs`).
- Modules: `src/ui/canvas.rs` holds the camera, hit testing and `show_world_canvas`. Child modules draw the parts: `station.rs`, `avatar.rs`, `conduit.rs`, `hud.rs` (grid, minimap, HUD) and `lab_card.rs` (pills, activity strip, collapsed body), all in `src/ui/canvas/`.
- Paint pipeline in `show_world_canvas` (`src/ui/canvas.rs`): (1) void-black background & calibrated terminal-green grid (`32px` minor, 4x major, optional `+` major-intersection reticles) + scroll zoom -> (2) `derive_effective_conduits` bezier cables with directional pulse on `WorkflowHandoff` -> (3) Lab rooms (header `+ Agent`/`Edit` buttons, corner registration brackets, stations including the 5-slot tool bay with `ToolBrowser` tooltip `"Live Browser (Chrome CDP)"`, faint ring guide circle, live usage edges, sub-agent orbit satellites via `src/ui/sub_agents.rs` `draw_sub_agent_orbits`, geometric avatars at fixed ring/center slots with status halos & pills, resize enforcing a minimum of `380x290` or `ring_min_lab_size` for the Lab's ring, whichever is larger) -> (4) `HandoffPacket` glowing orbs along cubic beziers -> (5) clickable bottom-right `172x112` minimap -> (6) bottom-left HUD plate & pointer tooltips.
- Command Lab: accent-coloured frame, `COMMAND` header pill, `N to approve` pill (`CanvasTelemetry::pending_approvals`, click opens the Environment Overseer). There is no console station; the EO sits at the ring center. `draw_conduit` takes `in_flight` (a packet on that Lab pair) to dim or pulse Overseer conduits.
- Overseers & custom avatars: `draw_agent_avatar` paints a circular textured avatar image via `avatar_editor::avatar_texture` when `AgentConfig.avatar_image` is set (replacing body color, shape, and eyes; falling back to the geometric shape if decoding fails), and uses `avatar_editor::avatar_eye_color` for legible eyes on dark custom colors when no image is set. Overseer amber rings, crown outlines, provider mini-badges, status outlines, halos, selection rings, nameplates, and pills always remain drawn on top (`src/ui/canvas.rs`). While `Lab::effective_auto_watch(CanvasTelemetry::auto_watch_default)` is on, faint dashed watch lines run from the LO to each busy worker (`src/ui/canvas.rs`). Same-Lab packets (LO -> worker `SendTask`) take the arc path from avatar to avatar.
- Attention pills & halos: `show_world_canvas` aggregates per-actor pending counts once per frame from `CanvasTelemetry::action_log` and passes `AgentStatus::attention(pending)` into `draw_agent_avatar`. Agents needing user attention (`NeedsApproval`, `Error`, or an `Idle` overseer with pending actions) render a red pulsing halo (`pal.color_error`) and a red tinted floating pill (`Needs Approval`, `Error`, or `N to approve`) with a thicker `1.5px` border; red pills remain visible below `0.55` zoom at a smaller font size, while busy agents keep their normal busy pill.
- Live usage edges (`draw_live_edge`): for each agent, one gentle cubic bezier per `agent_live_edges` entry, drawn before the avatars. Active edges are animated dashes; recently used ones are a thin solid line whose alpha follows `LiveEdge.glow`. Skills use `pal.color_handoff`, everything else `pal.color_running`. Hovering an avatar brightens and thickens its edges.

## Connected to

- **owns:** `CanvasCamera`, `CanvasInteraction`, custom `Painter` geometry
- **owned-by:** [app-shell.md](app-shell.md) (`CentralPanel` in `AgentLabApp::update`)
- **joins:** [station-and-world-sim.md](../workspace/station-and-world-sim.md) (`compute_lab_stations`, `WorldSim`), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (`derive_effective_conduits`, `HandoffPacket`), [theme-and-settings.md](theme-and-settings.md) (`theme.rs` colors)
- **looks-like-but-is-not:** Station layout coordinates are computed in `src/sim/world.rs`, not here; `canvas.rs` only transforms them through `CanvasCamera`.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (if adding `CanvasAction` variants or changing `last_viewport` behavior), [station-and-world-sim.md](../workspace/station-and-world-sim.md) (if changing Lab minimum size or station/avatar hit geometry)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md), [runtime-manager.md](../runtime/runtime-manager.md), [workflow.md](../runtime/workflow.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs`) | invokes `show_world_canvas` and persists `LabMovedOrResized` |
| `sim/world.rs` | supplies `StationLayout`, `EffectiveConduit`, `AgentSimState`, `HandoffPacket` |

## See

- Source: [src/ui/canvas.rs](../../../src/ui/canvas.rs), [src/ui/sub_agents.rs](../../../src/ui/sub_agents.rs), [src/ui/theme.rs](../../../src/ui/theme.rs)
