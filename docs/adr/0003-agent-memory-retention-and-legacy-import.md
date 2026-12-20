# ADR 0003: Agent memory auto-pruning scope and legacy file migration

- **Status:** Accepted
- **Area:** `src/db/store.rs` (`prune_memories`, `import_legacy_memory`), `src/model/agent.rs`

## Decision

1. **Auto-pruning scope:** `Store::prune_memories` deletes unlocked memories older than the TTL cutoff *only* for overseer agents (`env_overseer`, `lab_overseer`) whose `memory_auto_prune` flag is enabled (`1`). Worker notes never auto-expire.
2. **Legacy file import:** `Store::import_legacy_memory` imports legacy `memory.md` (Environment Overseer) and `lab_memory/<lab_id>.md` (Lab Overseers) into `agent_memories` and renames each imported file to `*.migrated`.
3. **Idempotency:** import skips any agent that already has memory rows in SQLite and leaves files untouched if their Lab does not yet have a Lab Overseer.

## Consequences

- Overseer scratch memory stays bounded without risking loss of pinned (`locked`) notes or worker notes.
- Existing markdown memory files migrate once without destructive deletion.
