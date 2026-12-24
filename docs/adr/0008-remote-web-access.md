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
5. **"Approve once" continues the blocked turn's task.** `DispatchGuard` keeps the `TaskOrigin` of a blocked turn, and `approve_once` reuses it on the PC and on a phone. The Lab Overseer that sent the task is told when the approved run finishes, and the dispatch depth does not restart at 0. The kept origin is dropped as soon as the request is closed or another turn starts, so a later workflow step never inherits it. While the blocked turn still runs, approving is refused, so it is never cancelled halfway. The phone asks for confirmation first, because the run uses `PermissionMode::Auto`.
6. **A blocked task is not reported as finished.** The Lab Overseer hears of the block at once. When the blocked turn ends, Agent Lab holds its reply (`AgentLabApp::blocked_tasks`) instead of sending "finished your task". What happens next decides the notice:
   - **Approved once:** the held reply is dropped, and the approved run reports when it finishes.
   - A task is held only while the Lab watches its workers.
   - **Closed without a rerun** (dismissed, agent switched to Auto, session reset, or replaced by another turn): the overseer is told that the task did not finish, with the reply.
   - **No decision for 10 minutes** (`UNAPPROVED_REMINDER`): the overseer is told once that the task still waits, with the reply. A later approval or dismissal still sends its own notice.
7. **One approval notice per blocked turn.** The Lab Overseer is told when the block happens, not again when the turn ends. The notice carries the blocked turn's dispatch depth, so a block cannot restart the chain at 0.
8. **A user stop is reported once.** Stop on the PC and on a phone both go through `stop_agent`. The Lab Overseer is told that the user stopped the worker and that the work must not be sent again unless the user asks. This covers every turn of a worker: overseer tasks, approved reruns, the user's own messages and workflow steps.
   - The notice is sent when the turn ends, so it replaces a "failed" notice. If the turn finishes before the stop takes effect, only its normal result is reported.
   - Stopping an agent that already waits for approval closes the request.
   - "New Session" on a running agent is also a user stop: the turn is cancelled and reported, and no turn from before the click can save its session any more.
   - If a new turn starts before the stopped one has ended, the stop is reported at once.
   - A stop covers every turn that was requested before the click, also one whose CLI has not started yet and one that the app has not shown yet.
   - If the Environment Overseer sent the task, it gets the notice in its chat and reads it on its next turn, like any report. It is not started by it.
9. **Deleting a busy or blocked worker is reported once,** with the same request not to send the work again. If the Environment Overseer sent the task, it is told too, in the same way as for a stop. This includes agents that are deleted with their Lab.
10. **Every turn has a `TurnId`, and every event of a turn carries it.** The ids are numbers that only go up, so "old" is a comparison.
    - The app follows the newest turn of each agent. Events of an older turn change nothing except the token counts, because that turn did use them. Workflow steps start in the runtime, so the app adopts a turn when it first sees a higher id.
    - Stop and "New Session" are stored as "everything up to turn N" instead of as a flag, so they cannot leak into a later turn.
    - Agent-wide facts have no turn id: the list of slash commands, the rate limits of the account, discovery and browser events.
    - Counting replaced turns was tried first and rejected. It assumed that the old turn always ends before the new one, which is false for a turn that fails at once.
11. **One CLI per agent at a time.** A new turn cancels the old one and starts its CLI only after the old process has exited (`TurnSlots`). Before, both could run on the same session. A cancel now also works while the browser is checked and after the CLI has closed its output, and a turn that times out waits for its process too.
12. **Port takeover is an accepted risk.** See below.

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
- Held replies are in memory too, so after a restart the Lab Overseer gets no further notice about a blocked task.
- Only the CLI process itself is waited for. Programs that the CLI started can outlive it, because the kill signal goes to the CLI alone.
- If the system cannot end a CLI process, the next turn of that agent waits. Stop cancels the waiting turn.
- Stop and delete notices follow the Lab's auto-watch switch, like all notices to a Lab Overseer. The notice to the Environment Overseer does not, because it starts no turn.
- "Do not send the work again" is an instruction to the overseer, not a block in Agent Lab.
