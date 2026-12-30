---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Interactive claude/agy TUI in a PTY for the agent window's Terminal tab, sharing the agent's CLI session
entity: src/runtime/terminal.rs
---

# Interactive Terminal

The agent window's **Terminal** tab: the real `claude` / `agy` TUI running in a pseudo-terminal (`TerminalSession`, `src/runtime/terminal.rs`) and drawn by an egui widget (`src/ui/terminal_view.rs`). It is the alternative to the headless stream-json turns behind the Chat tab.

## Why this shape

The terminal resumes the same CLI session as Chat (`--resume <sid>` / `--conversation <sid>`), so the two must never write that session at the same time. The UI disables Send while a terminal is live, `send_prompt_to_agent` refuses, and the runtime refuses headless turns (chat and workflow steps) for agents marked by `RuntimeCommand::SetTerminalActive`. `alacritty_terminal` owns the PTY, reader thread and VT parser; the widget only draws the cell grid and turns egui input into bytes.

## Shape

- `TerminalSession` (`src/runtime/terminal.rs`): `spawn(program, args, cwd, GridSize, egui::Context)`, `write(bytes)`, `resize(GridSize, cell_px)`, `has_exited()`, `exit_code()`, `title()`, `kill()` (marks exited; `Drop` kills). `EventProxy` (`src/runtime/terminal.rs`) repaints on every terminal event and records `ChildExit` / title / `PtyWrite` replies.
- Last output: `open_pty` keeps a handle on the PTY's user side in the session. Without it, a CLI that prints and exits while the UI holds the grid lock loses that output, because `alacritty_terminal` 0.26 drops bytes it has read but not parsed when the next read fails with `EIO`.
- Env: inherited host-hook vars (`host_hook_env_keys`, `src/runtime/protocol.rs`) are removed by wrapping the command in `env -u KEY …` (`env_wrapped_command`, `src/runtime/terminal.rs`), because PTY options can only add variables. `TERM=xterm-256color`, `COLORTERM=truecolor`, and `CLI_ENV_OVERRIDES` (`GIT_OPTIONAL_LOCKS=0`).
- Args: `build_claude_interactive_args` (`src/runtime/claude.rs`) and `build_agy_interactive_args` (`src/runtime/agy.rs`) share `*_session_flags` with the headless builders. Claude with no stored session gets `--session-id <fresh uuid>`, bound to the agent at spawn. agy cannot take an ID up front, so a fresh agy terminal stays unbound, and the persona is not injected. A Claude terminal gets the agent's capability profile in the same single `--settings` flag as a headless turn; a profile change needs a new terminal.
- Providers: `prepare_terminal` refuses an agent whose `Provider::terminal_blocker()` is set (Hermes, unsupported) with a system message; the tab shows the same text and no Start button.
- Widget: `show_terminal` (`src/ui/terminal_view.rs`) sizes the grid to the widget, locks Tab/arrows/Esc focus, maps keys with `key_to_bytes`, sends text with `text_bytes` (`src/ui/terminal_view.rs`; Alt+text gets an ESC prefix for readline), maps `Event::Copy` (Ctrl+C) to `0x03` and `Event::Cut` to `0x18`, pastes with `paste_bytes` (bracketed when asked), and scrolls scrollback with the wheel outside the alt screen.
- App: `AgentLabApp.terminals` + `start_terminal` / `poll_terminal_exits` / `close_terminal` (`src/app/terminals.rs`). Closing the window keeps the terminal; Reset Session, Delete Agent and `forget_agent` close it. On exit the chat gets a system note that terminal turns are not shown there.

## Connected to

- **owns:** PTY child process, terminal grid, `terminals` map in the app
- **owned-by:** [app-shell.md](../ui/app-shell.md) (`AgentLabApp`)
- **joins:** [provider-adapters.md](provider-adapters.md) (session flags), [runtime-manager.md](runtime-manager.md) (`SetTerminalActive` guard), [agent-window.md](../ui/agent-window.md) (Terminal tab)
- **looks-like-but-is-not:** Not a turn: no `RuntimeEvent`s, no usage stats, no chat bubbles, no station animation.

## If you change this

- **Hits:** [agent-window.md](../ui/agent-window.md) (`show_agent_window` takes `Option<&mut TerminalSession>`), [runtime-manager.md](runtime-manager.md), [tests/terminal_session.rs](../../../tests/terminal_session.rs), [tests/cli_turns.rs](../../../tests/cli_turns.rs)
- **Does not hit:** [stream-protocol.md](stream-protocol.md) parsers, [sqlite-store.md](sqlite-store.md) (only `update_agent_session`)

## Surfaces

| Surface | Role |
|---|---|
| `claude` / `agy` binaries (interactive mode) | spawned in a PTY in `lab.root_path` |
| `env` (coreutils) | wraps the command to drop host-hook variables |

## See

- Source: [src/runtime/terminal.rs](../../../src/runtime/terminal.rs), [src/ui/terminal_view.rs](../../../src/ui/terminal_view.rs)
- Tests: [tests/terminal_session.rs](../../../tests/terminal_session.rs)
