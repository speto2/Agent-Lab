# System Map — Walking & Maintenance Contract

How to read, use, and keep the Agent Lab system map truthful.

## How to walk

1. Start at root [AGENTS.md](../AGENTS.md) -> [map/AGENTS.md](AGENTS.md).
2. For an edit, open [effects/CONTEXT.md](effects/CONTEXT.md) first to get the exact card set.
3. For a noun, open [objects/CONTEXT.md](objects/CONTEXT.md) -> `<cluster>/_index.md` -> the card.
4. For a runtime flow, open [processes/_index.md](processes/_index.md) -> the process card.
5. Follow `See` links straight into `src/` before editing. Never slurp all of `objects/`.

**Context budget:** Entry + one index + 1–2 cards stays well under 8,000 tokens.

## Universes

- **live:** In force in `src/` and `tests/`. Implement and cite against these.
- **leftover:** Present in code, no longer primary path. Touch only if in scope.
- **ghost:** Named or planned, not wired. Do not implement against these.

## Source of truth & verification

- `src/` and `tests/` are always the source of truth; the map cites them (`path:line`) and never duplicates implementation essays.
- `status: verified` requires `verified_date` and source citations. Because this workspace is not currently a git repository (as of 2026-12-14), `verified_ref` records `working-tree` instead of a commit SHA; update to a commit hash once git is initialized.
- Never hand-edit `_index.md` files. Rebuild with:
  `python3 -I map/_tools/index.py map/objects/workspace map/objects/agents map/objects/runtime map/objects/ui map/processes`
- Verify all links from the repository root with:
  `python3 -I map/_tools/links.py .`

## External boundaries

- **No known outside repo consumers** point into `/home/ty/Documents/Agent Lab` (confirmed by owner 2026-12-14).
- **External runtime surfaces** accessed by the binary are recorded on their owning cards: SQLite DB via `ProjectDirs::from("dev", "agent-lab", "AgentLab")` (`~/.local/share/agentlab/agent_lab.db` on Linux; `README.md` says `agent-lab`), `~/.claude/history.jsonl`, `~/.claude/stats-cache.json`, `~/.gemini/antigravity-cli/mcp/`, and local `agy` / `claude` CLIs.
