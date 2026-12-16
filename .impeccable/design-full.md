---
name: Agent Lab
description: Observatory Star-Chart — dark-adapted void-black spatial floorplan with a calibrated terminal-green coordinate grid for overnight multi-agent orchestration
colors:
  void-canvas: "#000000"
  void-pane: "#000000"
  lab-surface: "#060b08"
  lab-header: "#0d1711"
  station-bay: "#080f0b"
  grid-terminal: "#1cb256"
  grid-minor: "#03140a"
  grid-major: "#072a14"
  grid-reticle: "#0b4823"
  border-hairline: "#1d3124"
  border-strong: "#2b4d37"
  text-primary: "#b2bab4"
  text-secondary: "#89948d"
  text-muted: "#68776e"
  brand-emerald: "#30b968"
  semantic-agy: "#5c9ce6"
  semantic-claude: "#d98a4e"
  semantic-thinking: "#4fa8c8"
  semantic-running: "#38c172"
  semantic-warn: "#d6a640"
  semantic-error: "#d66363"
  semantic-handoff: "#9b82db"
typography:
  brand:
    fontFamily: "egui Monospace"
    fontSize: "13.5px"
    fontWeight: 700
  section-label:
    fontFamily: "egui Monospace"
    fontSize: "10.5px"
    fontWeight: 700
  body:
    fontFamily: "egui Proportional"
    fontSize: "12.5px"
    fontWeight: 400
  telemetry:
    fontFamily: "egui Monospace"
    fontSize: "11px"
    fontWeight: 500
rounded:
  xs: "3px"
  sm: "4px"
  md: "5px"
spacing:
  item-x: "7px"
  item-y: "5px"
  panel-pad: "10px"
  button-pad: "3.5px 8px"
components:
  top-bar:
    backgroundColor: "{colors.void-pane}"
    textColor: "{colors.text-primary}"
    height: "42px"
    padding: "6px 10px"
  lab-card:
    backgroundColor: "{colors.lab-surface}"
    textColor: "{colors.text-primary}"
    rounded: "{rounded.md}"
  status-pill:
    rounded: "{rounded.sm}"
    padding: "2px 6px"
---

# Design System: Agent Lab

## Overview

**Creative North Star: "Observatory Star-Chart"**

Agent Lab is built for a solo developer orchestrating concurrent `agy` and `claude` CLI agents through long coding sessions and overnight Night Shift runs. Rather than shipping generic blue-slate dark mode or a glaring pure-white-on-black terminal costume, the workspace treats the desktop viewport like a dark-adapted celestial plotting table: pure void black (`#000000`) grounds every pane and the main canvas, a calibrated terminal-green coordinate grid (`#1cb256` scaled down to `#03140a` minor / `#072a14` major) anchors spatial orientation, and soft starlight-ash text (`#b2bab4` primary / `#68776e` muted) preserves WCAG AA readability without harsh glare.

All theme and application settings (`canvas_bg`, `pane_bg`, `grid_color`, `grid_intensity`, `text_brightness`, `show_grid_reticles`, semantic colors, `TypographyConfig`, `UiDensity`, and workspace toggles) live in `ThemeConfig` and `AppSettings` (`src/ui/theme.rs`), apply live across every `egui` panel and custom `Painter` surface, and persist in SQLite (`app_settings` -> `theme_config_json` / `app_settings_json`) through the collapsible Settings side panel (`src/ui/settings_panel.rs`).

**Key Characteristics:**
- Void-black (`#000000`) main canvas and pane grounds by default.
- Calibrated terminal-green coordinate grid with major-intersection `+` reticles (`#0b4823`).
- Non-glaring starlight-ash typography (`~10.8:1` primary contrast, `~4.9:1` muted contrast on `#000000`, capped below pure white).
- Subtle surface elevation separated by 1px green-tinted hairlines and crisp corner registration brackets on Lab rooms and the minimap.
- Native `egui` controls with user-customizable presets (`Observatory Void`, `Phosphor CRT`, `Classic Blueprint`) persisted in SQLite.

## Colors

A dark-adapted void palette anchored by terminal emerald and low-luminance green-charcoal hairlines, with restrained semantic hues reserved strictly for provider identity and live agent state.

### Primary & Surface Grounds
- **Void Canvas** (`#000000`): Main 2D floorplan viewport background (`bg_canvas`).
- **Void Pane** (`#000000`): Top HUD bar, Left Navigator sidebar, floating Agent windows, Workflow panel, and modal backgrounds (`bg_panel`).
- **Lab Surface** (`#060b08`): Subtle elevated surface for draggable Lab rooms and sidebar Lab cards (`bg_lab`).
- **Lab Header** (`#0d1711`): Recessed header strip at the top of each Lab room (`bg_lab_header`).
- **Station Bay** (`#080f0b`): Folder, MCP, and Tool workbench tiles inside Lab rooms (`bg_station`).
- **Terminal Grid** (`#1cb256`): Base hue blended into `#000000` by `grid_intensity` (`0.36` default) to produce minor lines (`#03140a`), major lines (`#072a14`), and major-intersection `+` reticles (`#0b4823`).

### Neutral Text & Hairlines
- **Starlight Ash** (`#b2bab4`): Default primary text (`text_primary`), readable for hours without pure-white halation.
- **Muted Sage** (`#68776e`): Secondary labels, timestamps, path readouts, and section headers (`text_muted`), meeting WCAG AA >= 4.5:1 on void black.
- **Green-Charcoal Hairline** (`#1d3124`): Default 1px structural borders (`border_subtle`).
- **Registration Stroke** (`#2b4d37`): Focused borders, Lab corner brackets, and minimap frame ticks (`border_strong`).

### Semantic State & Providers
- **Observatory Blue** (`#5c9ce6`): `agy` provider badge and user chat border tint.
- **Copper Amber** (`#d98a4e`): `claude` provider badge and usage telemetry.
- **Terminal Emerald** (`#38c172`): Active tool execution, connected MCPs, succeeded runs, and active Night Shift scheduler.
- **Calm Cyan** (`#4fa8c8`): Agent thinking state and manual lab links.
- **Ochre Amber** (`#d6a640`): Approval needed, low quota warning, and bypass permission mode.
- **Soft Crimson** (`#d66363`): Error state, failed runs, and destructive actions.
- **Nebula Violet** (`#9b82db`): Cross-lab workflow handoff conduits and animated packets.

### Named Rules
- **The No-Glare Ceiling Rule.** Never use pure white (`#ffffff` / `Color32::WHITE`) for text, selection rings, or HUD readouts on void black; always read from `pal.text_primary` or `pal.accent_brand`.
- **The Live Palette Rule.** Never hardcode `Color32::from_rgb(...)` inside UI view modules; every surface, border, and text span reads from `theme::palette()` so Theme Settings updates take effect immediately.

## Typography

**Body / Telemetry Fonts:** Native `egui` Proportional for conversational transcripts, buttons, and room titles; native `egui` Monospace for `AGENT LAB` wordmark, section headers, quota telemetry, timestamps, paths, and canvas HUD readouts.

### Hierarchy
- **Brand Mark** (Monospace Bold, 13.5px, `#30b968`): Top-bar `AGENT LAB` identifier.
- **Section Label** (Monospace Bold, 10.5px, `#68776e`): Sidebar and dialog uppercase section headers (`LABS & AGENTS`, `WORKFLOWS`, `PRESETS`).
- **Body & Chat** (Proportional Regular, 12.5px, `#b2bab4`): Agent transcripts, controls, and descriptions.
- **Telemetry & Badges** (Monospace Medium, 10.5–11px): Live `AGY`/`CLAUDE` quota pills, station labels, and zoom HUD.

## Layout

- **Top HUD Bar:** Fixed `42px` height (`exact_height(42.0)`), `10px x 6px` inner margin, 1px bottom hairline.
- **Left Navigator Sidebar:** Collapsible, resizable `190px–340px` (`235px` default), `10px` padding.
- **Central 2D Canvas:** Fills remaining viewport; `32px` minor grid cell (`4x` major interval = `128px`), zoom `0.35..=2.0`, bottom-right `172x112` clickable minimap, bottom-left HUD plate.
- **Spacing Rhythm:** `7px` horizontal / `5px` vertical item spacing, `8px x 3.5px` button padding, `10px` window margin.

## Elevation & Depth

Surfaces rely primarily on 1px green-tinted hairlines (`#1d3124` / `#2b4d37`) and minimal luminance steps (`#000000` -> `#060b08` -> `#0d1711`) rather than bright glow effects. Floating windows and Lab rooms cast a soft dark ambient shadow (`offset: [0, 4]`, `blur: 14`, `rgba(0, 0, 0, 180)`) to anchor depth when overlapping canvas content.

## Shapes

Architectural, crisp geometry throughout: `3px` corner radius on canvas buttons, HUD plate, and stations; `4px` on buttons, inputs, pills, sidebar cards, and minimap; `5px` on floating windows and Lab rooms. Lab rooms and the minimap carry subtle `7px` corner registration brackets in `border_strong` (`#2b4d37`).

## Components

- **Top Bar (`src/ui/top_bar.rs`):** Void-black `42px` strip (scales with UI font size) with `Labs` toggle, emerald `AGENT LAB` wordmark, workspace actions, `Night Shift Scheduler` checkbox, live quota readouts, active/attention pills, `Refresh`, and `Settings` panel toggle.
- **Coordinate Grid (`src/ui/canvas.rs`):** Void-black field with minor/major terminal-green gridlines and optional `+` crosshairs at major intersections (`show_grid_reticles`).
- **Lab Room (`src/ui/canvas.rs`):** Near-void `#060b08` container with `#0d1711` header, `2.2px` top accent bar, corner registration brackets, inline `+ Agent` / `Edit` buttons, Folder/MCP/Workbench bays, and bottom-right resize grip.
- **Status Pill (`theme::pill`):** Compact `4px`-radius badge with low-alpha tinted fill (`alpha 26`), 1px `0.68x` stroke, and `10.5px` bold semantic label.
- **Settings Panel (`src/ui/settings_panel.rs`):** Collapsible, resizable right-hand side panel (`310px–490px`, `370px` default) with three tabs: **Theme & Colors** (presets, surface/grid pickers, intensity/brightness sliders, accent & semantic colors), **Typography** (UI, chat, terminal, monospace, and canvas label font sizes, UI density, live preview), and **Workspace** (minimap, bottom HUD, reticles, zoom sensitivity, startup sidebar, low-power idle refresh, Night Shift scheduler, and Lab Overseer auto-watch default). All changes apply live and auto-save to SQLite.

## Do's and Don'ts

### Do:
- **Do** read all colors from `theme::palette()` so live Theme Settings updates apply across every surface.
- **Do** keep default primary and muted text contrast >= 4.5:1 on void black while capping primary text brightness below pure white (`< 220` per channel).
- **Do** preserve existing layout geometry, camera controls, and native `egui` widgets when extending panels.

### Don't:
- **Don't** introduce hardcoded `Color32::WHITE` or legacy blue-slate `Color32::from_rgb(...)` literals in UI modules.
- **Don't** raise default grid intensity high enough to compete with Lab room labels or active agent tether beams.
- **Don't** add heavy glowing halos or terminal-costume chrome that obscures standard `egui` controls.
