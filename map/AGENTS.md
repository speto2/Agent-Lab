# Agent Lab — System Map

Walkable edit graph of the `agent-lab` Rust codebase: what the nouns are, how they move, and what else moves when you edit one.

## Where things live

| Folder | What it holds |
|---|---|
| [CONTEXT.md](CONTEXT.md) | How to walk this map, universe definitions, and verification rules |
| [objects/CONTEXT.md](objects/CONTEXT.md) | Noun cards grouped by edit domain (`workspace/`, `agents/`, `runtime/`, `ui/`) |
| [processes/_index.md](processes/_index.md) | Verb cards for end-to-end runtime movements |
| [effects/CONTEXT.md](effects/CONTEXT.md) | Change-impact index: which cards to open before an edit |
| [effects/invariants.md](effects/invariants.md) | Cross-cutting rules that break silently, and outside boundaries |
| [_meta/schema.md](_meta/schema.md) | Closed node types (`object`, `process`) and frontmatter contract |
| `_templates/` | Blank starters (`object.md`, `process.md`) |
| `_tools/` | `index.py` (rebuilds `_index.md`), `links.py` (verifies all relative links) |

## Name collisions (product vs. code)

| Product term | Code reality | Start card |
|---|---|---|
| **Lab** | `Lab` room + folder list + canvas rect (`src/model/lab.rs`) | [lab.md](objects/workspace/lab.md) |
| **Conduit** | Derived `EffectiveConduit` + `HandoffPacket` (`src/sim/world.rs`), distinct from persisted `LabLink` | [lab-link-and-conduit.md](objects/workspace/lab-link-and-conduit.md) |
| **Agent** | Split across `AgentConfig` (DB), `AgentStatus` (runtime), `AgentSimState` (2D), `AgentWindowState` (UI) | [agent.md](objects/agents/agent.md) |
| **Station / Workbench** | `StationKind` enum + computed `StationLayout` anchor rect | [station-and-world-sim.md](objects/workspace/station-and-world-sim.md) |
| **Usage / Quota** | 3 structs: `AgentUsageStats` (SQLite), `AgyQuotaSnapshot` (CLI), `ClaudeUsageSnapshot` (local+stream) | [usage-and-quotas.md](objects/agents/usage-and-quotas.md) |
| **Night Shift / Workflow** | `Workflow` + `WorkflowRun` (`model/workflow.rs`), `execute_workflow` (`scheduler.rs`), cron loop (`manager.rs`) | [workflow.md](objects/runtime/workflow.md) |

## Route by question

| Question | Go to |
|---|---|
| "What is X and who touches it?" | [objects/CONTEXT.md](objects/CONTEXT.md) |
| "How does flow Y execute end-to-end?" | [processes/_index.md](processes/_index.md) |
| "I am changing Z — what else moves?" | [effects/CONTEXT.md](effects/CONTEXT.md) |
| "Add or update a card" | [_meta/schema.md](_meta/schema.md) then regenerate `_index.md` |
