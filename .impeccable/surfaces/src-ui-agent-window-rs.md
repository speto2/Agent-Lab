---
version: 1
slug: "src-ui-agent-window-rs"
primary_target: "src/ui/agent_window.rs"
related_targets: ["src/ui/markdown.rs","src/ui/mod.rs"]
---

# Surface Brief: Agent Panel & Chat Window

- **Scope:** `src/ui/agent_window.rs`, `src/ui/markdown.rs`, `src/ui/mod.rs`
- **Mode:** Operate
- **Audience:** Solo developer orchestrating concurrent `agy` and `claude` CLI agents during extended coding and Night Shift sessions.
- **Job:** Read streaming assistant responses (including code blocks and tool execution traces), send prompts, monitor live agent status/telemetry, inspect usage quotas, manage overseer actions, and edit agent config without leaving the workspace or straining eyes.
- **Constraints:** Native Rust `eframe`/`egui` (`0.31`), zero new crate dependencies; inherit Observatory Star-Chart palette via `theme::palette()` and respect `TypographyConfig` + `UiDensity`; preserve all `AgentWindowAction` variants, `AgentTab`s, keyboard shortcuts (`Enter` send / `Shift+Enter` newline), and headless rendering tests (`tests/ui_rendering.rs`).

## Direction contract

- **THESIS:** Observatory Dossier & Trace Stream — a sharp, hairline-ruled technical dossier and chronological execution trace for each agent that refuses generic rounded chat-bubble clutter and raw unformatted text dumps.
- **OWN-WORLD:** Void-black window ground (`bg_panel`) with calibrated subtle surface steps (`bg_lab`, `bg_lab_header`, `bg_input`), crisp 1px hairlines (`border_subtle` / `border_strong`), painted `AvatarShape` geometry matching the 2D canvas, calibrated monospace telemetry, and semantic status accents strictly from `theme::palette()`.
- **STORY:** The operator sees the agent's identity, live station, turns, and tokens at a glance in the dossier header and compact telemetry ribbon; scans chat turns effortlessly via hairline-separated prompt blocks, collapsible vertical tool-call timelines with durations, and formatted Markdown with one-click code/message copy; and inspects Status, Usage, Config, Terminal, and Actions in the same disciplined instrument vocabulary.
- **FIRST VIEWPORT:** Top dossier header (painted avatar + name + provider/role/lab breadcrumb + live state beacon + Stop button), segmented uppercase tab bar with active 2px accent underline and live badges, compact 1-line telemetry ribbon (station, turns, tokens, session), hairline-ruled scrollable Chat trace stream with scroll-to-bottom jump button, and framed bottom command dock with permission indicator and Send/Stop trigger.
- **FORM:** Observatory Dossier & Trace Stream, position 7 of 7 (dealt lead), seed:0463fca5c378170b.
- **FINISH:** "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
