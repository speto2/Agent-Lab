---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-25
verified_ref: working-tree
description: Floating per-agent window - Chat, Terminal, Browser, Status, Usage, Actions, Config and Memory tabs, composer and Markdown renderer
entity: src/ui/agent_window.rs
---

# Agent Window

The floating per-agent inspector/chat window (`show_agent_window` in `src/ui/agent_window.rs`) with one tab per concern.

## Why this shape

Follows the UI action rule in [app-shell.md](app-shell.md): tabs mutate only the local draft (`AgentWindowState`) and emit `AgentWindowAction`. One child module per tab keeps an edit to one tab out of the others.

## Shape

- `src/ui/agent_window.rs` (one child module per tab in `src/ui/agent_window/`, plus `composer.rs`, `transcript.rs` and shared `widgets.rs`): floating Observatory Dossier `egui::Window` per open agent (`560x620`, min `420x400`) with a dossier header (`paint_agent_avatar` rendering circular uploaded image or `AvatarShape` + provider/overseer pills + live status beacon + Stop), segmented tab bar with active 2px accent rule & badges, compact live telemetry ribbon (station, turns, tokens, permission mode, session).
- **Chat** tab: hairline-separated trace stream, vertical collapsible tool-call timelines with durations, `src/ui/markdown.rs` lightweight Markdown renderer with copyable fenced code blocks, per-message Copy, Jump-to-latest bar, approval banner, and framed command dock; Send disabled while a terminal is live; for both Claude and `agy` agents, typing `/` opens the `src/ui/slash_popup.rs` suggestion list above the composer — arrows move, Tab/Enter fill `/name `, Enter on a full name sends, Esc closes; keys are consumed before the `TextEdit` (stable id `composer_id`) and `keep_keys_in_field` sets a focus-lock filter so egui does not move or drop focus.
- `src/ui/agent_window/transcript.rs`: `TranscriptLayout` (in `AgentWindowState::transcript`) draws the chat message list and caches one height per message. A message outside the view plus 200 px is not laid out; it only keeps its space and its widget id. A cached height is exact for one style (width, UI/mono/chat font size, density, scale, sizing pass) and one content state (length, `streaming`, tool calls); otherwise it is an estimate. Each frame lays out the visible and streaming messages, the newest ones (16 KB, at least 2) and up to 32 KB of unmeasured history, and requests a repaint while estimates remain and no pointer button is down. A height change above the view moves the scroll offset by the same amount, so the reading position holds. Keyboard focus still reaches messages that are not laid out. Each measured message keeps its focusable widgets (id, position, sense), and the message that holds the focused widget is always laid out. A Tab press lays out only the messages that can receive focus next: the first, the last and the neighbours of the focused one. An arrow press compares positions, so it lays out every message whose measurement is out of date, registers the kept widgets of the others and corrects the positions above the view. The kept widgets are also registered while a pointer button is down. An empty chat drops the cache on any tab.
- `src/ui/markdown.rs`: zero-dependency lightweight Markdown block & inline parser + `egui` renderer (`show_markdown`, `parse_blocks`, `parse_inline`) for chat messages (fenced code blocks with language header & Copy button, inline code chips, headings, bold/italic, links, bullet/numbered lists, blockquotes, horizontal rules; handles unclosed streaming fences safely). While a message streams, a code block over 100 lines is painted in chunks of 100 lines under one widget id; it becomes a single `Label` again while the pointer is pressed on it or `LabelSelectionState` has a selection, so text selection works as in a finished block.
- **Terminal** tab: `show_terminal_tab`, drawn by `src/ui/terminal_view.rs`; see [interactive-terminal.md](../runtime/interactive-terminal.md).
- **Browser** tab (`AgentTab::Browser`, only for `BrowserAccess::Attach` agents): see [browser-watcher.md](../runtime/browser-watcher.md).
- **Status** tab: current state card + vertical live `ActivityEntry` timeline.
- **Usage** tab: 4-up KPI tiles + token breakdown + tick-marked custom quota bars for `agy` & Claude rate limits + 7-day volume bars.
- **Config** tab: sectioned cards for Identity — including `Avatar Image` upload/remove row, disabled shape/color rows while an image is set, and shared `Custom` color wheel row — Runtime & Model, Permissions (showing `PermissionMode::agy_write_warning` for `agy` in `Plan`/`Sandbox`, plus `Browser Access` combo with red logged-in-profile warning when `Attach` and enforced gating for both Claude and `agy`), Instructions & Extra Folders + sticky unsaved-changes save bar; `is_config_dirty` tracks `avatar_image`; `avatar_picker` modal rendered outside the window closure and cleared on tab re-entry or reopen. The draft is taken with a `config_baseline`; on save `merge_saved_agent` (`src/app.rs`) keeps the live `session_id` (dropped only on provider change or a Claude agent moving to a lab with a different folder) and keeps the live `permission_mode` and `browser_access` unless the user changed them versus the baseline.
- An agent whose provider cannot run (`Provider::run_blocker()`: unsupported) shows the reason in the empty chat and under **Runtime & Model**; its Usage tab says "No subscription quota".
- Hermes agents (`src/ui/agent_window/hermes.rs`): `HERMES_MODELS` is the fixed model list of both pickers (Config and Add Agent); overseers read the same names in `src/overseer/knowledge/actions.md`. Config offers no CLI default, capability profile or browser access, warns before a saved change starts a fresh session, and has the **Start fresh session** button. Chat shows `AgentStatus::wait_note()` while a turn waits or the model loads, and **Start now anyway** while a lost turn holds the queue. Config offers Hermes to workers only: `follow_provider_switch` proposes its defaults (Bypass), a note names the change before saving, and going back restores the saved values. Usage shows thinking tokens as "Not reported" and the context size as "Unknown".
- **Config** tab, **Capabilities** row: `show_profile_picker` plus `show_profile_notes`: a hint with **Start fresh session** when the saved agent is a Claude agent with a profile and a CLI session (`AgentWindowAction::StartFreshSession`, keeps the chat; disabled while busy, unsaved, waiting for approval or in a live terminal; `start_fresh_session` refuses the same states except unsaved), and a warning that lists the backticked names in the agent's instructions that the profile leaves out, including skills of a left-out plugin. **Manage** emits `OpenProfileManager`. Profiles and catalog come from `AgentWindowState::capabilities` (`Arc<CapabilityState>`), which the app sets each frame. For `agy` agents the picker is disabled.
- Overseer agents (`AgentConfig::is_overseer`) get an **Actions** tab (`AgentTab::Actions`, `show_actions_tab`; label `Actions (N)` while N are pending). It lists that overseer's `ActionLogEntry`s, pending first: `APPLIED` / `PENDING` / `REJECTED` pill, time, `OverseerAction::describe()`, message. Pending items have **Approve** / **Reject** (`AgentWindowAction::ApproveAction` / `RejectAction`, applied by `AgentLabApp::resolve_pending_action`, which re-validates first). Applied items with a target have **Go to** (`JumpToTarget`). Config tab: overseers show their Lab read-only and an **Automatically remove old memories (45 days)** checkbox (`AgentConfig::memory_auto_prune`), the EO has no Delete button, an LO's is "Delete Overseer" (not re-created on restart); the Lab picker never lists the Command Lab.
- All agents get a **Memory** tab (`AgentTab::Memory`, `show_memory_tab`) placed after **Config** (badge shows note count). Tab order: Chat, Terminal, Status, Usage, [Actions], Config, Memory. Shows a meter line (count, KB, token estimate, plus cap/TTL for overseers; warns above `LOCKED_WARN_BYTES`), an "Add note" box (user adds/edits auto-lock with source `you`), and the list (locked first, then newest) with Lock/Unlock, inline Edit (Save/Cancel), and two-click Delete confirmation. `show_agent_window` takes `memories: &[MemoryEntry]` as its last parameter and emits `MemoryAdd`, `MemoryEdit`, `MemoryDelete`, and `MemorySetLocked`.

## Connected to

- **owns:** `AgentWindowState` (draft text, active tab, config draft and baseline)
- **owned-by:** [app-shell.md](app-shell.md) (`AgentLabApp::update`)
- **joins:** [agent.md](../agents/agent.md), [chat-and-activity.md](../agents/chat-and-activity.md), [usage-and-quotas.md](../agents/usage-and-quotas.md), [interactive-terminal.md](../runtime/interactive-terminal.md), [browser-watcher.md](../runtime/browser-watcher.md), [dialogs-and-pickers.md](dialogs-and-pickers.md) (pickers)
- **looks-like-but-is-not:** No tab touches `Store` or `RuntimeHandle` directly; all side effects happen in `src/app.rs` after collecting returned actions. Exception in kind, not in rule: `show_agent_window` borrows the live `TerminalSession` mutably and writes keystrokes to its PTY.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (when adding/changing `AgentWindowAction` variants or the `show_agent_window` signature), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs) (renders `show_agent_window` headless to guard against NaN/non-finite geometry)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md), [provider-adapters.md](../runtime/provider-adapters.md), [station-and-world-sim.md](../workspace/station-and-world-sim.md)

## Surfaces

| Surface | Role |
|---|---|
| `AgentLabApp::update` (`src/app.rs`) | renders each open window and handles emitted actions |
| `tests/ui_rendering.rs` | headless egui smoke tests for the window and its tabs |
| `tests/chat_transcript.rs` | scrolling, text selection, copy buttons and layout budget of the chat transcript |

## See

- Source: [src/ui/agent_window.rs](../../../src/ui/agent_window.rs), [src/ui/agent_window/chat.rs](../../../src/ui/agent_window/chat.rs), [src/ui/agent_window/transcript.rs](../../../src/ui/agent_window/transcript.rs), [src/ui/agent_window/composer.rs](../../../src/ui/agent_window/composer.rs), [src/ui/agent_window/terminal.rs](../../../src/ui/agent_window/terminal.rs), [src/ui/agent_window/status.rs](../../../src/ui/agent_window/status.rs), [src/ui/agent_window/usage.rs](../../../src/ui/agent_window/usage.rs), [src/ui/agent_window/actions.rs](../../../src/ui/agent_window/actions.rs), [src/ui/agent_window/config.rs](../../../src/ui/agent_window/config.rs), [src/ui/agent_window/memory.rs](../../../src/ui/agent_window/memory.rs), [src/ui/agent_window/widgets.rs](../../../src/ui/agent_window/widgets.rs), [src/ui/markdown.rs](../../../src/ui/markdown.rs), [src/ui/slash_popup.rs](../../../src/ui/slash_popup.rs)
- Tests: [tests/ui_rendering.rs](../../../tests/ui_rendering.rs), [tests/chat_transcript.rs](../../../tests/chat_transcript.rs), [tests/slash_commands.rs](../../../tests/slash_commands.rs)
