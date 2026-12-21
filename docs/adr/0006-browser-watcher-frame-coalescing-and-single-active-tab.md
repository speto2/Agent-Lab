# ADR 0006: Browser Watcher Frame Coalescing and Single-Active Watch Tab

- **Status:** Accepted
- **Date:** 2026-12-21
- **Area:** `src/runtime/cdp.rs`, `src/runtime/manager.rs`, `src/ui/browser_view.rs`, `src/app.rs`

## Context

1. Decoded Chrome CDP screencast frames are RGBA `egui::ColorImage` buffers (~4 MiB each at `1280x800`). Sending them through the unbounded `RuntimeEvent` channel (`mpsc::UnboundedSender<RuntimeEvent>`) lets a slow, minimized, or paused UI accumulate unbounded frame memory.
2. Chrome CDP allows a single active `Page.startScreencast` stream per page target, and Agent Lab runs a single shared watcher task per app. Without an explicit ownership rule, multiple open agent Browser tabs would overwrite each other's target subscription and pause state.

## Decision

1. **Latest-frame-wins coalescing (`LatestBrowserFrameSlot`):**
   - Screencast frames bypass the unbounded `RuntimeEvent` channel entirely and are published into a single-slot `LatestBrowserFrameSlot` (`Arc<Mutex<Option<BrowserFramePacket>>>`) on `RuntimeHandle`.
   - Publishing a new frame atomically replaces any unread frame (latest-frame-wins), bounding in-flight decoded frame memory to at most 1 frame regardless of UI frame rate.
   - `run_cdp_watcher` never blocks on the UI thread to drain the slot: it publishes the decoded frame, requests a UI repaint, enforces `MIN_FRAME_INTERVAL`, and immediately sends `Page.screencastFrameAck` so the CDP stream never stalls.
   - The slot is cleared on `Unsubscribe`, `ConfigureEndpoint` change, target switch/destruction/detachment, and disconnect so stale frames are not rendered.
2. **Decode and WebSocket hard limits:**
   - `cdp_ws_config()` sets explicit `max_message_size` and `max_frame_size` (`12 MiB`) on `tokio_tungstenite::connect_async_with_config`.
   - `decode_screencast_jpeg` reads JPEG header dimensions first with `image::Limits` (`MAX_DECODE_WIDTH = 4096`, `MAX_DECODE_HEIGHT = 4096`, `MAX_DECODE_PIXELS = 8_388_608`, `MAX_DECODE_ALLOC_BYTES = 64 MiB`) and rejects oversized dimensions before allocating pixel buffers.
3. **Explicit single-active Browser watch tab (`resolve_active_browser_watcher`):**
   - At most one open `BrowserAccess::Attach` agent window owns the live CDP stream (`AgentLabApp.active_browser_watcher_agent`).
   - Opening a second Browser tab does not steal the stream; the inactive tab explicitly displays `"Live watch is active in <Agent>'s Browser tab"` with a `"Switch live watch here"` button (`AgentWindowAction::BrowserTakeWatch`) and drops its GPU texture while still showing its own `ToolBrowser` action log.
   - Closing or leaving the active Browser tab automatically hands ownership to the next open Browser tab, or unsubscribes when none remain.

4. **Deterministic, fail-closed target selection (`pick_target`):**
   - When an explicit `desired` target ID is requested (`Some(wanted)`), `pick_target` returns `Some(wanted)` only if that target is present in `targets` and `None` otherwise — never silently falling back to an unrelated tab.
   - When in Auto mode (`None`), `pick_target` deterministically selects the lexicographically smallest `target_id` so selection does not depend on CDP discovery arrival order.

## Consequences

- Memory for buffered screencast frames is strictly O(1) (at most 1 decoded frame).
- Control events (`BrowserStatus`, `BrowserTargets`, `BrowserTargetClosed`, `BrowserDecodeError`) remain lossless on `RuntimeEvent`.
- Multiple open Browser tabs have predictable, transparent ownership with zero competing CDP subscriptions.
