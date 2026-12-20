# ADR 0005: Fixed concentric ring layout and station resolution

- **Status:** Accepted
- **Area:** `src/sim/world.rs`, `src/model/chat.rs`

## Decision

1. **Fixed ring geometry (`lab_agent_positions`, `ring_layout`):**
   - A Lab's overseer (`EnvOverseer` in the Command Lab, `LabOverseer` elsewhere) sits at the ring center; all other agents sit on ring slots in deterministic `(created_at, id)` order. If a Lab has no overseer, all agents sit on the ring.
   - Up to `SINGLE_RING_MAX` (8) ring agents occupy a single ring; above 8, agents split into an inner ring (`n / 3`) and an outer ring staggered by half a step, with slot 0 at the top (`-PI/2`).
   - Outer radius is capped at `RING_MAX_RADIUS` (170.0) in large Labs so usage lines to side columns stay short, but never below `required_ring_radius(n)` so avatars maintain `RING_SPACING` clearance.
2. **Live usage edges (`agent_live_edges`, `CHIP_FADE_SECS`):**
   - Activity chips emit live usage edges to laid-out stations with `glow = 1.0` while active, fading linearly to `0.0` over `CHIP_FADE_SECS` (12s) before pruning. Chips whose station is not laid out (e.g., skills past the 3-tile rack or folders past the column limit) are skipped.
3. **Station resolution (`resolve_station`, `find_station_anchor`):**
   - Matches exact `StationKind` first, then case-insensitive partial MCP name match (either direction) or exact case-insensitive skill name match.
   - `find_station_anchor` falls back to the first station of the same family, then to the Lab center.

## Consequences

- Agent positions never jitter across frames or restarts.
- Usage edges stay readable even as Labs scale in size or agent count.
