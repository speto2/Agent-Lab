---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Zoomable 2D blueprint floorplan canvas, camera math, interactive Lab rooms, avatars, conduits, and minimap
entity: src/ui/canvas.rs
---

# World Canvas

The interactive 2D blueprint viewport (`show_world_canvas` in `src/ui/canvas.rs`) rendering Lab rooms, stations, animated agent avatars, cross-Lab bezier conduits, handoff packets, HUD, and minimap.

## Why this shape

Custom painting via `egui::Painter` over world-to-screen camera math (`CanvasCamera`) supports smooth pointer-centered zoom (`0.35..=2.0`), room drag/resize, dashed active-tool tether beams, and a clickable minimap while keeping state mutations out of the renderer via `Vec<CanvasAction>` (except live drag/resize mutating `lab.canvas_pos`/`canvas_size` in place and emitting `LabMovedOrResized` on pointer release).

## Shape

- `CanvasCamera` (`src/ui/canvas.rs:14-82`): `pan: Vec2`, `zoom: f32`; `world_to_screen`, `screen_to_world`, `fit_labs` (`zoom.clamp(0.45, 1.35)`), `focus_lab` (`zoom = 1.05`).
- `CanvasInteraction` (`src/ui/canvas.rs:94-98`): tracks `dragging_lab`, `resizing_lab`, and `last_viewport: Option<Rect>` (used by `Fit View` and `FocusLab`).
- `CanvasAction` (`src/ui/canvas.rs:85-91`): `OpenAgent`, `OpenAddAgent`, `OpenEditLab`, `LabMovedOrResized`, `OpenConnectLabs` (note: `OpenConnectLabs` is declared in the enum and handled in `src/app.rs:1534`, though currently only triggered from the top bar).
- Paint pipeline in `show_world_canvas` (`src/ui/canvas.rs:101-625`): (1) void-black background & calibrated terminal-green grid (`32px` minor, 4x major, optional `+` major-intersection reticles) + scroll zoom -> (2) `derive_effective_conduits` bezier cables with directional pulse on `WorkflowHandoff` -> (3) Lab rooms (header `+ Agent`/`Edit` buttons, corner registration brackets, stations, tether beams, geometric avatars with status halos & pills, bottom-right resize handle enforcing `min 380x270`) -> (4) `HandoffPacket` glowing orbs along cubic beziers -> (5) clickable bottom-right `172x112` minimap -> (6) bottom-left HUD plate & pointer tooltips.
- Command Lab: accent-coloured frame, `COMMAND` header pill, `N to approve` pill (`CanvasTelemetry::pending_approvals`, click opens the Environment Overseer), console station with accent border. `draw_conduit` takes `in_flight` (a packet on that Lab pair) to dim or pulse Overseer conduits.
- Overseers: `draw_agent_avatar` adds an amber ring and crown outline to EO and LO avatars (`src/ui/canvas.rs:1853`). While `Lab::effective_auto_watch(CanvasTelemetry::auto_watch_default)` is on, faint dashed watch lines run from the LO to each busy worker (`src/ui/canvas.rs:970`). Same-Lab packets (LO -> worker `SendTask`) take the arc path from avatar to avatar.

## Connected to

- **owns:** `CanvasCamera`, `CanvasInteraction`, custom `Painter` geometry
- **owned-by:** [app-shell.md](app-shell.md) (`CentralPanel` in `AgentLabApp::update`)
- **joins:** [station-and-world-sim.md](../workspace/station-and-world-sim.md) (`compute_lab_stations`, `find_station_anchor`, `WorldSim`), [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (`derive_effective_conduits`, `HandoffPacket`), [panels-and-windows.md](panels-and-windows.md) (`theme.rs` colors)
- **looks-like-but-is-not:** Station layout coordinates are computed in `src/sim/world.rs`, not here; `canvas.rs` only transforms them through `CanvasCamera`.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (if adding `CanvasAction` variants or changing `last_viewport` behavior), [station-and-world-sim.md](../workspace/station-and-world-sim.md) (if changing Lab minimum size or station/avatar hit geometry)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md), [runtime-manager.md](../runtime/runtime-manager.md), [workflow.md](../runtime/workflow.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs:1321-1888`) | invokes `show_world_canvas` and persists `LabMovedOrResized` |
| `sim/world.rs` | supplies `StationLayout`, `EffectiveConduit`, `AgentSimState`, `HandoffPacket` |

## See

- Source: [src/ui/canvas.rs](../../../src/ui/canvas.rs), [src/ui/theme.rs](../../../src/ui/theme.rs)
