---
version: 1
slug: "src-ui-theme-rs"
primary_target: "src/ui/theme.rs"
related_targets: ["src/ui/canvas.rs","src/ui/top_bar.rs","src/ui/sidebar.rs","src/ui/agent_window.rs","src/ui/lab_dialog.rs","src/ui/workflow_panel.rs","src/app.rs"]
---

# Surface Brief: Agent Lab Desktop Workspace

- **Scope:** `src/ui/theme.rs`, `src/ui/canvas.rs`, `src/ui/top_bar.rs`, `src/ui/sidebar.rs`, `src/ui/agent_window.rs`, `src/ui/lab_dialog.rs`, `src/ui/workflow_panel.rs`, `src/app.rs`
- **Mode:** Operate
- **Audience:** Solo developer orchestrating multiple local `agy` and `claude` CLI agents during extended coding and Night Shift sessions.
- **Job:** Monitor agent locations, active tools/MCPs, cross-lab handoffs, quotas, and chat transcripts at a glance without eye fatigue, and customize/persist theme colors in SQLite.
- **Constraints:** Native Rust `eframe`/`egui` app; preserve existing layout geometry, interactions, and tests (`tests/ui_rendering.rs`, `tests/db_store.rs`); void black main window & panes by default, terminal green canvas grid by default, legible non-glaring text, SQLite persistence via `app_settings`.

## Direction contract

- **THESIS:** Observatory Star-Chart — dark-adapted spatial floorplan for overnight multi-agent orchestration that refuses generic blue-slate SaaS dark mode and glaring neon-white-on-black terminal costumes.
- **OWN-WORLD:** Void black (`#000000`) main canvas and pane grounds, calibrated low-luminance terminal-green coordinate grid (`#0C2B18` minor / `#164D2B` major) with subtle major-intersection `+` reticles, soft starlight-ash primary text (`#B8C2BA`) and sage-muted secondary text (`#708076`), near-void Lab rooms (`#050706`) with crisp hairline borders (`#1C2B22`) and corner registration brackets.
- **STORY:** The operator immediately sees every Lab room, agent state, active tool tether, and conduit against a calm void-black field, reads quotas and transcripts comfortably for hours, and can tune/reset colors anytime via Theme Settings persisted to SQLite.
- **FIRST VIEWPORT:** Top HUD bar (void black, hairline bottom rule, quiet brand mark, controls, Theme button, Night Shift toggle, status pills, quotas), collapsible left Labs/Workflows rail (void black, recessed Lab cards), and central 2D canvas (void black with terminal-green reticle grid, near-void Lab rooms with corner ticks, minimap, and bottom-left HUD).
- **FORM:** Observatory Star-Chart, position 7 of 7, seed:c118d4638b80ef2e.
- **FINISH:** "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
