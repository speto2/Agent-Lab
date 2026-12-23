# System Map Schema

Closed node types and authoring rules for `map/`.

## Node types

| `type:` | Folder | Template | Purpose |
|---|---|---|---|
| `object` | `map/objects/<cluster>/` | `../_templates/object.md` | Durable domain noun, state container, or UI/runtime module |
| `process` | `map/processes/` | `../_templates/process.md` | Repeatable end-to-end runtime movement across modules |

## Required frontmatter

### `object`
```yaml
---
type: object
cluster: workspace | agents | runtime | ui
universe: live | leftover | ghost
status: stub | verified | stale
verified_date: YYYY-MM-DD   # required when status: verified
verified_ref: working-tree  # or git commit SHA when tracked
description: One-line summary shown in generated _index.md
entity: src/...             # primary owning source file
---
```

### `process`
```yaml
---
type: process
status: stub | verified | stale
verified_date: YYYY-MM-DD
verified_ref: working-tree
description: One-line summary shown in generated _index.md
consumes: [../objects/.../card.md]
produces: [../objects/.../card.md]
---
```

## Card rules

- File names: `kebab-case.md`. First `# ` heading names the card.
- Every `object` card carries: one-sentence summary, **Why this shape**, **Shape** (citing symbol + file), **Connected to** (`owns`, `owned-by`, `joins`, `looks-like-but-is-not`), **If you change this** (**Hits** / **Does not hit**, first-order only), **Surfaces**, and **See** (relative markdown links to `src/` and `tests/`).
- Every `process` card carries: one-sentence movement, **Input -> Movement -> Output**, **Why this shape**, **Steps** (numbered, citing symbol + file), **If you change this** (**Hits** / **Does not hit**), **Surfaces**, and **See**.
- Inline citations name the symbol and its file, both in backticks: `` `parse_foo` (`src/foo.rs`) ``. Never cite line numbers; they go stale on the next edit. Find the symbol with `grep -n`.
- `See` links use relative markdown paths `[src/{file}.rs](../../../src/{file}.rs)` so `links.py` validates file existence.
- Generated `_index.md` files are rebuilt only by `map/_tools/index.py`.
