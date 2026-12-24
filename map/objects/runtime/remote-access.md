---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-23
verified_ref: working-tree
description: Loopback-only HTTP server, device pairing, phone page and the bounded request/reply bridge that lets the UI thread answer it
entity: src/remote/mod.rs
---

# Remote Access

Optional web server (`RemoteServer` in `src/remote/server.rs`) on `127.0.0.1`, off by default, whose every request is answered by the UI thread. Paired devices use it to list agents, read chats, send, stop and approve. Only the page files, `GET /api/ping` and `POST /api/pair` work without a device token.

## Why this shape

`AgentLabApp` is the only owner of agent state, so the server holds none. It passes a `RemoteRequest` through a bounded channel, wakes egui, and waits for a `oneshot` reply. A caller that gave up closes its reply channel, which is how the app knows not to run that request later.

## Shape

- **Bridge (`src/remote/mod.rs`):** `RemoteBridge::call` queues a `RemoteCommand`, wakes the app and waits up to `REPLY_TIMEOUT` (5 seconds, including time spent waiting for queue space). There are two queues, so strangers cannot hold up a paired device: `REQUEST_QUEUE` (64) for requests whose token matches a paired device, and `STRANGER_QUEUE` (8) for pings, pairing and unknown tokens. The bridge reads the device list through a `watch` channel only to pick the queue; it authorizes nothing. Every failure is `NoAnswer`, which the server returns as `504`.
- **Inbox (`src/remote/mod.rs`):** `RemoteInbox::next_waiting` is the only way to take a request. It serves paired devices first, and it drops requests whose caller has gone. It also drops any older than the reply timeout by wall clock, because Tokio timers stop while the PC is suspended.
- **Server (`src/remote/server.rs`):** `RemoteServer::start` binds on the calling thread, so a port conflict returns `RemoteError::PortInUse` at once. It then serves on its own `remote-server` thread with a current-thread Tokio runtime. Dropping `RemoteServer` ends open connections, joins the thread and closes the port.
- **App side (`src/app/remote.rs`):** `sync_remote_access` runs every frame and starts, stops or moves the server when `AppSettings::remote_enabled` or `remote_port` differ from what was last requested. A failed start is not retried until the user changes a setting or clicks **Apply** (`apply_remote_port`). `drain_remote_requests` hands each request to `run_remote_command` and answers at most `REQUEST_QUEUE + STRANGER_QUEUE` requests per frame.
- **Pairing (`src/remote/auth.rs`):** `PairingCode` is 8 characters, lives in memory for 10 minutes, works once and locks after 5 wrong tries. Tries on an expired code do not count. Stopping the server voids it. A pairing returns a random token; only its SHA-256 hash is stored, as `PairedDevice` in the `app_settings` key `remote_device_tokens`. `Secret` hides codes, tokens and sent text from `Debug`.
- **Authorization:** the server only checks that a bearer token is present. `run_remote_action` (`src/app/remote/act.rs`) checks it against the paired devices on the UI thread, before any read or change, so removing a device in Settings works on its next request.
- **Reads (`src/app/remote/read.rs`, types in `src/remote/view.rs`):** the overview lists every agent, including the Environment Overseer in the Command Lab on purpose, plus the stall list: permission blocks, agent errors, pending actions, and actions refused or workflow runs failed in the last 24 hours. Messages are the last 50 from memory. Both carry a version, a hash of the full content shown, and a request with the same `v` gets `unchanged`.
- **Actions (`src/app/remote/act.rs`):** a send is refused while the agent is busy or its terminal has not been reported closed (`terminal_blocks_turns`), and sets `Thinking` at once, so a double tap starts one turn. Approvals go through `resolve_pending_action`. A permission answer must carry the `block` id of the request it was shown, or it gets `409`. That id uses `AgentLabApp::status_times`, not the activity log, which drops old entries. Allowing a block once calls the same `approve_once` as the PC, which keeps the blocked turn's `TaskOrigin`. Each change adds a `REMOTE` entry to the agent's activity log.
- **Refusals:** every `Refusal` maps to one status code in `src/remote/server.rs`, with its message as `{"error": ...}`. Bodies over 64 KiB get `413`.
- **Page (`src/remote/assets/`):** plain HTML, CSS and JavaScript, embedded with `include_str!`. It polls every 2 seconds while visible. Agent text is untrusted, so it is only ever inserted as text, and a strict `Content-Security-Policy` is sent.
- **Status:** `RemoteStatus` in `SettingsPanelState::remote_status` feeds the **Remote** settings tab.

## Connected to

- **owns:** `RemoteBridge`, `RemoteInbox`, `RemoteRequest`, `RemoteCommand`, `RemoteAction`, `RemoteReply`, `Refusal`, `RemoteServer`, `RemoteStatus`, `PairingCode`, `PairedDevice`, `Overview`, `Stall`
- **owned-by:** [app-shell.md](../ui/app-shell.md) (`RemoteAccess` in `src/app/remote.rs`)
- **joins:** [theme-and-settings.md](../ui/theme-and-settings.md) (`remote_enabled`, `remote_port`, Remote tab), [overseer.md](overseer.md) (`resolve_pending_action`, action log), [chat-and-activity.md](../agents/chat-and-activity.md) (messages, `REMOTE` entries), [sqlite-store.md](sqlite-store.md) (`remote_device_tokens`)
- **looks-like-but-is-not:** [browser-watcher.md](browser-watcher.md) is a loopback *client* of Chrome; this is a loopback *server*. It does not use the `RuntimeEvent` bus.

## If you change this

- **Hits:** [app-shell.md](../ui/app-shell.md) (a new `RemoteAction` needs an arm in `run_remote_action`), `src/remote/assets/app.js` (reads the JSON field names of `src/remote/view.rs`), [tests/remote_server.rs](../../../tests/remote_server.rs), `src/app/remote/tests.rs`
- **Does not hit:** [sqlite-store.md](sqlite-store.md) schema (devices are one JSON setting), [provider-adapters.md](provider-adapters.md)

## Surfaces

| Surface | Role |
|---|---|
| `src/app/remote.rs` | starts and stops the server, answers requests |
| `src/ui/settings_panel.rs` | switch, port, status, pairing code, device list |
| Paired phones and laptops | open `/` and call `/api/*` |

## See

- Decisions: [ADR 0008](../../../docs/adr/0008-remote-web-access.md)
- Flow: [remote-request.md](../../processes/remote-request.md)
- Source: [src/remote/mod.rs](../../../src/remote/mod.rs), [src/remote/auth.rs](../../../src/remote/auth.rs), [src/remote/server.rs](../../../src/remote/server.rs), [src/remote/view.rs](../../../src/remote/view.rs), [src/app/remote.rs](../../../src/app/remote.rs), [src/app/remote/act.rs](../../../src/app/remote/act.rs), [src/app/remote/read.rs](../../../src/app/remote/read.rs)
- Tests: [tests/remote_server.rs](../../../tests/remote_server.rs), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
