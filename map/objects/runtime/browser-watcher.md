---
type: object
cluster: runtime
universe: live
status: verified
verified_date: 2026-12-21
verified_ref: working-tree
description: Loopback-only Chrome CDP watcher, Content-Length /json/version client, off-thread JPEG screencast decoder, and tab attribution
entity: src/runtime/cdp.rs
---

# Browser Watcher

The single background Chrome DevTools Protocol (CDP) watcher task (`run_cdp_watcher` in `src/runtime/cdp.rs`) that streams view-only live tab previews, target lists, and connection status to open Browser tabs.

## Why this shape

Chrome's CDP WebSocket and JPEG decoding are async/CPU work that must never block the `eframe`/`egui` UI thread, and Chrome keeps `/json/version` TCP sockets open even when `Connection: close` is sent (ignoring EOF). Keeping one shared watcher task per app with Content-Length framing, no `Origin` header, ack-based screencast back-pressure, and off-thread JPEG decoding prevents UI stalls, avoids unbounded frame queues, and ensures strictly loopback-only access.

## Shape

- **Endpoint & WS security (`src/runtime/cdp.rs`):** `fetch_cdp_ws_url(host, port)` validates `host` via `validate_loopback_host` (fail closed on `0.0.0.0` or non-loopback), sends `GET /json/version`, parses exact `Content-Length` (`parse_http_content_length`, bounded by `MAX_HTTP_HEADER_BYTES` / `MAX_VERSION_BODY_BYTES`, rejects conflicting headers or non-200), reads exact `Content-Length` bytes (never to EOF), and validates `webSocketDebuggerUrl` via `validate_cdp_ws_url` (`ws://` scheme, loopback host, matching expected port, non-empty path). `build_ws_request_no_origin` removes any `Origin` header before `tokio_tungstenite::connect_async_with_config` with explicit `cdp_ws_config()` (`MAX_WS_MESSAGE_BYTES` / `MAX_WS_FRAME_BYTES` = 12 MiB).
- **Protocol, decode bounds & coalescing (`src/runtime/cdp.rs`):** pure JSON command builders (`Target.setDiscoverTargets`, `Target.attachToTarget` with `flatten: true`, `Target.detachFromTarget`, `Page.enable`, `Page.startScreencast` with JPEG quality 60 and `1280x800` cap, `Page.stopScreencast`, `Page.screencastFrameAck`) and `parse_cdp_message` (including `CdpIncoming::CommandResult { id }` for JSON-RPC ACKs). Each `Page.screencastFrame` is decoded off the UI thread via `tokio::task::spawn_blocking(decode_screencast_jpeg)`, which inspects JPEG header dimensions first with `image::Limits` (`MAX_DECODE_WIDTH = 4096`, `MAX_DECODE_HEIGHT = 4096`, `MAX_DECODE_PIXELS = 8 MiB pixels`, `MAX_DECODE_ALLOC_BYTES = 64 MiB`) before decoding to prevent decompression bombs. Decode failures emit `RuntimeEvent::BrowserDecodeError { target_id, message }` so the UI surfaces them in `BrowserViewState::last_error` instead of swallowing them. Decoded `BrowserFramePacket`s are published into `LatestBrowserFrameSlot` (latest-frame-wins single-slot coalescing, strictly O(1) memory, never sent through the unbounded `RuntimeEvent` channel; mutex poison is explicitly logged via `tracing::error!` and recovered via `into_inner()`), rate-capped at `MIN_FRAME_INTERVAL` (100ms) using a non-blocking `tokio::select!` `ack_sleep` timer (never sleeping inside a select arm), and acknowledged so a slow UI never stalls the CDP stream. Pausing (`CdpWatcherCmd::SetPaused(true)`) withholds `Page.screencastFrameAck` (including any pending delayed ACK) until resumed.
- **Lifecycle, target selection & errors (`src/runtime/cdp.rs`):** `CdpWatcherCmd::{ConfigureEndpoint, Subscribe, Unsubscribe, SetPaused}`. Emits `RuntimeEvent::{BrowserTargets, BrowserStatus, BrowserTargetClosed, BrowserDecodeError}`. `pick_target(targets, desired)` is deterministic and safe: when `desired` is `Some(wanted)`, it returns `Some(wanted)` only if `wanted` exists in `targets` and `None` otherwise (never falling back to an unintended tab); when `desired` is `None` (Auto mode), it deterministically selects the lexicographically smallest `target_id`. Handles Chrome-not-running, initial `Target.setDiscoverTargets` write failures, WS drops, and closed tabs with explicit `BrowserConnectionStatus::Disconnected { reason }` / `BrowserTargetClosed` events, clears `LatestBrowserFrameSlot`, and applies bounded exponential backoff (`INITIAL_BACKOFF` 1s -> `MAX_BACKOFF` 15s, reset on any valid parsed CDP message including JSON-RPC `CommandResult` ACKs when 0 tabs are open, or on explicit endpoint/subscribe change) on every failure path. See [ADR 0006](../../../docs/adr/0006-browser-watcher-frame-coalescing-and-single-active-tab.md).
- **Tab attribution (`src/runtime/cdp.rs`):** `attribute_browser_targets(prev, next, in_flight, owners)` assigns a newly created or URL/title-changed target to an agent only when exactly one agent has an in-flight `StationKind::ToolBrowser` tool call; otherwise preserves prior ownership and prunes destroyed targets.
- **Browser tab view:** `src/ui/browser_view.rs`: strictly view-only live Chrome watch panel (`BrowserViewState`, `filter_browser_action_log`, `show_browser_tab`) rendered under `AgentTab::Browser` (visible only for `BrowserAccess::Attach` agents, placed after `Terminal`). Uses shared `DEFAULT_CDP_HOST`/`DEFAULT_CDP_PORT` (`127.0.0.1:4444`) defaults; enforces explicit single-active live watch (inactive open Browser tabs show `"Live watch is active in <Agent>'s Browser tab"` with `"Switch live watch here"` emitting `BrowserTakeWatch` while keeping their own action log); uploads off-thread-decoded `Arc<egui::ColorImage>` frames via `ctx.load_texture` (first frame) / `TextureHandle::set` (subsequent frames) without calling `request_repaint`; shows connection status dot + endpoint, `VIEW-ONLY` pill, tab selector dropdown (`BrowserSelectTarget`), `Follow agent` checkbox (`BrowserSetFollow`, with tooltip documenting single-in-flight attribution), `Pause`/`Resume` toggle (`BrowserSetPaused`), read-only title/URL, explicit disconnected/error/tab-closed banners with copyable dedicated-profile Chrome command, and a bottom action log filtered to `StationKind::ToolBrowser` `ActivityEntry` items.

## Connected to

- **owns:** `BrowserTarget`, `BrowserConnectionStatus`, `CdpWatcherCmd`, `CdpIncoming`, `run_cdp_watcher`, `pick_target`, pure CDP/HTTP parsers, `decode_screencast_jpeg`, `attribute_browser_targets`
- **owned-by:** [runtime-manager.md](runtime-manager.md) (`spawn_runtime`)
- **joins:** [stream-protocol.md](stream-protocol.md) (`RuntimeEvent`), [agent-window.md](../ui/agent-window.md) (hosts the Browser tab), [app-shell.md](../ui/app-shell.md) (`reconcile_browser_watcher`, `drain_runtime_events`)
- **looks-like-but-is-not:** `src/runtime/browser.rs` configures MCP server launch/gating/preflight for CLI agents; `src/runtime/cdp.rs` is strictly the read-only CDP frame/target watcher for the UI panel and never forwards user input to Chrome.

## If you change this

- **Hits:** [runtime-manager.md](runtime-manager.md) (`RuntimeCommand` forwarding), [stream-protocol.md](stream-protocol.md) (`RuntimeEvent` browser variants), [agent-window.md](../ui/agent-window.md) (`show_browser_tab` call and browser `AgentWindowAction`s), [app-shell.md](../ui/app-shell.md) (`drain_runtime_events` / `reconcile_browser_watcher`), [tests/browser_cdp.rs](../../../tests/browser_cdp.rs)
- **Does not hit:** [sqlite-store.md](sqlite-store.md), [provider-adapters.md](provider-adapters.md), [workflow.md](workflow.md)

## Surfaces

| Surface | Role |
|---|---|
| `src/runtime/manager.rs` | spawns single `run_cdp_watcher` task and forwards `RuntimeCommand`s |
| `src/app.rs` | drains browser events, tracks in-flight `ToolBrowser` calls, reconciles watcher subscription |
| `src/ui/browser_view.rs` | renders strictly view-only live frame, tab picker, pause, errors, and action log |
| `tests/browser_cdp.rs` | unit tests (Content-Length, WS URL, attribution, JPEG) + mock local CDP server integration tests |

## See

- Source: [src/runtime/cdp.rs](../../../src/runtime/cdp.rs), [src/ui/browser_view.rs](../../../src/ui/browser_view.rs)
- Tests: [tests/browser_cdp.rs](../../../tests/browser_cdp.rs), [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
