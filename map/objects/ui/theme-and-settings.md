---
type: object
cluster: ui
universe: live
status: verified
verified_date: 2026-12-21
verified_ref: working-tree
description: Theme tokens, typography and density, persisted AppSettings, and the right-side Settings panel
entity: src/ui/theme.rs
---

# Theme and Settings

The dynamic Observatory Star-Chart theme & typography system (`theme.rs`) and the collapsible right-side Settings panel that edits it (`settings_panel.rs`).

## Why this shape

The active palette and settings sit behind process-wide locks in `theme.rs`, so any widget can call `theme::palette()` without a parameter. Follows the UI action rule in [app-shell.md](app-shell.md): the panel only emits `SettingsPanelAction`; `src/app.rs` applies and persists it.

## Shape

- `src/ui/theme.rs`: `ThemeConfig` (presets: `Observatory Void` default, `Phosphor CRT`, `Classic Blueprint`, plus customizable brand accent, provider (`color_agy`, `color_claude`, `color_hermes`) & semantic colors; persisted via `app_settings` key `theme_config_json`), `AppSettings` (`TypographyConfig`, `UiDensity`, canvas/workspace toggles, `session_idle_reset_enabled`/`_secs`, `idle_reset_min_context_tokens`, `auto_compact_enabled`/`_tokens`, `max_chain_depth`, `browser_cdp_host` (`127.0.0.1`, loopback-only), `browser_cdp_port` (`4444`), `browser_profile_dir: Option<PathBuf>`, `remote_enabled` (`false`), `remote_port` (`47600`), `hermes_provider` (empty; the provider name in the user's Hermes settings), `hermes_server` (empty; optional address for the model state; written as empty when it is not valid, so a key typed into it is never stored), `stored_in(store)` for code without the app state, `try_browser_mcp()`, `browser_mcp_raw()`, and `session_policy()`; persisted via `app_settings_json`), `ThemePalette` (`theme::palette()`), `apply_all(ctx, &theme, &settings)`, calibrated `LAB_ACCENT_PALETTE` (6), `AVATAR_COLOR_PALETTE` (8), semantic color mappers, and `pill()` badge helper.
- `src/ui/settings_panel.rs`: `show_settings_panel` collapsible right `SidePanel` (`SettingsPanelAction::UpdateTheme` / `UpdateAppSettings` / `SetSchedulerEnabled` / `SetGlobalAutoWatch` / `RegisterBrowserWithAgy` / `ApplyRemotePort` / `CreatePairingCode` / `RemoveRemoteDevice` / `Close`) with four tabs: `Theme & Colors`, `Typography`, `Remote` (on/off switch, port with **Apply**, server status, pairing code, paired devices with **Remove**) and `Workspace` (includes `SESSIONS & TOKENS` controls, `HERMES` provider name and server address, and `BROWSER (CHROME CDP)` loopback-validated endpoint fields, dedicated Chrome profile dir + POSIX-quoted copyable launch command, and an explicit `"Register browser with agy"` button displaying the exact `agy mcp add` command and result text; fails closed with a red error and hides launch/register actions on non-loopback hosts).

## Connected to

- **owns:** `ThemeConfig`, `AppSettings`, `ThemePalette`, `SettingsPanelState`
- **owned-by:** [app-shell.md](app-shell.md) (`theme_config`, `app_settings`)
- **joins:** [runtime-manager.md](../runtime/runtime-manager.md) (`SessionPolicy`), [browser-watcher.md](../runtime/browser-watcher.md) (CDP endpoint), [remote-access.md](../runtime/remote-access.md) (switch, port, status)
- **looks-like-but-is-not:** `AppSettings` is one JSON value in `app_settings`; `scheduler_enabled` and `overseer.auto_watch_default` are separate keys the panel also toggles.

## If you change this

- **Hits:** [app-shell.md](app-shell.md) (`UpdateAppSettings` side effects: session policy, CDP endpoint, `max_chain_depth`), every `src/ui/` view that reads a renamed token, [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
- **Does not hit:** [sqlite-store.md](../runtime/sqlite-store.md) schema (settings are JSON values), [provider-adapters.md](../runtime/provider-adapters.md)

## Surfaces

| Surface | Role |
|---|---|
| `src/ui/*` | reads `theme::palette()` and settings |
| `src/app.rs` | calls `apply_all`, applies actions, writes `theme_config_json` / `app_settings_json` |

## See

- Source: [src/ui/theme.rs](../../../src/ui/theme.rs), [src/ui/settings_panel.rs](../../../src/ui/settings_panel.rs)
- Tests: [tests/ui_rendering.rs](../../../tests/ui_rendering.rs)
