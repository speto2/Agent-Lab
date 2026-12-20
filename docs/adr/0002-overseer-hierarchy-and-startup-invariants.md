# ADR 0002: Overseer hierarchy, startup ordering, and derived conduits

- **Status:** Accepted
- **Area:** `src/main.rs`, `src/db/store.rs`, `src/model/lab.rs`, `src/sim/world.rs`

## Decision

1. **Startup ordering (`src/main.rs`):** `Store::bootstrap_if_empty` runs *before* `Store::ensure_overseers` so a fresh install still creates `"Main Lab"` before the Command Lab singleton is ensured.
2. **Singleton invariants (`Store::ensure_overseers`):**
   - Exactly one **Command Lab** (`LabKind::Command`), named `"Command Lab"` and rooted at `overseer_root`. Extra Command Labs (oldest kept) are demoted to Standard Labs.
   - Exactly one **Environment Overseer** (`AgentKind::EnvOverseer`), living in the Command Lab (created as `claude` in `Plan` mode if missing). Extra EOs are demoted to Workers.
   - At most one **Lab Overseer** (`AgentKind::LabOverseer`) per Standard Lab (extras become Workers). One-time backfill of LOs for existing Labs runs only while `LO_BACKFILL_PENDING_KEY` (set by migration v5) is present, then removes the key so any LO the user later deletes stays deleted.
3. **Protected rows:** `Store::delete_lab` refuses to delete the Command Lab and `Store::delete_agent` refuses to delete the Environment Overseer, returning `DbError::Protected`.
4. **Derived-only Overseer conduits:** `LinkKind::Overseer` links from the Command Lab to each Standard Lab are derived on the canvas in `derive_effective_conduits` and are never persisted in `lab_links`.
5. **Command Lab workspace isolation:**
   - The Command Lab's folder holds the generated knowledge pack and overseer data and is never treated as a shared workspace when auto-detecting shared-folder conduits between Labs.
   - The Command Lab has no MCP or skill rack (no workers live there); only its folder column and tool bay are laid out so the Environment Overseer's own tool calls have a destination.
   - In Standard Labs, only worker agents determine which CLI's MCPs are shown in the right column; overseers do not contribute MCPs there.
   - `Lab::effective_auto_watch` is always `false` for the Command Lab.

## Consequences

- Startup is idempotent and self-healing against duplicate singleton rows.
- User deletions of per-Lab Overseers are respected across restarts.
- Command Lab internal files never leak into worker `--add-dir` mounts or shared-folder conduits.
