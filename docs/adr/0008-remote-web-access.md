# ADR 0008: Remote Web Access

- **Status:** Accepted
- **Date:** 2026-12-23
- **Area:** `src/remote/`, `src/app/remote.rs`, `src/app/remote/`, `src/app/turns.rs`, `src/overseer/guard.rs`

## Context

1. The owner wants to check on agents, message them and approve requests from a phone or laptop while the PC runs at home. All of their devices are on one Tailscale network.
2. `AgentLabApp` is the only owner of agent state, and it lives on the UI thread.
3. Agents run shell commands on the same PC as the same user, so any of them can call a port on `127.0.0.1`.

## Decision

1. **In-app server, answered by the UI thread.** The server runs on its own thread and holds no agent state. Each request crosses a bounded channel and is answered by `drain_remote_requests`. A request whose caller already gave up never runs. A headless daemon was rejected because it would need all state moved out of `AgentLabApp`; a shared copy of the state was rejected because it adds a second owner.
2. **Loopback only.** The server binds `127.0.0.1`. `tailscale serve` adds HTTPS and limits access to the owner's network. `tailscale funnel` must never be used, because it publishes the page to the internet.
3. **Pairing on top of Tailscale.** Every data and action route needs a device token, because local agents can reach the port too. A token is exchanged for a short code shown on the PC. Only its hash is stored, and devices are removed one at a time.
4. **Polling.** The page asks every 2 seconds and sends the last version it saw. Server-sent events were rejected as not worth it for one user.
5. **"Approve once" continues the blocked turn's task.** `DispatchGuard` keeps the `TaskOrigin` of a blocked turn, and `approve_once` reuses it on the PC and on a phone. The Lab Overseer that sent the task is told when the approved run finishes, and the dispatch depth does not restart at 0. The next chat turn of that agent clears the kept origin, and a later block replaces it. While the blocked turn still runs, approving is refused, so it is never cancelled halfway. The phone asks for confirmation first, because the run uses `PermissionMode::Auto`.
6. **Port takeover is an accepted risk.** See below.

## Accepted risk: port takeover

A program running as the owner's user can stop Agent Lab, take the port and receive the token of any open page. It can then show false content on that device, read what is typed there and use the token until the device is removed. The owner accepted this for the first version: such a program already runs commands as the owner, so it gains little new power on the PC.

A root-owned systemd socket was checked and rejected. It keeps the port, but a program of the same user can pass as the app and be handed the socket. Two options remain open: a gateway service under its own system user, or agents under a separate system user.

Rules that follow from this:

- Do not run `tailscale set --operator`. An operator can change the serve target without root.
- Use `http://127.0.0.1:<port>` as the serve target, never `localhost`: another program can listen on `[::1]` with the same port number.
- After a suspected takeover, remove the devices in Settings **and** clear the page's site data on each phone or laptop.

## Consequences

- The page works only while the app runs and the PC is awake.
- It answered within 0.04 seconds while minimized or on another workspace. A locked screen and a switched-off monitor were not tested.
- HTTPS certificates publish the PC's machine name in public certificate logs.
- Permission blocks and pending overseer actions are held in memory, so a restart loses them.
- A blocked turn still reports "finished your task" to its Lab Overseer when it ends, next to "waits for approval". The approved run then reports again.
