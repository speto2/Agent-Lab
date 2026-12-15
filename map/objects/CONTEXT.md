# Objects — Noun Clusters

Noun cards grouped by how an editor asks, not 1:1 with `src/` folders.

| Cluster | What lives here | Index |
|---|---|---|
| **workspace** | Labs (rooms & folders), persisted links vs. derived conduits, stations & 2D world physics | [workspace/_index.md](workspace/_index.md) |
| **agents** | Agent identity/status/sim state, chat messages & tool calls, token usage & provider quotas | [agents/_index.md](agents/_index.md) |
| **runtime** | Async runtime manager, stream-json protocol & station classifier, `agy`/`claude` CLI adapters, workflows, SQLite store | [runtime/_index.md](runtime/_index.md) |
| **ui** | `AgentLabApp` shell, blueprint canvas & camera, top bar, sidebar, floating agent windows & dialogs | [ui/_index.md](ui/_index.md) |

Rebuild all object indexes after adding or changing cards:

```bash
python3 -I map/_tools/index.py map/objects/workspace map/objects/agents map/objects/runtime map/objects/ui
```
