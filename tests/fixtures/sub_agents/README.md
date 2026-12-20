# Sub-agent stream fixtures (Step 0)

Captured on 2026-12-20 with local CLIs:
- `claude` 2.1.353 (`-p --output-format stream-json --verbose --include-partial-messages --permission-mode auto --model haiku`, without `--forward-subagent-text`)
- `agy` 1.6.1 (`--output-format stream-json --mode auto -p ...`)

All files are trimmed to the relevant NDJSON lines and sanitized (prompts, workspace paths, session/conversation IDs, and personal data replaced).

## Fixtures

- `claude_single_agent.ndjson`: single foreground `Agent` call (`run_in_background: false`), including empty-input `stream_event/content_block_start`, full `assistant` `tool_use`, `task_started`, child `Bash` `tool_use`/`tool_result` with `parent_tool_use_id`, `task_notification`, and `Agent` `tool_result`.
- `claude_parallel_agents.ndjson`: two parallel `Agent` calls in one turn.
- `claude_background_agent.ndjson`: `Agent` call with `run_in_background: true`, showing immediate `tool_result` (`isAsync: true`, `status: "async_launched"`) before child execution and `task_notification`.
- `claude_auto_background_agent.ndjson`: `Agent` call with `run_in_background` omitted, auto-backgrounded by Claude 2.1.353 (`is_backgrounded: true`, immediate `tool_result` with `isAsync: true`, `status: "async_launched"`).
- `agy_single_subagent.ndjson`: single `invoke_subagent` step (`step_type: "subagent"`, `ACTIVE` without `conversation_id`, then `DONE` with `conversation_id`).
- `agy_parallel_subagents.ndjson`: two `invoke_subagent` steps (`step_index: 3` and `4`), each transitioning `ACTIVE` -> `DONE`.

## UNVERIFIED item findings

1. **`agy` spawn step `step_type` and `tool_name` (VERIFIED):**
   `step_type` is `"subagent"` (not `"tool"`), `tool_name` is `"invoke_subagent"`, and the payload is `subagent_info.subagents` (no `tool_info`). Each entry has `type_name`, `role`, `initial_prompt` on `ACTIVE`, and adds `conversation_id`, `log_uri`, `workspace_uris` on `DONE`.
2. **`agy` spawn step lifetime (VERIFIED):**
   The `subagent` step finishes immediately on launch (`DONE` arrives in ~0.14–0.94s), not when the sub-agent completes. Because `background: true` sets `defer_finish_to_turn_end: true`, the satellite stays visible until the parent turn ends.
3. **Background Claude sub-agent `tool_result` timing (VERIFIED):**
   When `run_in_background: true`, the parent's `tool_result` arrives immediately with `tool_use_result.isAsync: true` and `status: "async_launched"`, while the sub-agent runs asynchronously until `system:task_notification` (`status: "completed"`).
   - **Note:** In our hand-run capture where `run_in_background` was omitted (`None`), Claude Code 2.1.353 also auto-backgrounded the sub-agent (`is_backgrounded: true`, immediate `isAsync: true` `tool_result`). Only explicit `run_in_background: false` ran synchronously.
4. **Inner sub-agent `tool_use` without `--forward-subagent-text` (VERIFIED):**
   Yes — even without `--forward-subagent-text`, Claude emits child `assistant` messages with `tool_use` blocks (e.g. `Bash`, `SubagentHandback`) and child `user` `tool_result` messages carrying `parent_tool_use_id` set to the `Agent` call ID. In the background run, a child `assistant` `text` and `thinking` block also appeared with `parent_tool_use_id` set.
   - **Hand-run `--forward-subagent-text` observation (not committed as a fixture):** With `--forward-subagent-text`, the stream shape was similar (`assistant` blocks with `parent_tool_use_id` for child thinking and tool use); no `claude.rs` flag change was made.
5. **Overseer turn event path (VERIFIED by code trace):**
   All user chat turns, Overseer dispatches, and Auto-watch triggers for Workers, Lab Overseers, and Environment Overseer go through `AgentLabApp::start_turn` (`src/app.rs:1297`) -> `RuntimeCommand::SendPrompt` -> `TurnRunner::run_turn` (`src/runtime/manager.rs:186`) -> `run_agy_turn` / `run_claude_turn`. Overseers share the exact same event path as workers.
6. **`claude -p` `task_started` / `agent_id` (VERIFIED):**
   Yes — Claude 2.1.353 emits `system` messages with subtypes `task_started` (`task_id`, `tool_use_id`, `is_backgrounded`, `spawn_depth`, `subagent_type`), `task_progress`, `task_updated`, and `task_notification` (`status: "completed"`), and `tool_use_result.agentId` on the `Agent` `tool_result`.
7. **Nested sub-agents (STILL UNVERIFIED):**
   Not triggered in these single-depth captures (`spawn_depth: 1` observed on `task_started`).

## Resolution of Section 5.1 (`agy` key scheme)

Per Overseer decision, `agy` spawns are keyed strictly on `{id}:{index}` (dropping `{id}:{conversation_id}` entirely) so satellites appear immediately on `ACTIVE` and deduplicate cleanly on `DONE`.

Verified `{id}:{index}` stability across all captured `agy` fixtures:
- `agy_single_subagent.ndjson`:
  - Line 1 (`state: "ACTIVE"`): `step_index: 3`, `subagents[0]` (`role: "Workspace Researcher"`) -> key `step-3:0`
  - Line 2 (`state: "DONE"`): `step_index: 3`, `subagents[0]` (`role: "Workspace Researcher"`) -> key `step-3:0`
  - Byte-identical across `ACTIVE` and `DONE`.
- `agy_parallel_subagents.ndjson`:
  - Line 1 (`state: "ACTIVE"`): `step_index: 3`, `subagents[0]` (`role: "Cargo Manifest Checker"`) -> key `step-3:0`
  - Line 2 (`state: "DONE"`): `step_index: 3`, `subagents[0]` (`role: "Cargo Manifest Checker"`) -> key `step-3:0`
  - Line 3 (`state: "ACTIVE"`): `step_index: 4`, `subagents[0]` (`role: "README Checker"`) -> key `step-4:0`
  - Line 4 (`state: "DONE"`): `step_index: 4`, `subagents[0]` (`role: "README Checker"`) -> key `step-4:0`
  - Byte-identical across `ACTIVE` and `DONE` for each spawn, and distinct across concurrent spawns.
