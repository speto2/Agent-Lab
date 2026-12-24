---
type: process
status: verified
verified_date: 2026-12-23
verified_ref: working-tree
description: Phone or laptop request -> loopback server -> UI thread -> reply, including pairing, sends and approvals
consumes: [../objects/runtime/remote-access.md, ../objects/agents/agent.md]
produces: [../objects/agents/chat-and-activity.md, ../objects/runtime/sqlite-store.md]
---

# remote-request

Answers one HTTP request from a paired device with the same code that handles a click on the PC.

## Input -> Movement -> Output

Input is a request that `tailscale serve` forwards to `127.0.0.1:<remote_port>`. Movement turns it into a `RemoteCommand`, queues it, wakes egui and waits for the UI thread. Output is a JSON reply, and for actions also a turn, a cancel, a resolved approval and a `REMOTE` activity entry.

## Why this shape

`AgentLabApp` is the only owner of agent state, so the server asks it instead of keeping a copy. Decisions and accepted risks: [ADR 0008](../../docs/adr/0008-remote-web-access.md).

## Steps

1. The page (`src/remote/assets/app.js`) calls `/api/*` with its device token, every 2 seconds while it is visible and once per tap.
2. The router (`src/remote/server.rs`) checks that a bearer token is present, parses the body and calls `RemoteBridge::call` (`src/remote/mod.rs`).
3. The bridge queues the command, paired devices apart from strangers, requests a repaint and waits up to `REPLY_TIMEOUT`. A caller that waits longer gets `504`.
4. `AgentLabApp::update` calls `drain_remote_requests` (`src/app/remote.rs`). `RemoteInbox::next_waiting` skips requests whose caller has gone.
5. `run_remote_command` (`src/app/remote/act.rs`) answers a ping or a pairing. For everything else, `run_remote_action` first matches the token against the paired devices.
6. The action runs:
   - **Read:** `remote_overview` or `remote_messages` (`src/app/remote/read.rs`). The reply is `unchanged` when the caller already has that version.
   - **Send:** refused when the agent is busy or has a terminal open. Otherwise `send_prompt_to_agent`, then `Thinking` at once.
   - **Stop:** `stop_agent` (`src/app/overseer.rs`), the same path as Stop on the PC. It sends `RuntimeCommand::CancelAgent`, and the overseer is told once.
   - **Overseer action:** `resolve_pending_action`.
   - **Permission block:** the `block` id must match. Then `approve_once`, `switch_permission_mode` or `dismiss_approval` (`src/app/turns.rs`).
7. Each change adds a `REMOTE` entry with the device name to the agent's activity log, without message text.
8. The router maps the `RemoteReply` or `Refusal` to a status code and JSON.

## If you change this

- **Hits:** [remote-access.md](../objects/runtime/remote-access.md), [app-shell.md](../objects/ui/app-shell.md), [overseer-guard-and-watch.md](../objects/runtime/overseer-guard-and-watch.md) (`approve_once` reuses the blocked origin), [tests/remote_server.rs](../../tests/remote_server.rs), `src/app/remote/tests.rs`
- **Does not hit:** [stream-protocol.md](../objects/runtime/stream-protocol.md), [workflow.md](../objects/runtime/workflow.md)

## Surfaces

| Surface | Role |
|---|---|
| `127.0.0.1:47600` (`remote_port`) | the only listening address |
| `tailscale serve` | HTTPS for the owner's devices, set up outside the app |
| `app_settings` (`remote_device_tokens`) | paired devices with token hashes |

## See

- Objects: [remote-access.md](../objects/runtime/remote-access.md), [overseer.md](../objects/runtime/overseer.md)
- Processes: [run-agent-turn.md](run-agent-turn.md)
- Source: [src/remote/mod.rs](../../src/remote/mod.rs), [src/remote/server.rs](../../src/remote/server.rs), [src/app/remote.rs](../../src/app/remote.rs), [src/app/remote/act.rs](../../src/app/remote/act.rs), [src/app/remote/read.rs](../../src/app/remote/read.rs)
