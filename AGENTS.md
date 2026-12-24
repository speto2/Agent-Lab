# Agent Lab

Native Linux desktop multi-agent workspace harness in Rust (`eframe`/`egui`, `tokio`, `rusqlite`) for local `agy` and `claude` CLI subscriptions.

## Where things live

| Path | What it holds |
|---|---|
| `map/` | System map (nouns, verbs, change-impact index) — start here before editing code |
| `src/` | Rust application (`model/`, `db/`, `overseer/`, `runtime/`, `sim/`, `ui/`, `app.rs` + `app/`) |
| `tests/` | Integration tests, one file per area (`db_store.rs`, `ui_rendering.rs`, ...) |
| `examples/` | `perf_frame.rs`, headless frame-time harness (`cargo run --release --example perf_frame -- target/perf`) |
| `docs/` | Decision records ([docs/adr/README.md](docs/adr/README.md)), issues and plans |
| [Cargo.toml](Cargo.toml) | Crate manifest (`agent-lab` lib + bin) |
| [README.md](README.md) | Human feature overview and quick start |

## Route by task

| If you are... | Go to |
|---|---|
| Orienting or finding what owns concept X | [map/AGENTS.md](map/AGENTS.md) |
| Planning an edit and checking blast radius | [map/effects/CONTEXT.md](map/effects/CONTEXT.md) |
| Tracing a runtime flow (turn, workflow, discovery, persistence) | [map/processes/_index.md](map/processes/_index.md) |
| Building or running tests | `cargo test` / `cargo run` |
| Verifying map links after editing docs | `python3 -I map/_tools/links.py .` |

## The one rule

Load only the cards for your edit slice (entry + cluster index + target card(s), staying under ~8k tokens). Source code in `src/` is the source of truth; update affected cards in `map/` when structure changes.

## Git workflow

Always make changes, updates, or fixes on a new git branch (never directly on `main`).
