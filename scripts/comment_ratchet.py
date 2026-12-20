#!/usr/bin/env python3
"""Ratcheting comment auditor for Agent Lab Rust sources."""
import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RATCHET_PATH = ROOT / ".comment-ratchet.json"


def scan_rust_file(path: Path):
    text = path.read_text(encoding="utf-8")
    n = len(text)
    i = 0
    line = 1
    comments = []

    def line_start_idx(pos):
        idx = text.rfind("\n", 0, pos)
        return 0 if idx == -1 else idx + 1

    while i < n:
        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
            continue

        if ch in ("r", "b", "c"):
            j = i
            if ch in ("b", "c") and j + 1 < n and text[j + 1] == "r":
                j += 1
            if text[j] == "r":
                prev_ok = i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
                if prev_ok:
                    k = j + 1
                    hashes = 0
                    while k < n and text[k] == "#":
                        hashes += 1
                        k += 1
                    if k < n and text[k] == '"':
                        k += 1
                        closing = '"' + ("#" * hashes)
                        end = text.find(closing, k)
                        end_pos = n if end == -1 else end + len(closing)
                        line += text[i:end_pos].count("\n")
                        i = end_pos
                        continue
            if ch in ("b", "c") and i + 1 < n and text[i + 1] == '"':
                prev_ok = i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
                if prev_ok:
                    i += 2
                    while i < n:
                        if text[i] == "\\":
                            if i + 1 < n and text[i + 1] == "\n":
                                line += 1
                            i += 2
                            continue
                        if text[i] == "\n":
                            line += 1
                        if text[i] == '"':
                            i += 1
                            break
                        i += 1
                    continue

        if ch == '"':
            i += 1
            while i < n:
                if text[i] == "\\":
                    if i + 1 < n and text[i + 1] == "\n":
                        line += 1
                    i += 2
                    continue
                if text[i] == "\n":
                    line += 1
                if text[i] == '"':
                    i += 1
                    break
                i += 1
            continue

        if ch == "'":
            if i + 1 < n and text[i + 1] == "\\":
                k = i + 2
                while k < n and text[k] != "'" and text[k] != "\n":
                    k += 1
                if k < n and text[k] == "'":
                    i = k + 1
                    continue
            elif i + 2 < n and text[i + 2] == "'":
                i += 3
                continue
            i += 1
            continue

        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            start_pos = i
            start_line = line
            end = text.find("\n", i)
            if end == -1:
                end = n
            raw = text[start_pos:end]
            inline = bool(text[line_start_idx(start_pos):start_pos].strip())
            if raw.startswith("///") and not raw.startswith("////"):
                kind = "doc_outer"
            elif raw.startswith("//!"):
                kind = "doc_inner"
            else:
                kind = "line"
            comments.append({
                "start_line": start_line,
                "end_line": start_line,
                "kind": kind,
                "inline": inline,
                "text": raw,
            })
            i = end
            continue

        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            start_pos = i
            start_line = line
            inline = bool(text[line_start_idx(start_pos):start_pos].strip())
            depth = 1
            i += 2
            while i < n and depth > 0:
                if text[i] == "\n":
                    line += 1
                    i += 1
                elif text[i] == "/" and i + 1 < n and text[i + 1] == "*":
                    depth += 1
                    i += 2
                elif text[i] == "*" and i + 1 < n and text[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            raw = text[start_pos:i]
            suffix_end = text.find("\n", i)
            if suffix_end == -1:
                suffix_end = n
            if text[i:suffix_end].strip():
                inline = True
            kind = "block_doc" if (raw.startswith("/**") or raw.startswith("/*!")) else "block"
            comments.append({
                "start_line": start_line,
                "end_line": line,
                "kind": kind,
                "inline": inline,
                "text": raw,
            })
            continue

        i += 1

    lines = text.splitlines()
    blocks = []
    for c in comments:
        if (
            blocks
            and not c["inline"]
            and not blocks[-1]["inline"]
            and c["kind"] == blocks[-1]["kind"]
            and c["start_line"] == blocks[-1]["end_line"] + 1
        ):
            blocks[-1]["end_line"] = c["end_line"]
            blocks[-1]["lines"].append(c["text"])
        else:
            blocks.append({
                "start_line": c["start_line"],
                "end_line": c["end_line"],
                "kind": c["kind"],
                "inline": c["inline"],
                "lines": [c["text"]],
            })

    for b in blocks:
        next_idx = b["end_line"]
        b["next_code"] = lines[next_idx].strip() if next_idx < len(lines) else ""
        if b["inline"]:
            b["full_line"] = lines[b["start_line"] - 1].strip()

    comment_lines = sum((c["end_line"] - c["start_line"] + 1) for c in comments)
    pure_lines = sum((c["end_line"] - c["start_line"] + 1) for c in comments if not c["inline"])
    return {
        "comment_lines": comment_lines,
        "pure_lines": pure_lines,
        "inline_lines": comment_lines - pure_lines,
        "blocks": blocks,
    }


def iter_rust_files():
    for folder in ("src", "tests"):
        base = ROOT / folder
        if base.exists():
            for path in sorted(base.rglob("*.rs")):
                yield path


def cmd_stats(_args):
    total_comment_lines = 0
    total_pure = 0
    total_inline = 0
    total_blocks = 0
    files_with_comments = 0
    for path in iter_rust_files():
        rel = str(path.relative_to(ROOT))
        res = scan_rust_file(path)
        if res["comment_lines"] > 0:
            files_with_comments += 1
            total_comment_lines += res["comment_lines"]
            total_pure += res["pure_lines"]
            total_inline += res["inline_lines"]
            total_blocks += len(res["blocks"])
            print(f"  {rel:34s} total={res['comment_lines']:3d}  pure={res['pure_lines']:3d}  inline={res['inline_lines']:2d}  blocks={len(res['blocks']):3d}")
    print(f"\nRemaining files with comments: {files_with_comments}")
    print(f"Remaining comment lines:       {total_comment_lines} ({total_pure} pure-comment lines + {total_inline} inline, {total_blocks} blocks)")


def cmd_list(args):
    target = (ROOT / args.path).resolve() if args.path else ROOT
    for path in iter_rust_files():
        if target.is_file() and path.resolve() != target:
            continue
        if target.is_dir() and target not in path.resolve().parents:
            continue
        res = scan_rust_file(path)
        if not res["blocks"]:
            continue
        rel = str(path.relative_to(ROOT))
        print(f"\n=== {rel} ({res['comment_lines']} lines) ===")
        for b in res["blocks"]:
            s, e, k = b["start_line"], b["end_line"], b["kind"]
            loc = f"L{s}" if s == e else f"L{s}-L{e}"
            text = " | ".join(l.strip() for l in b["lines"])
            ctx = b.get("full_line") if b["inline"] else b["next_code"]
            print(f"  [{loc}] ({k}) {text}")
            print(f"       -> {ctx[:110]}")


def cmd_tighten(args):
    existing = {}
    if RATCHET_PATH.exists():
        existing = json.loads(RATCHET_PATH.read_text(encoding="utf-8"))

    updated = {}
    violations = []
    for path in iter_rust_files():
        rel = str(path.relative_to(ROOT))
        count = scan_rust_file(path)["comment_lines"]
        if existing and not args.init:
            allowed = existing.get(rel, 0)
            if count > allowed:
                violations.append((rel, count, allowed))
        if count > 0:
            updated[rel] = count

    if violations:
        print("Refusing to raise ratchet for:", file=sys.stderr)
        for rel, count, allowed in violations:
            print(f"  {rel}: {count} > allowed {allowed}", file=sys.stderr)
        sys.exit(1)

    RATCHET_PATH.write_text(json.dumps(updated, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"Wrote {RATCHET_PATH.relative_to(ROOT)} ({len(updated)} files, {sum(updated.values())} total budgeted comment lines)")


def main():
    parser = argparse.ArgumentParser(description="Agent Lab comment ratchet auditor")
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("stats", help="Show remaining comment counts per file")
    p_list = sub.add_parser("list", help="List comment blocks with context")
    p_list.add_argument("path", nargs="?", help="Optional file or directory to filter")
    p_tighten = sub.add_parser("tighten", help="Tighten .comment-ratchet.json downward only")
    p_tighten.add_argument("--init", action="store_true", help="Initialize baseline from current repo state")
    args = parser.parse_args()
    if args.cmd == "stats":
        cmd_stats(args)
    elif args.cmd == "list":
        cmd_list(args)
    elif args.cmd == "tighten":
        cmd_tighten(args)


if __name__ == "__main__":
    main()
