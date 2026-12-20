# ADR 0004: Deferred `[System Persona & Instructions]` header for `agy`

- **Status:** Accepted
- **Area:** `src/db/store.rs` (`agy_persona_pending`, `set_agy_persona_pending`)

## Decision

When an `agy` agent's session starts with a raw slash command (which bypasses the persona prompt wrapper), `Store` persists an `agy_persona_pending:<agent_id>` flag in `app_settings` across restarts. On the agent's first normal turn, the runtime checks this flag and injects the `[System Persona & Instructions]` header, then clears the flag.

## Consequences

- `agy` agents that begin with a slash command still receive their configured Role and Personality instructions on their first conversational turn, even if Agent Lab restarts in between.
