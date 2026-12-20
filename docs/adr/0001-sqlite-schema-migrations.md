# ADR 0001: Append-only SQLite schema migrations via `PRAGMA user_version`

- **Status:** Accepted
- **Area:** `src/db/store.rs` (`MIGRATIONS`, `run_migrations`, `add_column_if_missing`)

## Decision

Schema evolution is tracked with SQLite `PRAGMA user_version` and executed from the ordered `MIGRATIONS` slice after `init_schema` creates baseline tables:

1. Entry `i` upgrades the database from version `i` to `i + 1`.
2. **Append-only:** shipped entries must never be edited, removed, or reordered, because existing user databases have already recorded their `user_version`.
3. **Transactional per step:** each migration and its `PRAGMA user_version` bump execute in a single transaction, so a failure leaves the database at the last good version.
4. **Forward compatibility:** if a database's `user_version` is newer than `MIGRATIONS.len()`, migrations are skipped with a warning rather than failing startup.
5. **Nullable / defaulted columns:** `add_column_if_missing` requires any `NOT NULL` column to include a `DEFAULT` clause so existing rows remain valid.
6. **Lab deletion cascades:** `Store::delete_lab` removes the lab, its links, its agents, and each agent's messages and usage stats in one transaction, while detaching workflows (`lab_id = NULL`) rather than deleting them.
7. **Custom preset deletion:** `Store::delete_custom_preset` clears `role_id` / `personality_id` references on agents in the same transaction so no dangling preset IDs remain.

## Consequences

- Safe, idempotent upgrades across releases without external migration tooling.
- Contributors must always append new migrations at the end of `MIGRATIONS`.
