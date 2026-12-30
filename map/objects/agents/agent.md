---
type: object
cluster: agents
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Agent identity/config, provider/permission enums, live AgentStatus, and 2D AgentSimState
entity: src/model/agent.rs
---

# Agent

An AI worker living inside a Lab, intentionally split across persisted configuration (`AgentConfig`), live execution state (`AgentStatus`), and 2D physics state (`AgentSimState`).

## Why this shape

Persisting only `AgentConfig` keeps SQLite clean across restarts while allowing transient execution status (`Thinking`, `RunningTool`, `NeedsApproval`, `Error`) and frame-rate avatar animation (`AgentSimState`) to mutate continuously without disk writes.

## Shape

- `Provider`: `Agy | Claude | Hermes | Unsupported` (`src/model/agent.rs`), each with its own label, badge, `avatar_letter()` and `default_avatar()` (`Hexagon` blue for `Agy`, `RoundedSquare` orange for `Claude`, `Diamond` pink for `Hermes`, `Circle` gray for `Unsupported`). `from_str_lossy` maps a name this version does not know to `Unsupported`, never to `Agy`. `run_blocker()` gives the reason a provider cannot run (`Unsupported`) and `terminal_blocker()` the reason it has no Terminal tab. Hermes is not offered in Add Agent, the Lab Overseer picker or overseer actions yet; the Config tab lists it only for an agent that already has it. A new Hermes agent gets `qwen4`, Low and Bypass. `PermissionMode::can_run_on` leaves out Plan and Sandbox for Hermes, which cannot enforce them, and `description_for` says what a mode really does there.
- `PermissionMode`: `Plan | AcceptEdits | Auto | Sandbox | Bypass` (`src/model/agent.rs`); `is_elevated()` is true only for `Bypass`. `agy_write_warning(provider)` returns `Some(AGY_READ_ONLY_WARNING)` only for `Provider::Agy` with `Plan` or `Sandbox`.
- `BrowserAccess`: `Off | Attach` (default `Off`, `src/model/agent.rs`); persisted as `off|attach` on `agents.browser_access` (migration v10). Enforced per agent for both Claude (`--mcp-config`/`--allowedTools` only on `Attach`) and `agy` (`--settings '{"permissions":{"deny":["mcp(labbrowser/*)"]}}'` on `Off`).
- `EffortLevel`: `Low | Medium | High | XHigh | Max` (`src/model/agent.rs`).
- `AvatarShape`: `Circle | Hexagon | Diamond | RoundedSquare` (`src/model/agent.rs`).
- `AvatarImage` / `AvatarImageError` (`src/model/avatar.rs`): normalized 256×256 RGBA PNG (`Arc<[u8]>`) plus in-memory FNV-1a `key: u64` for texture caching; `AvatarImage::import` enforces file size (`MAX_AVATAR_FILE_BYTES = 20 MiB`), PNG/JPEG format sniffing, dimension/decode limits (`MAX_AVATAR_SOURCE_SIDE = 8192`, `MAX_AVATAR_DECODE_BYTES = 256 MiB`), EXIF orientation, and center-square cropping.
- `AgentConfig`: `id`, `lab_id`, `name`, `role`, `role_id: Option<String>`, `personality_id: Option<String>`, `provider`, `model: Option<String>`, `permission_mode`, `effort: Option<EffortLevel>`, `system_prompt`, `extra_dirs`, `avatar_color`, `avatar_shape`, `avatar_image: Option<AvatarImage>` (`#[serde(skip)]`, migration v11), `session_id: Option<String>` (CLI resume handle), `created_at`, `kind`, `memory_auto_prune: bool` (migration v8, `#[serde(default = "default_true")]`; controls 45-day automatic expiry of unlocked memories for overseers), `browser_access: BrowserAccess` (migration v10, `#[serde(default)]`), `capability_profile_id: Option<String>` (migration v12, `#[serde(default)]`; `None` = Full, everything loads).
- Capability profiles (`src/model/capability.rs`, [ADR 0009](../../../docs/adr/0009-capability-profiles.md)): what a Claude or `agy` agent may load. `CapabilityProfile` holds separate Claude selections (`skills`, `plugins`, `subagents`, `mcp_servers`) and `agy` selections (`agy: AgySelections` with `skills`/`mcp_servers` selections plus `excluded_plugins: BTreeSet<String>` so unknown or newly installed plugins stay loaded; legacy rows default to `All`/empty). `CapabilityCatalog` (Claude) and `AgyCapabilityCatalog` (`agy`, with per-plugin `AgyPluginInfo` carrying skills, rules, hooks and MCP servers) are stored separately and only grow. `CapabilityProfile::limits` and `agy_limits` return catalog minus selection as `CapabilityLimits`, so unknown names still load. `labbrowser` is never limited by a profile. `CapabilityProfile::unreadable` marks a profile whose stored data could not be read: it loads everything and is not written back until the user replaces it. `CapabilityState::limits_for(agent)` is the one lookup for a turn (`None` for no profile or a deleted profile).
- `BehaviorPreset` / `PresetKind` (`src/model/preset.rs`): 8 built-in Roles (`Researcher`, `Engineer`, `Reviewer`, `Architect`, `Debugger`, `QA / Tester`, `Technical Writer`, `Coordinator`) and 8 built-in Personalities (`Strict`, `Analytical`, `Creative`, `Pragmatic`, `Concise`, `Mentor`, `Skeptical`, `Proactive`), plus user-created custom presets persisted in SQLite `agent_presets`. Always composed into `effective_system_prompt` (and `active_behavior_reminder` for resumed `agy` turns). Overseers default to `role:coordinator` + `personality:analytical`.
- `AgentKind`: `Worker | LabOverseer | EnvOverseer` (`src/model/agent.rs`), stored as plain text `worker|lab_overseer|env_overseer` (migration v5); `AgentConfig.kind` has `#[serde(default)]` (`src/model/agent.rs`). Constructors `new_lab_overseer` / `new_env_overseer` (`src/model/agent.rs`) default to `PermissionMode::Plan`. `merge_saved_agent` (`src/app.rs`) always keeps the live `kind`, keeps an overseer's `lab_id`, and never moves an agent into the Command Lab. Add Agent always creates a `Worker`. The EO cannot be deleted (`Store::delete_agent` -> `DbError::Protected`); deleting an LO is allowed and it is not re-created (see [sqlite-store.md](../runtime/sqlite-store.md) backfill rule).
- `AgentStatus` (`src/model/agent.rs`): `Idle`, `Thinking`, `Waiting { model, place, after_lost_turn }` and `Loading { model }` (Hermes only; `wait_note()` is their long text), `RunningTool { tool_name, summary, target_station }`, `NeedsApproval { reason, pending_prompt }`, `Error(String)`. `target_station()` drives where the avatar walks; `attention(pending_actions)` maps user-attention states (`NeedsApproval`, `Error`, or `Idle` with pending overseer actions) to `Option<AgentAttention>` (`NeedsApproval | Error | PendingActions(usize)` with `pill_label()`), returning `None` while busy.
- `AgentSimState` (`src/model/agent.rs`): Lab-local fixed `local_pos` (center or ring slot, see [station-and-world-sim.md](../workspace/station-and-world-sim.md)), `bob_phase`, `pulse_phase`, `active_station`, `activity_label`.

## Connected to

- **owns:** Chat transcript ([chat-and-activity.md](chat-and-activity.md)), token counters ([usage-and-quotas.md](usage-and-quotas.md)), CLI `session_id`
- **owned-by:** [lab.md](../workspace/lab.md) (`AgentConfig.lab_id`), SQLite `agents` table
- **joins:** [station-and-world-sim.md](../workspace/station-and-world-sim.md) (`WorldSim.agents`), [agent-window.md](../ui/agent-window.md) (`AgentWindowState`), [workflow.md](../runtime/workflow.md) (`WorkflowStep.agent_id`)
- **looks-like-but-is-not:** `AgentWindowState` (`src/ui/agent_window.rs`) is only open-window UI state (draft text, active tab); closing the window never stops or deletes the agent.

## If you change this

- **Hits:** [sqlite-store.md](../runtime/sqlite-store.md) (`agents` table & `update_agent_session`), [provider-adapters.md](../runtime/provider-adapters.md) (maps `PermissionMode`, `EffortLevel`, `model`, `session_id` to CLI flags), [agent-window.md](../ui/agent-window.md) (`show_config_tab`), [dialogs-and-pickers.md](../ui/dialogs-and-pickers.md) (`AddAgentDialogState`), [app-shell.md](../ui/app-shell.md) (`statuses` map & event handling)
- **Does not hit:** [world-canvas.md](../ui/world-canvas.md) camera math or [lab-link-and-conduit.md](../workspace/lab-link-and-conduit.md) (except changing `agent.lab_id` changes auto-detected cross-Lab workflow conduits)

## Surfaces

| Surface | Role |
|---|---|
| `Store` (`src/db/store.rs`) | persists `AgentConfig` and `session_id` |
| `AgentLabApp` (`src/app.rs`) | owns `Vec<AgentConfig>` and `HashMap<Uuid, AgentStatus>` |
| `WorldSim` (`src/sim/world.rs`) | owns `HashMap<Uuid, AgentSimState>` |
| `agy.rs` / `claude.rs` | consumes `AgentConfig` inside `TurnRequest` |

## See

- Source: [src/model/agent.rs](../../../src/model/agent.rs), [src/model/avatar.rs](../../../src/model/avatar.rs), [src/model/capability.rs](../../../src/model/capability.rs)
- Tests: [tests/db_store.rs](../../../tests/db_store.rs)
