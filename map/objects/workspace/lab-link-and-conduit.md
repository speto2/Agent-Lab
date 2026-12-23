---
type: object
cluster: workspace
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Persisted LabLink edges versus derived EffectiveConduit beams and animated HandoffPackets
entity: src/sim/world.rs
---

# Lab Link and Conduit

Persisted cross-Lab relationships (`LabLink` in `src/model/lab.rs`) and the derived visual cables (`EffectiveConduit`) and animated data packets (`HandoffPacket`) drawn between Labs (`src/sim/world.rs`).

## Why this shape

Only explicit user-created links belong in SQLite, while shared-folder overlaps and cross-Lab workflow handoffs change dynamically whenever folders or workflow steps change. Deriving `EffectiveConduit` on the fly avoids stale auto-links in the database while keeping one unified renderer on the canvas.

## Shape

- `LinkKind`: `Manual | SharedFolder | WorkflowHandoff | Overseer` (`src/model/lab.rs`). Serde names are unchanged, so existing `lab_links` rows still load. `Overseer` is derived only: `Store::upsert_link` refuses it with `DbError::Protected`, and `load_all_links` skips such a row.
- `LabLink` (persisted): `id`, `from_lab_id`, `to_lab_id`, `kind`, `label`, `share_workspace_dir: bool` (`src/model/lab.rs`). When `share_workspace_dir` is true, agents in `from_lab_id` receive `to_lab_id`'s `root_path` via `--add-dir` (`collect_linked_dirs_for_lab` in `src/sim/world.rs`, `resolve_linked_dirs` in `src/runtime/scheduler.rs`).
- `EffectiveConduit` (derived): merges explicit `LabLink`s (`is_auto: false`, `id: Some`), auto-detected consecutive cross-Lab workflow steps (`is_auto: true`), and auto-detected Labs sharing any folder path (`derive_effective_conduits`, `src/sim/world.rs`).
  - Overseer: when a Command Lab exists, `derive_effective_conduits` (`src/sim/world.rs`) adds one `Overseer` conduit (`is_auto: true`, `id: None`) from it to each Standard Lab. The canvas draws it faint, and pulses and labels it only while a packet travels on it (either direction). The Connect Labs list and the HUD link count leave it out. Overseer packets (`SendTask` Command Lab -> Lab, `ReportToOverseer` back) are amber (`theme::link_color(LinkKind::Overseer)` = `COMMAND_LAB_ACCENT`).
- `HandoffPacket` (ephemeral animation): `from_lab`, `to_lab`, `from_agent`, `to_agent`, `label`, `progress: 0.0..1.0` advancing at `dt * 0.65` (`WorldSim::fire_packet` and `WorldSim::step`, `src/sim/world.rs`).

## Connected to

- **owns:** nothing (edge metadata + transient packets)
- **owned-by:** `Store` (`lab_links` table for explicit `LabLink`), `WorldSim.packets` (for `HandoffPacket`)
- **joins:** [lab.md](lab.md), [workflow.md](../runtime/workflow.md) (cross-Lab step pairs), [world-canvas.md](../ui/world-canvas.md) (bezier conduit drawing)
- **looks-like-but-is-not:** `EffectiveConduit` with `id: None` (`is_auto: true`) cannot be deleted via `Store::delete_link`; you must edit the underlying folder mount or workflow steps.

## If you change this

- **Hits:** [sqlite-store.md](../runtime/sqlite-store.md) (`lab_links` CRUD), [station-and-world-sim.md](station-and-world-sim.md) (`collect_linked_dirs_for_lab`, `derive_effective_conduits`), [world-canvas.md](../ui/world-canvas.md) (`conduit_bezier_points`, `draw_conduit`), [dialogs-and-pickers.md](../ui/dialogs-and-pickers.md) (`ConnectLabsDialogState`), [app-shell.md](../ui/app-shell.md) (firing packets on `WorkflowHandoff` events)
- **Does not hit:** [provider-adapters.md](../runtime/provider-adapters.md) (adapters only receive flat resolved `extra_dirs: Vec<PathBuf>` via `TurnRequest`, not `LabLink`s)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | persists explicit `LabLink` rows |
| `WorldSim` (`src/sim/world.rs`) | derives `EffectiveConduit`s and advances `HandoffPacket`s |
| `scheduler.rs` / `app.rs` | resolves `share_workspace_dir` links into `--add-dir` paths |
| `canvas.rs` / `lab_dialog.rs` | draws conduits & packets; creates/deletes manual links |

## See

- Source: [src/model/lab.rs](../../../src/model/lab.rs), [src/sim/world.rs](../../../src/sim/world.rs)
- Tests: [tests/db_store.rs](../../../tests/db_store.rs), [tests/workflow_engine.rs](../../../tests/workflow_engine.rs)
