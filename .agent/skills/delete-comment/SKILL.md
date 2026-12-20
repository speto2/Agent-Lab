---
name: delete-comment
description: "Audit and remove code comments from a file, directory, or module in Agent Lab. Categorises every comment as Tautology, Excuse, Stale, or Decision Record, migrates Decision Records to docs/adr/, files issues in docs/issues/ for Excuses, deletes the comments, and tightens .comment-ratchet.json."
---

# `/delete-comment`

Repeatable workflow for ratcheting Agent Lab down to zero code comments without losing architectural context or burying hacky workarounds.

## 1. Inspect the target slice

Run the comment auditor on the requested file or directory (or view the whole repo summary):

```bash
python3 scripts/comment_ratchet.py stats
python3 scripts/comment_ratchet.py list <path>
```

Read the surrounding Rust code for every non-trivial comment before categorising it.

## 2. Categorise every comment

Classify each comment block into exactly one category:

| Category | Definition | Required action |
|---|---|---|
| **Tautology** | Repeats what the code, types, or names already say. | Delete the comment. |
| **Stale** | References removed/changed code, old invariants, or outdated behaviour. | Delete the comment. |
| **Excuse** | Justifies a hack, magic number, duplication, or workaround instead of fixing it. | Delete the comment **and** file an issue in `docs/issues/` (update `docs/issues/README.md`) describing the root cause and fix. |
| **Decision Record** | Documents a genuinely non-obvious architectural, ordering, protocol, or persistence decision. | Move the decision into an ADR in `docs/adr/` (or append to an existing relevant ADR and update `docs/adr/README.md`), then delete the comment. |

## 3. Delete comments & tighten the ratchet

1. Delete all audited comments in the target file(s), collapsing any resulting double blank lines. Do not alter code behaviour.
2. Lock in the lower comment count in `.comment-ratchet.json` (this refuses to raise any file's budget and removes files that reach `0`):

```bash
python3 scripts/comment_ratchet.py tighten
```

## 4. Verify

Run the comment lint test and the relevant test suite:

```bash
cargo test --test comment_lint
cargo test
```

## 5. Report

Summarise:
- Files cleaned and exact lines shed
- Count of comments by category (Tautology / Stale / Excuse / Decision Record)
- ADRs added/updated in `docs/adr/` and issues filed in `docs/issues/`
- Updated remaining comment count from `python3 scripts/comment_ratchet.py stats`
