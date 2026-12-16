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

<!-- impeccable:design-map -->
Name: Agent Lab
Colors: primary: grid-terminal #1cb256; neutral: void-canvas #000000; neutral: text-primary #b2bab4
Fonts: egui Monospace (brand, section-label, telemetry); egui Proportional (body)
Type sizes: brand 13.5px, section-label 10.5px, body 12.5px, telemetry 11px
Spacing: item-x 7px, item-y 5px, panel-pad 10px, button-pad 3.5px 8px
Radius: xs 3px, sm 4px, md 5px
North Star: "Observatory Star-Chart"
Don't:
- Don't introduce hardcoded `Color32::WHITE` or legacy blue-slate `Color32::from_rgb(...)` literals in UI modules.
- Don't raise default grid intensity high enough to compete with Lab room labels or active agent tether beams.
- Don't add heavy glowing halos or terminal-costume chrome that obscures standard `egui` controls.
Do:
- Do read all colors from `theme::palette()` so live Theme Settings updates apply across every surface.
- Do keep default primary and muted text contrast >= 4.5:1 on void black while capping primary text brightness below pure white (`< 220` per channel).
- Do preserve existing layout geometry, camera controls, and native `egui` widgets when extending panels.
Components (3): Status Pill (`theme::pill`), Top HUD Bar, Status Pill
Map: src/ui/theme.rs
Map: src/ui/settings_panel.rs
Map: src/ui/top_bar.rs
Map: src/ui/canvas.rs
Full: .impeccable/design-full.md (read a section when you need its detail)
