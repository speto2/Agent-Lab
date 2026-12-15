---
type: object
cluster: workspace
universe: live
status: verified
verified_date: 2026-12-14
verified_ref: working-tree
description: Visual StationKind/StationLayout anchors inside each Lab and the 2D WorldSim steering loop
entity: src/sim/world.rs
---

# Station and World Sim

The semantic stations inside a Lab (`StationKind`, `StationLayout`) and the 2D steering/animation engine (`WorldSim`) that walks agent avatars between them.

## Why this shape

Separating pure 2D simulation (`src/sim/world.rs`) from `egui` painting (`src/ui/canvas.rs`) lets station layout math and avatar physics run deterministically per frame using Lab-local coordinates, so dragging a Lab room moves all its stations and avatars together without recomputing world offsets.

## Shape

- `StationKind` (`src/model/lab.rs:126-153`): `IdleLounge`, `ThinkingDesk`, `Folder(PathBuf)`, `Mcp(String)`, `ToolCode`, `ToolTerminal`, `ToolWeb`, `ToolGit`.
- `StationLayout` (`src/sim/world.rs:11-28`): Lab-local `local_min`, `local_size`, `label`, `sublabel`, optional `McpStatus` dot.
- `compute_lab_stations()` (`src/sim/world.rs:288-426`) lays out 4 zones per Lab: left column Folders (up to 6: root + `extra_dirs` + `linked_dirs`), right column deduplicated MCPs (up to 6, preferring `Connected`), bottom bay 4 core tool workbenches, center `ThinkingDesk` + `IdleLounge`.
- `WorldSim` (`src/sim/world.rs:51-205`): holds `agents: HashMap<Uuid, AgentSimState>`, `packets: Vec<HandoffPacket>`, `elapsed: f32`. `step()` clamps `dt` to `0.001..=0.1`, steers idle avatars randomly (`42.0` u/s) and busy avatars toward `find_station_anchor()` + `approach_point()` (`230.0` u/s), and prunes deleted agents.

## Connected to

- **owns:** `AgentSimState` map, active `HandoffPacket` list
- **owned-by:** `AgentLabApp.sim` (`src/app.rs:54`)
- **joins:** [agent.md](../agents/agent.md) (`AgentStatus::target_station()`), [stream-protocol.md](../runtime/stream-protocol.md) (`classify_tool_station()`), [world-canvas.md](../ui/world-canvas.md) (renders stations & avatars)
- **looks-like-but-is-not:** `StationLayout` is recomputed from current Lab/MCP state rather than persisted in SQLite.

## If you change this

- **Hits:** [stream-protocol.md](../runtime/stream-protocol.md) (if adding/renaming a `StationKind`, update `classify_tool_station`), [world-canvas.md](../ui/world-canvas.md) (`draw_station`, `station_matches`, `station_tooltip`), [agent.md](../agents/agent.md) (`AgentStatus::target_station`)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md) (except `StationKind` serde inside `ChatMessage.tool_calls` JSON blobs — renaming existing variants breaks deserializing stored tool calls)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs`) | ticks `WorldSim::step` every frame |
| `canvas.rs` (`src/ui/canvas.rs`) | calls `compute_lab_stations` and reads `WorldSim.agents` / `packets` |
| `protocol.rs` (`src/runtime/protocol.rs`) | maps CLI tool names/args to `StationKind` |

## See

- Source: [src/sim/world.rs](../../../src/sim/world.rs), [src/model/lab.rs](../../../src/model/lab.rs)
- Tests: [tests/protocol_parsing.rs](../../../tests/protocol_parsing.rs)
