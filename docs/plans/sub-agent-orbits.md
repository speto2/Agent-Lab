# Plan: Sub-agent satellites orbiting their parent agent

**Branch:** `feat/sub-agent-orbits` (the Engineer creates it from `main`; never work on `main`)
**Complexity:** Medium. Parser, runtime, sim and canvas changes. No DB change.
**Status:** Approved by the user. Not yet implemented.
**Gate:** Step 0 (fixture capture) must finish before any production code is written.

## 1. Goal

When any agent in Agent Lab spawns a sub-agent, a small satellite avatar appears in that agent's Lab and orbits the parent. A line joins the satellite to the parent. The satellite fades out when the sub-agent finishes.

## 2. Scope and resolved decisions

| # | Question | Decision |
|---|---|---|
| 1 | Providers | Both `claude` and `agy`. |
| 2 | Which spawns count | Any sub-agent spawned by any agent or Overseer (Environment Overseer, Lab Overseer, worker), for example the `git-preflight` agent. No filtering by sub-agent type. Not `SendTask` and not workflow hand-offs. |
| 3 | Inner tool calls of a sub-agent | Left as today: they stay attributed to the parent agent. Do not parse `parent_tool_use_id`. |
| 4 | Lifetime | Satellite is removed when the sub-agent finishes, after a 2.5 s fade. |
| 5 | Crowding | At most 6 visible satellites per parent, plus a `+N` badge for the overflow. |
| 6 | Background sub-agents | The satellite stays until the parent's turn ends. |
| 7 | Look | Mini avatar in the parent's accent colour, a faint orbit ring, a dashed line while running that turns solid and fades on finish. |
| 8 | Interaction | Hover tooltip only. No click action and no popup panel. |
| 9 | Activity log | One `SUBAGENT` activity entry per spawn. |

### Non-goals

- No persistence. Nothing is written to SQLite and no migration is added.
- No sub-agent chat window or inspector.
- No new `StationKind`.
- No routing of a sub-agent's inner tool activity to its satellite.
- No change to `SendTask`, workflow hand-offs, conduits or packets.

### Open user decision: `--forward-subagent-text`

The Claude CLI flag `--forward-subagent-text` (documented for CLI v2.1.211 and later) makes the stream include sub-agent text and thinking blocks with `parent_tool_use_id` set.

**Do NOT add this flag to the argument list in `src/runtime/claude.rs`** (the list that currently holds `stream-json`, `--verbose`, `--include-partial-messages` near lines 29-31). Whether to pass it is a pending user decision, because it would put sub-agent text into the parent's chat. This plan works without it.

## 3. Evidence and verification status

Every fact below is labelled. "Documented" means found in vendor docs only. "Seen locally" means found in a file on the planning machine. Nothing here was captured from a `claude -p` or `agy -p` stream, which is why Step 0 exists.

| Fact | Status | Source |
|---|---|---|
| Claude's sub-agent tool is named `Agent` in `tool_use` blocks since Claude Code v2.1.63, and `Task` before that. The `system:init` tools list still shows `Task`. | Documented | https://code.claude.com/docs/en/agent-sdk/subagents |
| A real Claude `Agent` call has input keys `description`, `effort`, `model`, `prompt`, `subagent_type`. | Seen locally, in a session transcript under `~/.claude/projects/-home-ty-Documents-Agent-Lab/` (one sample, `subagent_type: general-purpose`). This is the transcript format, not `-p` stream-json output. | Local file |
| Messages from inside a Claude sub-agent carry `parent_tool_use_id` equal to the id of the `Agent` `tool_use` block. Main-thread messages carry `null`. | Documented | https://code.claude.com/docs/en/headless |
| `agy` parent agents spawn sub-agents with an `invoke_subagent` tool. | Documented | https://antigravity.google/docs/subagents/?tab=cli |
| `agy` stream steps that spawn sub-agents carry `subagent_info` instead of `tool_info`. It holds a `subagents` list whose entries have `type_name`, `role`, `conversation_id`, `log_uri`, `workspace_uris`. | Documented | https://antigravity.google/docs/cli/headless/ |
| The repo never parses `parent_tool_use_id` or `subagent_info`. | Verified by grep over `src/`, `tests/`, `map/` | Repo |
| The installed Claude CLI is 2.1.353. | Observed with `claude --version` | Local |

### UNVERIFIED list (Step 0 must resolve each item)

1. The `agy` spawn step's `step_type` and `tool_name`. Docs show only `tool_info` examples for `step_type: "tool"`.
2. The `agy` spawn step's lifetime: whether it stays `ACTIVE` while the sub-agents run, or finishes at once.
3. Background Claude sub-agents: when the `tool_result` for the `Agent` call arrives relative to the sub-agent's real completion.
4. Whether a sub-agent's own `tool_use` blocks appear in the `claude -p` stream when `--forward-subagent-text` is NOT passed.
5. Whether Overseer turns (Environment Overseer, Lab Overseer) use the same `claude.rs` and `agy.rs` event path as worker turns. Trace one before relying on it.
6. Whether `claude -p` emits `task_started` system messages or an `agent_id` field. Not needed by this plan; record it for future work.
7. Whether nested sub-agents (a sub-agent spawning its own) appear in the stream. Under this plan they would orbit the same parent.

If a real `agy` capture does not match the documented `subagent_info` shape, stop and report back to the Lab Overseer. Do not guess at the `agy` format.

## 4. Step 0: capture real fixtures (explicit gate)

No production code is written until this step is done and its findings are recorded in a short note at the top of the fixture directory (`tests/fixtures/sub_agents/README.md`).

1. Create `tests/fixtures/sub_agents/`. The existing tests embed NDJSON inline (`tests/protocol_parsing.rs:163`, `tests/cli_turns.rs:305-331`), so this directory is new. Load the files with `include_str!`.
2. Claude captures, using the argument list the app uses today (`stream-json`, `--verbose`, `--include-partial-messages`) and no `--forward-subagent-text`:
   - one `Agent` call
   - two parallel `Agent` calls in one turn
   - one `Agent` call with `run_in_background: true`
   - a prompt that makes a sub-agent use at least one tool, to answer UNVERIFIED item 4
3. One extra Claude capture WITH `--forward-subagent-text`, run by hand only, to document what the flag adds. Do not change `claude.rs` for it, and do not commit anything that implies the flag is on.
4. `agy` captures with `--output-format stream-json`: one run that invokes a sub-agent, and one that invokes two. Record the exact `step_type`, `tool_name`, `state` transitions and `subagent_info` shape.
5. Trim every capture to the lines that matter. Remove prompts, file paths, session ids and anything personal.
6. Trace one Overseer turn through `src/runtime/` to settle UNVERIFIED item 5.
7. Live CLI runs use subscription quota. Keep the prompts short.
8. Write the findings for each UNVERIFIED item (answered, or still UNVERIFIED) into the README. If any answer contradicts section 5, update this plan file before coding.

## 5. Design

### 5.1 Detection: `src/runtime/protocol.rs`

Add these next to `extract_skill_name` (`protocol.rs:225`):

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct SubAgentSpawn {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub background: bool,
}

pub fn extract_subagent_spawns(
    call_id: &str,
    tool_name: &str,
    args: Option<&Value>,
) -> Vec<SubAgentSpawn>
```

Claude rule: if `tool_name` equals `Agent` or `Task` (ASCII case-insensitive), return exactly one spawn:
- `key` is `call_id`
- `label` is `args.description`, else `args.subagent_type`, else `"sub-agent"` (trimmed, non-empty values only)
- `kind` is `args.subagent_type`, else an empty string
- `background` is `args.run_in_background` as a bool, default `false`. Note from Step 0: Claude Code 2.1.353 can also auto-background an `Agent` call when `run_in_background` is omitted, emitting an immediate `tool_result` with `tool_use_result.isAsync: true` (`status: "async_launched"`). When that async-launch result arrives, mark the satellite as deferred to turn end so background-until-turn-end holds for auto-backgrounded spawns too.

Any other tool name returns an empty `Vec`.

`agy` rule: add `ParsedStreamItem::SubAgents { id: String, spawns: Vec<SubAgentSpawn> }`. In `parse_agy_step_update` (`protocol.rs:870`), when `su.subagent_info.subagents` is a non-empty array, push `SubAgents` before the `match step_type` block, so the check does not depend on the unverified `step_type`:
- `id` is `step-{step_index}`, the same scheme the `tool` branch uses
- one spawn per array entry
- `key` is `{id}:{index}` (stable across `ACTIVE` and `DONE`, since `agy` omits `conversation_id` on `ACTIVE` and populates it on `DONE`)
- `label` is `role`, else `type_name`, else `"sub-agent"`
- `kind` is `type_name`, else an empty string
- `background` is `true`, because `agy` sub-agents are concurrent sessions

The existing `ToolUse` / `ToolResult` handling of the same step is not changed. If Step 0 shows that `agy` repeats `subagent_info` on both `ACTIVE` and `DONE` updates, the downstream upsert by `key` handles the repeat.

### 5.2 Event: `RuntimeEvent::SubAgentSpawned`

Add to the `RuntimeEvent` enum (`protocol.rs:106`):

```rust
SubAgentSpawned {
    agent_id: Uuid,
    key: String,
    label: String,
    kind: String,
    background: bool,
},
```

Emit it from both runtimes:
- `src/runtime/claude.rs`, in the `ParsedStreamItem::ToolUse` arm (`claude.rs:229-262`). Call `extract_subagent_spawns(&id, &name, args.as_ref())` before `id` and `name` are moved into `ToolStarted`. Send `SubAgentSpawned` for each spawn only inside the existing `if is_new || refined` block, so the empty-input stream-start report and the full-message report resolve to one satellite (the second report refines the label).
- `src/runtime/agy.rs`, in the same `ToolUse` arm (`agy.rs:235-266`) with the same logic, plus a new `ParsedStreamItem::SubAgents` arm that sends one `SubAgentSpawned` per spawn. Deduplicate with the existing `seen_tools`-style map, keyed by spawn `key`.

Do not change any other argument or behaviour in `claude.rs`. In particular do not add `--forward-subagent-text`.

### 5.3 Sim model: `src/sim/world.rs`

```rust
pub const SUB_AGENT_FADE_SECS: f32 = 2.5;
pub const SUB_AGENT_MAX_VISIBLE: usize = 6;
pub const SUB_AGENT_ORBIT_RADIUS: f32 = 28.0;
pub const SUB_AGENT_OMEGA: f32 = 0.9;

#[derive(Debug, Clone)]
pub struct SubAgentSim {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub spawned_at: f32,
    pub finished_at: Option<f32>,
    pub defer_finish_to_turn_end: bool,
}
```

Add `pub sub_agents: HashMap<Uuid, Vec<SubAgentSim>>` to `WorldSim` (struct at `world.rs:87`, `Default` at `world.rs:96`). The key is the parent agent id. Satellites never go into `WorldSim.agents` or any `lab_agents` list, because the ring guide radii (`canvas.rs:978-998`) and the layout depend on those.

Methods on `WorldSim`:
- `record_subagent_spawned(&mut self, agent_id, key, label, kind, background)`: upsert by `key`. A repeated key updates `label` and `kind` and leaves `spawned_at` alone. A new key is appended with `finished_at: None` and `defer_finish_to_turn_end: background`.
- `record_tool_finished(&mut self, agent_id, call_id)` (existing, `world.rs:195`): also find a satellite whose `key == call_id` for that agent. If it is not `defer_finish_to_turn_end` and `finished_at` is `None`, set `finished_at = Some(self.elapsed)`.
- `record_status_changed(&mut self, agent_id, status)` (existing, `world.rs:110`): in the not-busy branch, set `finished_at = Some(self.elapsed)` on every satellite of that agent that is still unfinished. This covers cancel, failure and a missing result.
- `step` (`world.rs:286`): drop satellites where `finished_at` is older than `SUB_AGENT_FADE_SECS`, drop empty `Vec`s, and `retain` only parents in `valid_ids`, next to the existing retains at `world.rs:342-345`.

Orbit angle, a pure function so it can be unit-tested without egui:

```rust
pub fn sub_agent_orbit_angle(slot: usize, visible: usize, elapsed: f32) -> f32 {
    let n = visible.max(1) as f32;
    std::f32::consts::TAU * (slot as f32) / n + elapsed * SUB_AGENT_OMEGA
}

pub fn sub_agent_orbit_offset(slot: usize, visible: usize, elapsed: f32) -> [f32; 2] {
    let a = sub_agent_orbit_angle(slot, visible, elapsed);
    [a.cos() * SUB_AGENT_ORBIT_RADIUS, a.sin() * SUB_AGENT_ORBIT_RADIUS]
}
```

- Satellites of a parent are ordered by `spawned_at`, then `key`. `visible = min(len, SUB_AGENT_MAX_VISIBLE)`. Slot `i` is the index in that order. Finished-but-fading satellites keep their slot until pruned, so the others do not jump.
- The overflow count is `len - visible` and feeds the `+N` badge.
- `SUB_AGENT_ORBIT_RADIUS` and `SUB_AGENT_OMEGA` are starting values (world px, radians per second). The avatar radius is `16 * zoom` (`canvas.rs:1082`) and `RING_SPACING` is 60 (`world.rs:445`). Tune them at the minimum Lab size so satellites clear the parent and do not collide with ring neighbours.

### 5.4 App hooks: `src/app.rs`

1. `runtime_event_agent` (`app.rs:91`): add `RuntimeEvent::SubAgentSpawned { agent_id, .. }` to the first or-pattern so it returns `Some(*agent_id)`. The match is exhaustive, so the build fails until this is done.
2. `drain_runtime_events` (match starts around `app.rs:535`): add an arm that finds the agent's `lab_id` the same way the `ToolStarted` arm does (`app.rs:797-802`), calls `self.sim.record_subagent_spawned(...)`, and calls `self.push_activity(agent_id, "SUBAGENT", label.clone(), None)` once per new key (skip the activity entry when the key already exists, so a refined report does not log twice).
3. `forget_agent` (`app.rs:1148`): add `self.sim.sub_agents.remove(&agent_id);` beside the existing `self.sim.agents.remove(&agent_id);` and `self.sim.agent_chips.remove(&agent_id);` lines.

### 5.5 Rendering: new `src/ui/sub_agents.rs`

Register `pub mod sub_agents;` in `src/ui/mod.rs`. `canvas.rs` is already 2,958 lines, so only one call site is added there.

```rust
pub fn draw_sub_agent_orbits(
    painter: &egui::Painter,
    camera: &CanvasCamera,
    rect: egui::Rect,
    lab: &Lab,
    lab_agents: &[&AgentConfig],
    sim: &WorldSim,
    pal: &theme::ThemePalette,
    pointer: Option<egui::Pos2>,
) -> Option<String>
```

The return value is tooltip text for the hovered satellite. Call it once per Lab in `show_world_canvas`, after the live-edge loop (`canvas.rs:999-1022`) and before the avatar loop (`canvas.rs:1025`), and merge a returned tooltip into the existing `hover_tooltip` only when no avatar is hovered.

For each parent in `lab_agents` that has satellites and a `sim.agents` entry:
- Parent centre is `lab.canvas_pos + local_pos` through `camera.world_to_screen`, the same transform the live edges use.
- A faint orbit ring: `painter.circle_stroke` at `SUB_AGENT_ORBIT_RADIUS * zoom` using `pal.border_subtle`, low alpha.
- Each visible satellite sits at the parent centre plus `sub_agent_orbit_offset(slot, visible, sim.elapsed) * zoom`.
- A dashed line from parent to satellite while running, via `draw_dashed_line` (`canvas.rs:2233`). When finished, a solid thin line, with the stroke alpha and the satellite alpha both scaled by `1 - (elapsed - finished_at) / SUB_AGENT_FADE_SECS`.
- The satellite is a mini avatar (about 40% of `16 * zoom`) in the parent's accent colour, with a gentle pulse while running.
- A `+N` badge next to the parent when the overflow count is above zero.
- A hover tooltip with `label` and `kind` when the pointer is within the satellite radius plus a small margin.
- No click handling. Clicks pass through, so `OpenAgent` hit-testing for avatars is unchanged.
- Skip the whole pass when `camera.zoom < 0.55` (the ring guide cutoff at `canvas.rs:978`) or when the Lab is collapsed (the collapsed body is drawn by `draw_collapsed_lab_body`). The minimap is unchanged.
- Use only `theme::ThemePalette` colours (`color_running`, `color_handoff`, `border_subtle`) and the parent's existing accent colour logic from `draw_agent_avatar` (`canvas.rs:1833`). Do not hard-code colours.
- Guard every geometry value with finite checks, as the existing canvas tests assert.

## 6. Ordered implementation steps

0. Step 0 above. Gate.
1. Write failing tests: `tests/protocol_parsing.rs` cases from section 7.
2. Protocol code: `SubAgentSpawn`, `extract_subagent_spawns`, `ParsedStreamItem::SubAgents`, the `agy` parse branch, `RuntimeEvent::SubAgentSpawned`.
3. Runtime emit in `claude.rs` and `agy.rs`. Fix every non-exhaustive match the compiler reports.
4. Write failing sim unit tests in `src/sim/world.rs`, then the sim code.
5. App hooks (`runtime_event_agent`, drain arm, `forget_agent`). Extend the attribution test.
6. Renderer in `src/ui/sub_agents.rs` and its call site. Tune radius and speed at the minimum Lab size.
7. UI render tests in `tests/ui_rendering.rs`.
8. Update the map cards (section 8), then run the link check.
9. Verification (section 9).

## 7. Test plan, file by file

### `tests/protocol_parsing.rs`

- `extract_subagent_spawns_matches_agent_and_task_case_insensitively`
- `extract_subagent_spawns_ignores_other_tools` (`Read`, `Bash`, `Skill`, an MCP tool)
- `extract_subagent_spawns_label_falls_back_description_then_type_then_default`
- `extract_subagent_spawns_reads_run_in_background`
- A parsed Claude fixture line yields `ParsedStreamItem::ToolUse` with the expected name and args, and the spawn extracted from it matches.
- A parsed `agy` fixture with `subagent_info` and two entries yields `ParsedStreamItem::SubAgents` with two spawns, keys built from the step id and each `conversation_id`.
- An `agy` entry without `conversation_id` falls back to the index key.
- An `agy` step without `subagent_info` yields no `SubAgents` item.
- Fixture assertions use the files captured in Step 0, so their final names depend on that step.

### `tests/cli_turns.rs`

- A fake-CLI turn whose stream contains an `Agent` tool call sends exactly one `SubAgentSpawned` even when the call is reported twice (stream-start event with empty input, then the full message), mirroring the existing duplicate-report test near `cli_turns.rs:305-313`.
- Repeat for `agy` with a `subagent_info` step reported on both `ACTIVE` and `DONE`.

### `src/sim/world.rs` (unit tests in the file)

- `spawn_creates_a_satellite_and_a_repeated_key_upserts`
- `finish_marks_the_satellite_and_step_prunes_it_after_the_fade`
- `background_satellite_ignores_an_early_tool_result_and_clears_when_the_agent_stops_being_busy`
- `agent_going_idle_finishes_every_unfinished_satellite`
- `deleting_an_agent_drops_its_satellites`
- `satellites_do_not_change_agent_ring_positions`
- `orbit_angle_is_deterministic_and_evenly_spaced`
- `fading_satellites_keep_their_orbit_slot_until_pruned`

### `tests/ui_rendering.rs`

- Extend `runtime_events_are_attributed_to_their_agent` (line 581) with a `SubAgentSpawned` case.
- `canvas_renders_sub_agent_satellites_across_zoom_levels`: modelled on `rich_canvas_renders_expanded_and_collapsed_labs_across_zoom_levels` (line 664). Render with 0, 1, 6 and 9 satellites at zoom values from 0.35 to 2.0, expanded and collapsed, asserting no panic and finite geometry.
- A Command Lab Overseer at the ring centre with satellites renders without error.
- With 9 satellites the rendered text contains `+3` (use the existing `rendered_texts` / `frame_texts` helpers, around line 987).
- Ring guide radii are the same with and without satellites.

## 8. `map/` cards to update

| Card | Change |
|---|---|
| `map/objects/workspace/station-and-world-sim.md` | Document `WorldSim.sub_agents`, `SubAgentSim`, the orbit functions, the finish rules and the prune. Note that satellites are not in `sim.agents`. |
| `map/objects/ui/world-canvas.md` | Add the satellite pass to the paint pipeline between live edges and avatars, and the new `sub_agents.rs` module. |
| `map/objects/runtime/stream-protocol.md` | Add `RuntimeEvent::SubAgentSpawned`, `SubAgentSpawn`, `extract_subagent_spawns` and `ParsedStreamItem::SubAgents`. Update the variant count in the `RuntimeEvent` bullet. |
| `map/objects/ui/app-shell.md` | Note the new `drain_runtime_events` arm, the `runtime_event_agent` entry and the `forget_agent` cleanup. |
| `map/processes/run-agent-turn.md` | Add the sub-agent spawn and finish flow inside a turn. |
| `map/effects/CONTEXT.md` | Add a row for sub-agent visuals: cards to open, tests to run (`protocol_parsing`, `cli_turns`, `ui_rendering`) and what is usually untouched (`sqlite-store`, `workflow`). |

Do not edit `map/objects/CONTEXT.md` or `map/processes/_index.md` unless a new card is added. No new card is planned. Run `python3 -I map/_tools/links.py .` after the edits.

## 9. Files affected (summary)

| Area | Path | Change |
|---|---|---|
| Protocol | `src/runtime/protocol.rs` | `SubAgentSpawn`, `extract_subagent_spawns`, `ParsedStreamItem::SubAgents`, `agy` parse branch, `RuntimeEvent::SubAgentSpawned` |
| Runtime | `src/runtime/claude.rs`, `src/runtime/agy.rs` | Emit `SubAgentSpawned`. Do not touch the CLI argument list. |
| Sim | `src/sim/world.rs` | `SubAgentSim`, `WorldSim.sub_agents`, record, finish, prune, orbit functions, constants |
| App | `src/app.rs` | `runtime_event_agent`, drain arm, `forget_agent` |
| UI | `src/ui/sub_agents.rs` (new), `src/ui/mod.rs`, `src/ui/canvas.rs` | Draw pass and one call site |
| Tests | `tests/protocol_parsing.rs`, `tests/cli_turns.rs`, `tests/ui_rendering.rs`, `tests/fixtures/sub_agents/*` (new), unit tests in `src/sim/world.rs` | As in section 7 |
| Map | the six cards in section 8 | Documentation |

## 10. Verification

Record a baseline before step 1 (pass count and warning count), then verify at the end.

```bash
cargo test
cargo test --test protocol_parsing
cargo test --test cli_turns
cargo test --test ui_rendering
cargo test --lib
cargo clippy -- -D warnings
rustfmt --edition 2021 <touched files only>
python3 -I map/_tools/links.py .
```

- Run the full `cargo test` once after the last edit.
- Do not run `cargo fmt` on the whole crate: `main` is not rustfmt-clean, so format only the files you touched.
- Do not use `--no-verify` or bypass hooks.

## 11. Risks and edge cases

| Risk | Likelihood | Mitigation |
|---|---|---|
| `agy` spawn step differs from the docs (`step_type`, `tool_name`, step lifetime) | Medium | Detect on `subagent_info` presence only. Step 0 gates the work. |
| A satellite gets stuck because a result never arrives | Medium | Finish on not-busy status, which covers cancel and failure. |
| Background Claude sub-agent returns its `tool_result` early | Medium | `defer_finish_to_turn_end` when `run_in_background` is true. |
| Claude changes the tool name again | Low | Match `Agent` and `Task` case-insensitively, covered by tests. |
| Nested sub-agent spawns appear in the stream | Low | They orbit the same parent. Acceptable. Check in Step 0. |
| Orbit overlaps ring neighbours or station tiles | Medium | Small radius, 6-satellite cap, hidden below zoom 0.55. Check at minimum Lab size. |
| Non-exhaustive match after adding the variant | Low | The compiler flags each site. The attribution test covers the new variant. |
| The same spawn is reported twice | Low | The `is_new \|\| refined` gate plus upsert by `key`. |
| Per-frame cost with many satellites | Low | At most 6 drawn per parent. No per-frame allocation beyond a small `Vec`. |
| A spawn is missing from the stream because the CLI does not forward it (for example `git-preflight`) | Medium | A satellite appears whenever the `Agent` call is in the stream. Nothing is invented. |
| Overseer turns use a different event path than workers | Unknown | UNVERIFIED item 5. Trace it in Step 0. |
| Orbit slot snapping when the visible satellite count changes (e.g., on spawn or prune) | Low | Known limitation: acceptable per review; satellites re-space evenly around the orbit ring when `visible` changes. |

## 12. Constraints for the Engineer

- Create `feat/sub-agent-orbits` from `main`. Do not commit to `main`.
- Do not add `--forward-subagent-text` to `claude.rs`.
- No new SQLite tables, columns or `app_settings` keys.
- Source in `src/` is the source of truth. If this plan disagrees with the code, trust the code and report the difference to the Lab Overseer.
- Report back with `ReportToOverseer` at each blocker, and when Step 0 finishes.
