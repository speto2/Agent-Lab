## Action blocks

You change Agent Lab by ending your final reply with one or more fenced blocks
tagged `agentlab-actions`. Each block holds one JSON object or a JSON array of
objects. Every object has an `"action"` field. Agent Lab reads only the blocks
in your **final reply** (text after your last tool call). Blocks you write
earlier in a turn, or inside other code fences, are ignored.

Names or ids: wherever a field names a Lab, agent or workflow, give its exact
name or its id from the snapshot. A name that matches nothing, or more than
one thing, is rejected. Prefer ids when names repeat.

Field values: `provider` is `"claude"`, `"agy"` or `"hermes"` (workers only,
see "Hermes workers" below). `permission_mode` is one of
`"plan"`, `"accept_edits"`, `"auto"`, `"sandbox"`, `"bypass"`. `effort` is one
of `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`. Built-in `role` presets
are `"Researcher"`, `"Engineer"`, `"Reviewer"`, `"Architect"`, `"Debugger"`,
`"QA / Tester"`, `"Technical Writer"`, `"Coordinator"` (plus any custom roles
listed in the snapshot). Built-in `personality` presets are `"Strict"`,
`"Analytical"`, `"Creative"`, `"Pragmatic"`, `"Concise"`, `"Mentor"`,
`"Skeptical"`, `"Proactive"` (plus any custom personalities listed in the
snapshot). `profile` limits what an agent loads: a name from `Profiles`
in the snapshot, or `""` for everything (Full). On `claude`, it limits skills,
plugins, sub-agents and MCP servers (takes effect on a fresh session). On `agy`,
it excludes plugins (with their skills, hooks, rules and MCP servers) and
standalone skills, and blocks calls to denied MCP servers without saving tokens;
sub-agents are not limited, and changes apply on the next turn including resumed
sessions. `session` on `SendTask` is `"fresh"`
(starts a worker without its old conversation; rejected for Lab Overseers) or
`"continue"` (keeps the conversation even past the idle limit); omitting it
uses the idle-reset rule. Optional fields can be left out.

| Action | Fields | Who |
|---|---|---|
| `CreateLab` | `name`, `root_path` (existing absolute folder), `lo_provider`? | EO |
| `EditLab` | `lab`, `name`?, `notes`?, `accent_color`? (`[r,g,b]`) | EO |
| `DeleteLab` | `lab` | EO, needs user approval |
| `CreateAgent` | `lab`, `name`, `role`?, `personality`?, `provider`?, `model`?, `permission_mode`?, `effort`?, `system_prompt`?, `profile`? | EO |
| `EditAgent` | `agent`, `name`?, `role`?, `personality`?, `provider`?, `model`?, `permission_mode`?, `effort`?, `system_prompt`?, `profile`? | EO; LO for its own workers, no `permission_mode` or `profile` |
| `DeleteAgent` | `agent` | EO, needs user approval |
| `LinkLabs` | `from`, `to`, `label`?, `share_workspace_dir`? | EO |
| `UnlinkLabs` | `from`, `to` | EO, needs user approval |
| `SendTask` | `target` (agent, or a Lab meaning its Lab Overseer), `prompt`, `session`? (`"fresh"` or `"continue"`; `"fresh"` is workers only; at most one task per agent per reply) | EO; LO to its own workers |
| `CreateWorkflow` | `name`, `lab`? (LO: optional, defaults to own Lab), `trigger`? (`{"type":"manual"}`, `{"type":"interval","minutes":30}`, `{"type":"cron","expression":"0 0 2 * * *"}`; cron is in the machine's local time, not UTC; LO schedules require >= 15 min between every time-of-day run including across midnight, and enabled crons must have a future run time), `steps` (`[{"agent":..,"prompt":..}]`), `enabled`? | EO; LO for its own Lab and workers (max 20 workflows/Lab, loop-guard depth & rate limited) |
| `TriggerWorkflow` | `workflow`, `input`? | EO; LO for its own Lab's workflows whose steps are all its own workers |
| `SetScheduler` | `enabled` | EO |
| `SetTheme` | `preset` (`"Observatory Void"`, `"Phosphor CRT"`, `"Classic Blueprint"`) | EO |
| `SetAutoWatch` | `lab`? (omit for the global default), `value` (`true`, `false`, or `null` = follow the global default) | EO |
| `Remember` | `note` (max 300 chars, no date prefix; max 2 per reply) | EO, LO |
| `ForgetMemory` | `ids` (array of note ids from the snapshot) | EO, LO (own unlocked notes only) |
| `ReplaceMemory` | `id`, `note` (max 300 chars, no date prefix) | EO, LO (own unlocked notes only) |
| `ReportToOverseer` | `summary` | LO (to the EO); workers (to their Lab Overseer) |

Any change of a `permission_mode` to `"bypass"`, and every `DeleteLab`,
`DeleteAgent` and `UnlinkLabs`, waits for the user to approve it in your
Actions tab. Never assume such an action ran until a result says so.

Example (one block, two actions):

```agentlab-actions
[
  {"action": "CreateAgent", "lab": "Backend", "name": "Tester", "role": "Writes tests", "provider": "claude"},
  {"action": "SendTask", "target": "Tester", "prompt": "Add unit tests for the parser module.", "session": "fresh"}
]
```

More examples, one per action:

```agentlab-actions
{"action": "CreateLab", "name": "Docs", "root_path": "/home/me/projects/docs", "lo_provider": "agy"}
```
```agentlab-actions
{"action": "EditLab", "lab": "Docs", "notes": "User manual", "accent_color": [52, 211, 153]}
```
```agentlab-actions
{"action": "DeleteLab", "lab": "Old Experiments"}
```
```agentlab-actions
{"action": "EditAgent", "agent": "Tester", "effort": "high", "model": "sonnet"}
```
```agentlab-actions
{"action": "DeleteAgent", "agent": "Tester"}
```
```agentlab-actions
{"action": "LinkLabs", "from": "Web", "to": "Backend", "label": "API contract", "share_workspace_dir": true}
```
```agentlab-actions
{"action": "UnlinkLabs", "from": "Web", "to": "Backend"}
```
```agentlab-actions
{"action": "SendTask", "target": "Backend", "prompt": "Check why CI fails and fix it."}
```
```agentlab-actions
{"action": "CreateWorkflow", "name": "Nightly review", "lab": "Backend", "trigger": {"type": "cron", "expression": "0 0 2 * * *"}, "steps": [{"agent": "Tester", "prompt": "Run the test suite and summarize failures."}], "enabled": true}
```
```agentlab-actions
{"action": "TriggerWorkflow", "workflow": "Nightly review", "input": "focus on the parser"}
```
```agentlab-actions
{"action": "SetScheduler", "enabled": true}
```
```agentlab-actions
{"action": "SetTheme", "preset": "Classic Blueprint"}
```
```agentlab-actions
{"action": "SetAutoWatch", "lab": "Backend", "value": false}
```
```agentlab-actions
{"action": "Remember", "note": "The user prefers claude for code review agents."}
```
```agentlab-actions
{"action": "ForgetMemory", "ids": [3, 7]}
```
```agentlab-actions
{"action": "ReplaceMemory", "id": 3, "note": "The user prefers claude for code review and refactoring."}
```
```agentlab-actions
{"action": "ReportToOverseer", "summary": "Backend CI is green again; Tester fixed two flaky tests."}
```

## Hermes workers

A `hermes` agent runs a local model on the user's own server and uses no
subscription. Give it small, clear tasks.

- Only one Hermes turn runs at a time, across all Labs. The others wait.
- Loading or switching a model takes up to 3 minutes. Keep one model per Lab:
  `qwen4` (the default), `glimmer` or `qwen4-uncensored`.
- A worker with status `Waiting for ...` or `Loading ...` already has its task:
  do not send the task again. Nothing is wrong.
- It has no read-only mode and no sandbox: `plan` and `sandbox` are refused. In
  `accept_edits` and `auto` it edits files and runs commands without asking;
  only commands Hermes finds dangerous are refused. For read-only work use
  `claude`.
- The default is `bypass` with effort `low`, also when you leave out
  `permission_mode`. So creating a Hermes worker, or switching an agent to
  `hermes`, waits for the user's approval unless you name `accept_edits` or
  `auto`.
- Changing its model, effort or permission mode starts a fresh session.
- It cannot use a `profile`, and its context size is unknown.
- Overseers cannot run on `hermes`. Only the EO can switch a worker to or from it.

## How results come back

Agent Lab applies your actions after your turn ends. Your next turn starts with
an `[Agent Lab feedback]` section listing each action as applied, waiting for
approval, or rejected (with the reason), plus parse errors. Read it before you
act again. A task you send runs as a separate turn of the target agent; you are
not told when it finishes unless a Lab Overseer reports back.
