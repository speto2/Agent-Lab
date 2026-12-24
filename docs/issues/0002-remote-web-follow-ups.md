# Issue 0002: Follow-ups from the remote web access work

- **Source:** review and QA of `feat/remote-web` (commits up to `dc1ba2e`)
- **Status:** Open
- **Category:** Follow-up (none blocked the merge)

Each item comes from review, QA or engineering reports. They were not all reproduced; the "Basis" column says how each is known.

## Runtime

| # | Item | Where | Basis | Possible fix |
|---|---|---|---|---|
| 1 | Cancelling a turn during `agy` compaction starts the 5-minute compaction retry cooldown, as if compaction had failed. | `note_compact_failure` in `src/runtime/manager.rs` | Review, code reading | Skip the cooldown when the failure is a cancel. |
| 2 | Per-agent entries stay in memory after an agent is deleted. | `TurnSlots` in `src/runtime/turn_slots.rs` | Review, code reading | Remove the entry on delete, without reopening the door to late events. |
| 3 | One lock shared by all agents is held during database writes. | `TurnSlots::reset_session`, `TurnSlots::save_session` | Review, confirmed in code | Keep the ordering guarantee with a per-agent lock. |
| 4 | The task reading a CLI's error output is not stopped when a turn is cancelled. | `stderr_task` in `src/runtime/turn.rs` | Review, code reading | Abort it on the cancel paths. |
| 5 | Programs started by a CLI can outlive it. | CLI process handling | Engineering report | Run each CLI in its own process group and end the group. |
| 6 | If the system cannot end a CLI, that agent's next turn waits. Stop cancels the waiting turn. | `TurnSlots` | Engineering report | Tell the user why the turn is waiting. |
| 7 | The terminal reader can busy-spin while the screen is locked and output is still unprocessed. It does not deadlock. | `src/runtime/terminal.rs` | Review | Track an upstream `alacritty_terminal` fix for dropped output, then remove the workaround. |
| 8 | A `CLAUDE_CODE_AUTO_COMPACT_WINDOW` set in the user's shell is still passed to `claude`. The tests clear it. | `src/runtime/claude.rs` | Review and QA | Decide whether the app setting should override or remove it. |

## Notices and remote access

| # | Item | Where | Basis | Possible fix |
|---|---|---|---|---|
| 9 | Replies held for a blocked turn are lost if the app restarts. | `blocked_tasks` in `src/app.rs` | QA, code reading | Store them in the database. |
| 10 | The phone's "Approve once" confirm has no saved test. It was checked once with a throwaway script and a fake page. | `src/remote/assets/app.js` | Engineering report | Add a browser-level test. |

## Tests

| # | Item | Where | Basis | Possible fix |
|---|---|---|---|---|
| 11 | Flaky: fails with `Text file busy` (3 of 180 runs under load) because it runs a script it has just written. | `agy_register_runs_against_mock_and_temp_home_without_touching_real_config` in `tests/cli_turns.rs` | Reproduced | Test-only change to how the script is created or run. |
| 12 | Flaky: the `cdp` backoff test failed once in 4 full runs and 0 of 200 alone. The branch did not touch it. Its cause is unknown. | `cdp` tests | QA, observed | Reproduce under load first. |
