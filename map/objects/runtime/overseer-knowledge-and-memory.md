---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Overseer and worker system prompts, embedded knowledge pack, agent memory policy and per-turn snapshots
entity: src/overseer/knowledge.rs
---

# Overseer Knowledge and Memory

What an overseer or worker is told each turn: the embedded knowledge pack, the composed system prompt, its stored memory notes, and the `[Agent Lab snapshot]` of the current state (`src/overseer/knowledge.rs`, `memory.rs`, `snapshot.rs`).

## Why this shape

Prompt composition, memory policy and snapshots are plain functions over app state, so caps and wording are tested without a CLI. The CLIs cannot query the app, so everything an agent should know must fit in its prompt; that is why every part has a byte or note cap.

## Shape

- **Knowledge pack** (`src/overseer/knowledge.rs`):
  - `ENV_OVERSEER_PACK`, `LAB_OVERSEER_PACK`, `ACTIONS_SCHEMA` and `WORKER_PACK` are embedded with `include_str!` from `src/overseer/knowledge/*.md`.
  - `write_command_lab_files` regenerates `CLAUDE.md` and `.claude/skills/agent-lab/SKILL.md` in the Command Lab folder on every start. Legacy `memory.md` and `lab_memory/` are no longer created (their constants remain for one-time import into SQLite).
  - `effective_system_prompt(agent, custom_presets, worker, memories)` builds the per-turn system prompt (pack + Role/Personality + custom instructions); `active_behavior_reminder(agent, custom_presets)` returns the compact Role/Personality block for resumed `agy` turns:
    - Lab Overseers and an `agy` EO get pack + Role/Personality + custom instructions.
    - A `claude` EO gets Role/Personality + custom instructions; it reads the pack from its cwd files.
    - Workers get Role/Personality + custom instructions, then `worker_pack(WorkerContext)` when `worker` is `Some`, then `## Notes from the user (keep in mind)` from `memories` (capped at `WORKER_NOTES_MAX_BYTES` = 2 KB, newest kept). `WorkerContext::for_agent(agent, labs, agents)` builds it; only headless chat turns (`start_turn`) pass it. Workflow steps and `start_terminal` pass `None`, because the app does not parse those replies; workflow steps load `memories` from `Store`.
    - `worker_reminder(ctx)` is a one-line version that `start_turn` prepends as `[Agent Lab]` to resumed `agy` worker turns (agy sees the system prompt only on a conversation's first turn).
  - `compose_overseer_prompt` prefixes `[Agent Lab feedback]` (if any) and `[Agent Lab snapshot]` to `[Request]`.
- **Memory policy** (`src/overseer/memory.rs`): pure functions for `normalize_note` (collapse whitespace, strip leading `YYYY-MM-DD` date prefixes), `is_duplicate`, `check_remember`, `check_replace`, `render_for_snapshot`, and `format_worker_notes`. Limits: `MAX_NOTE_CHARS` = 300 (`MAX_USER_NOTE_CHARS` = 2000 for user edits), `SOFT_NOTES` = 15, `HARD_NOTES` = 25, `UNLOCKED_BUDGET_BYTES` = 2560, `LOCKED_WARN_BYTES` = 1536, `MEMORY_TTL_DAYS` = 45, `MAX_REMEMBER_PER_REPLY` = 2, `SNAPSHOT_MEMORY_MAX_BYTES` = 4096, `WORKER_NOTES_MAX_BYTES` = 2048. Caps count unlocked notes only; locked notes belong to the user and are immune to overseer edits/deletes and TTL expiry.
- **Snapshots** (`src/overseer/snapshot.rs`):
  - `build_env_snapshot` emits the structured Memory section first (so `cap_snapshot` never truncates it in large environments), then every Lab, agent (kind, provider, permission, status, worker `session=<size> idle=<time>` `session=unknown` for Hermes, or `session=none` from `usage_stats`, last message), link, workflow, scheduler, theme, auto-watch default, custom preset names, and last the capability profile names (`Profiles: "...", ...`).
  - `build_lab_snapshot` covers one Lab header, then the structured Memory section, then that Lab's agents (with worker session size and idle time), that Lab's workflows, and custom preset names. It never lists other Labs, unassigned workflows, links, or capability profiles.
  - Agent lines in both show `profile="..."` for a Claude agent with a known profile.
  - Both show `Memory u/25 notes, x/2.5 KB, auto-removal after 45 days` (or `auto-removal off`), plus `MAINTENANCE REQUIRED` when at or above `SOFT_NOTES` or 80% of the byte budget. Both are capped at `SNAPSHOT_MAX_BYTES` (8 KB) on a char boundary and end with `TRUNCATION_MARKER` when cut.

## Connected to

- **owns:** `src/overseer/knowledge.rs`, `src/overseer/knowledge/*.md`, `src/overseer/memory.rs`, `src/overseer/snapshot.rs`, the Command Lab folder files (`CLAUDE.md`, `SKILL.md`)
- **owned-by:** [app-shell.md](../ui/app-shell.md) (`agent_memories`, `last_memory_prune`)
- **joins:** [overseer.md](overseer.md) (`Remember` / `ForgetMemory` / `ReplaceMemory` actions), [sqlite-store.md](sqlite-store.md) (`agent_memories` table), [agent.md](../agents/agent.md) (`BehaviorPreset`, `memory_auto_prune`)
- **looks-like-but-is-not:** Agent memory is not the chat transcript ([chat-and-activity.md](../agents/chat-and-activity.md)) and not the CLI session; it survives a cleared chat.

## If you change this

- **Hits:** [agent-window.md](../ui/agent-window.md) (Memory tab limits), [run-agent-turn.md](../../processes/run-agent-turn.md) (prompt composition), `src/overseer/knowledge/actions.md` (keep the schema and examples in step with `OverseerAction`), [tests/overseer.rs](../../../tests/overseer.rs)
- **Does not hit:** [provider-adapters.md](provider-adapters.md) (no adapter change; injection is app-side)

## Surfaces

| Surface | Role |
|---|---|
| Command Lab folder (`data_local_dir()/overseer`) | generated pack files (rewritten every start); legacy `memory.md` / `lab_memory/*.md` renamed to `*.migrated` after one-time import |
| SQLite `agent_memories` | written by memory actions and the Memory tab |

## See

- Source: [src/overseer/knowledge.rs](../../../src/overseer/knowledge.rs), [src/overseer/memory.rs](../../../src/overseer/memory.rs), [src/overseer/snapshot.rs](../../../src/overseer/snapshot.rs)
- Tests: [tests/overseer.rs](../../../tests/overseer.rs), [tests/db_store.rs](../../../tests/db_store.rs)
