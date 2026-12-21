---
type: object
cluster: workspace
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Visual StationKind/StationLayout anchors inside each Lab, the fixed center-plus-ring agent layout, and live usage edges
entity: src/sim/world.rs
---

# Station and World Sim

The semantic stations inside a Lab (`StationKind`, `StationLayout`), the fixed agent layout (overseer at the center, everyone else on a ring) and the `WorldSim` state that drives avatar animation phases, activity chips, live usage edges, station heat and packets. Avatars never move.

## Why this shape

Separating pure 2D simulation (`src/sim/world.rs`) from `egui` painting (`src/ui/canvas.rs`) lets station layout and ring placement run deterministically per frame using Lab-local coordinates, so dragging a Lab room moves all its stations and avatars together without recomputing world offsets.

## Shape

- `StationKind` (`src/model/lab.rs`): `IdleLounge`, `ThinkingDesk`, `Folder(PathBuf)`, `Mcp(String)`, `Skill(String)`, `ToolCode`, `ToolTerminal`, `ToolWeb`, `ToolBrowser` (label `Browser`, heat key `browser`), `ToolGit`, `Command` (label `Console`, heat key `command`). `IdleLounge`, `ThinkingDesk` and `Command` are no longer laid out in any Lab, but the variants stay: stored `tool_calls_json` and `AgentStatus::target_station()` still use them.
- `StationLayout` (`src/sim/world.rs`): Lab-local `local_min`, `local_size`, `label`, `sublabel`, optional `McpStatus` dot.
- `compute_lab_stations()` (`src/sim/world.rs`) lays out zones per Lab: left column Folders (up to 6: root + `extra_dirs` + `linked_dirs`), right column deduplicated MCPs (up to 6, preferring `Connected`) plus a dedicated `SKILLS` mini-rack (up to 3 active `StationKind::Skill` tiles), and a bottom bay of 5 core tool workbenches (`CODE`, `SHELL`, `WEB`, `BROWSER`, `GIT`, below the `20px` Option B Activity Strip). The middle stays free for the agent ring. Offsets columns down by `18px` when `lab.notes` is non-empty.
  - Command Lab (`command_lab_stations`): root folder column and the tool bay; no MCP or skill rack, no console. In Standard Labs the MCP filter counts worker providers only.
  - `StationKind` serde names are unchanged, so stored `tool_calls_json` still loads (`tests/protocol_parsing.rs` `station_kind_serde_keeps_old_names_and_adds_command`).
- Agent layout (`src/sim/world.rs`): `ring_center(lab_size, notes_offset)` returns the ring center and the largest radius that clears the folder column, the MCP/skill column and the activity strip. `ring_layout(lab_size, notes_offset, n)` returns `n` fixed Lab-local slots, slot 0 at the top; past 8 agents it splits into an inner ring (`n / 3`) and a staggered outer ring. `lab_agent_positions(lab, lab_agents)` puts the Lab's overseer (`EnvOverseer` in the Command Lab, `LabOverseer` elsewhere) at the center and the rest on ring slots, ordered by `created_at` then `id`. A Lab with no overseer has a full ring and nobody at the center. `ring_min_lab_size` / `ring_agent_count` give the smallest Lab that fits the ring.
- Live usage edges: `ActivityChip.station` (`src/model/chat.rs`) records the station each tool call resolved to (set in `WorldSim::record_tool_started`). `agent_live_edges(sim, agent_id, stations)` returns one `LiveEdge { anchor, kind, active, glow }` per laid-out station touched by the agent's chips: `glow` is `1.0` while active, then fades linearly over `CHIP_FADE_SECS` (`12.0`). Chips whose station is not laid out (e.g. a skill outside the 3-tile rack) are skipped; an idle agent with no recent tool use has no edges. Matching uses `resolve_station` (exact, then case-insensitive MCP partial or skill name).
- `effective_lab_size()` returns `[w, 78.0]` for collapsed labs; `compute_lab_auto_fit_size()` computes a 32px-grid-snapped room size for double-click edge/corner Auto-Fit that grows with the ring (`ring_min_lab_size`) (paired with 8-way edge/corner resizing and Shift-drag 32px grid snapping in `src/ui/canvas.rs`).
- `WorldSim` (`src/sim/world.rs`): holds `agents: HashMap<Uuid, AgentSimState>`, `packets: Vec<HandoffPacket>`, `elapsed: f32`, `agent_chips: HashMap<Uuid, Vec<ActivityChip>>` (active + fading recent tool/skill/MCP trail), `station_heat: HashMap<(Uuid, String), StationHeat>` (hit counts and decaying 14s afterglow), `turn_started_at: HashMap<Uuid, f32>` (elapsed turn timer), and `sub_agents: HashMap<Uuid, Vec<SubAgentSim>>` (orbiting sub-agent satellites keyed by parent agent id; satellites never enter `sim.agents` or `lab_agents`, so ring layout is unaffected). `record_subagent_spawned` upserts by `key`; `record_tool_finished` marks non-deferred satellites finished; `record_status_changed` marks all remaining satellites finished when the parent stops being busy. Pure helpers `sub_agent_orbit_angle`, `sub_agent_orbit_offset`, and `sorted_sub_agents` compute deterministic slots (`SUB_AGENT_MAX_VISIBLE = 6`, `SUB_AGENT_ORBIT_RADIUS = 28.0`, `SUB_AGENT_OMEGA = 0.9`). `step(dt, labs, agents, statuses)` clamps `dt` to `0.001..=0.1`, sets each `AgentSimState.local_pos` straight from `lab_agent_positions` (no steering, no target), advances `bob_phase` / `pulse_phase`, and prunes faded chips, faded satellites (`SUB_AGENT_FADE_SECS = 2.5`), stale heat, and deleted agents.

## Connected to

- **owns:** `AgentSimState` map, active `HandoffPacket` list
- **owned-by:** `AgentLabApp.sim` (`src/app.rs`)
- **joins:** [agent.md](../agents/agent.md) (`AgentStatus::target_station()`), [stream-protocol.md](../runtime/stream-protocol.md) (`classify_tool_station()`), [world-canvas.md](../ui/world-canvas.md) (renders stations & avatars)
- **looks-like-but-is-not:** `StationLayout` is recomputed from current Lab/MCP state rather than persisted in SQLite.

## If you change this

- **Hits:** [stream-protocol.md](../runtime/stream-protocol.md) (if adding/renaming a `StationKind`, update `classify_tool_station`), [world-canvas.md](../ui/world-canvas.md) (`draw_station`, `station_matches`, `station_tooltip`, live edges, resize minimum), [agent.md](../agents/agent.md) (`AgentStatus::target_station`)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md) (except `StationKind` serde inside `ChatMessage.tool_calls` JSON blobs — renaming existing variants breaks deserializing stored tool calls)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs`) | ticks `WorldSim::step` every frame |
| `canvas.rs` (`src/ui/canvas.rs`) | calls `compute_lab_stations` and reads `WorldSim.agents` / `packets` |
| `protocol.rs` (`src/runtime/protocol.rs`) | maps CLI tool names/args to `StationKind` |

## See

- Source: [src/sim/world.rs](../../../src/sim/world.rs), [src/model/lab.rs](../../../src/model/lab.rs)
- Tests: [tests/protocol_parsing.rs](../../../tests/protocol_parsing.rs), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs) (ring positions, live edges, ring render smoke test), unit tests in `src/sim/world.rs`
