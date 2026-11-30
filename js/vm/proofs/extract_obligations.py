#!/usr/bin/env python3
"""Extract unsafe-block obligations from js/vm/src/raw/ops.rs and generate or check
js/vm/proofs/ExactJsRaw/Manifest.lean.

Fails nonzero if:
- any `unsafe` keyword appears in js/vm/src/ outside js/vm/src/raw/ops.rs
- any `unsafe` block in js/vm/src/raw/ops.rs lacks an `// OBLIGATION` header
- any obligation id or theorem name is duplicated or malformed
- in `--check` mode, Manifest.lean does not match the generated manifest
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]  # js/vm
SRC = ROOT / "src"
OPS = SRC / "raw" / "ops.rs"
MANIFEST = ROOT / "proofs" / "ExactJsRaw" / "Manifest.lean"

OBL_RE = re.compile(
    r"^\s*//\s*OBLIGATION\s+(U\d{2})\s+\[([a-e])\]\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*:\s*(.+?)\s*$"
)
UNSAFE_TOK_RE = re.compile(r"\bunsafe\b")


def strip_comments_and_strings(text: str) -> str:
    """Replace comments and string/char literals with spaces, preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(text)
    block_depth = 0
    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if block_depth > 0:
            if ch == "/" and nxt == "*":
                block_depth += 1
                out.append("  ")
                i += 2
            elif ch == "*" and nxt == "/":
                block_depth -= 1
                out.append("  ")
                i += 2
            else:
                out.append("\n" if ch == "\n" else " ")
                i += 1
            continue
        if ch == "/" and nxt == "/":
            while i < n and text[i] != "\n":
                out.append(" ")
                i += 1
            continue
        if ch == "/" and nxt == "*":
            block_depth = 1
            out.append("  ")
            i += 2
            continue
        if ch == '"':
            out.append(" ")
            i += 1
            while i < n:
                if text[i] == "\\" and i + 1 < n:
                    out.append("  ")
                    i += 2
                elif text[i] == '"':
                    out.append(" ")
                    i += 1
                    break
                else:
                    out.append("\n" if text[i] == "\n" else " ")
                    i += 1
            continue
        if ch == "r" and (nxt == '"' or nxt == "#"):
            hashes = 0
            j = i + 1
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                out.append(" " * (j - i + 1))
                i = j + 1
                end_seq = '"' + "#" * hashes
                while i < n:
                    if text.startswith(end_seq, i):
                        out.append(" " * len(end_seq))
                        i += len(end_seq)
                        break
                    out.append("\n" if text[i] == "\n" else " ")
                    i += 1
                continue
        if ch == "'":
            # Lifetime vs char literal: char literal closes with ' within 1..=6 chars
            if i + 1 < n and text[i + 1] == "\\":
                j = i + 2
                while j < n and text[j] != "'" and text[j] != "\n" and j - i <= 8:
                    j += 1
                if j < n and text[j] == "'":
                    out.append(" " * (j - i + 1))
                    i = j + 1
                    continue
            elif i + 2 < n and text[i + 2] == "'":
                out.append("   ")
                i += 3
                continue
        out.append(ch)
        i += 1
    return "".join(out)


def check_confinement() -> list[str]:
    errors: list[str] = []
    for path in sorted(SRC.rglob("*.rs")):
        if path.resolve() == OPS.resolve():
            continue
        cleaned = strip_comments_and_strings(path.read_text(encoding="utf-8"))
        for lineno, line in enumerate(cleaned.splitlines(), 1):
            if UNSAFE_TOK_RE.search(line):
                rel = path.relative_to(ROOT)
                errors.append(f"{rel}:{lineno}: disallowed `unsafe` outside src/raw/ops.rs")
    return errors


def extract_ops_obligations() -> tuple[list[dict[str, str | int]], list[str]]:
    errors: list[str] = []
    raw_text = OPS.read_text(encoding="utf-8")
    raw_lines = raw_text.splitlines()
    clean_lines = strip_comments_and_strings(raw_text).splitlines()

    obligations: list[dict[str, str | int]] = []
    seen_ids: set[str] = set()
    seen_thms: set[str] = set()
    pending_obl: dict[str, str | int] | None = None
    fn_name = "<top>"
    fn_re = re.compile(r"\bfn\s+([a-zA-Z_][a-zA-Z0-9_]*)")

    for idx, (raw_line, clean_line) in enumerate(zip(raw_lines, clean_lines), 1):
        m_obl = OBL_RE.match(raw_line)
        if m_obl:
            if pending_obl is not None:
                errors.append(
                    f"src/raw/ops.rs:{pending_obl['obl_line']}: OBLIGATION {pending_obl['id']} has no unsafe block"
                )
            oid, cat, thm, stmt = m_obl.groups()
            pending_obl = {
                "id": oid,
                "cat": cat,
                "thm": thm,
                "stmt": stmt,
                "obl_line": idx,
            }
            continue

        m_fn = fn_re.search(clean_line)
        if m_fn:
            fn_name = m_fn.group(1)

        matches = list(UNSAFE_TOK_RE.finditer(clean_line))
        if matches:
            if len(matches) > 1:
                errors.append(f"src/raw/ops.rs:{idx}: multiple `unsafe` tokens on one line")
                continue
            if pending_obl is None:
                errors.append(f"src/raw/ops.rs:{idx}: `unsafe` block has no OBLIGATION comment")
                continue
            oid = str(pending_obl["id"])
            thm = str(pending_obl["thm"])
            if oid in seen_ids:
                errors.append(f"src/raw/ops.rs:{idx}: duplicate obligation id {oid}")
            if thm in seen_thms:
                errors.append(f"src/raw/ops.rs:{idx}: duplicate theorem name {thm}")
            seen_ids.add(oid)
            seen_thms.add(thm)
            pending_obl["fn"] = fn_name
            pending_obl["line"] = idx
            obligations.append(pending_obl)
            pending_obl = None

    if pending_obl is not None:
        errors.append(
            f"src/raw/ops.rs:{pending_obl['obl_line']}: trailing OBLIGATION {pending_obl['id']} with no unsafe block"
        )
    if not obligations:
        errors.append("src/raw/ops.rs: no unsafe blocks found")
    return obligations, errors


def escape_lean(s: str) -> str:
    return s.replace("\\", "\\\\").replace('"', '\\"')


def render_manifest(obligations: list[dict[str, str | int]]) -> str:
    lines = [
        "import ExactJsRaw.Obligations",
        "",
        "/-! Generated from `js/vm/src/raw/ops.rs` by `extract_obligations.py`.",
        "    Do not edit by hand. Every `unsafe` block in `js/vm/src/raw/ops.rs`",
        "    must name a theorem in `ExactJsRaw.Obligations`; omitting one fails `lake build`. -/",
        "",
        "namespace ExactJsRaw.Manifest",
        "",
        "structure Entry where",
        "  id : String",
        "  category : String",
        "  rustFn : String",
        "  rustLine : Nat",
        "  theoremName : String",
        "  statement : String",
        "  deriving Repr, DecidableEq",
        "",
        "def entries : List Entry := [",
    ]
    for i, o in enumerate(obligations):
        comma = "," if i + 1 < len(obligations) else ""
        lines.append(
            f'  {{ id := "{o["id"]}", category := "{o["cat"]}", rustFn := "{o["fn"]}", '
            f'rustLine := {o["line"]}, theoremName := "{o["thm"]}", '
            f'statement := "{escape_lean(str(o["stmt"]))}" }}{comma}'
        )
    lines.extend(
        [
            "]",
            "",
            f"theorem entry_count : entries.length = {len(obligations)} := by rfl",
            "",
            "-- Elaboration-time binding to every required theorem in ExactJsRaw.Obligations.",
        ]
    )
    for o in obligations:
        lines.append(
            f"theorem check_{o['id']} : True := by"
            f"\n  have _ := @ExactJsRaw.Obligations.{o['thm']}"
            f"\n  trivial"
        )
    lines.extend(["", "end ExactJsRaw.Manifest", ""])
    return "\n".join(lines)


def main() -> int:
    ap = argparse.ArgumentParser()
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="write ExactJsRaw/Manifest.lean")
    mode.add_argument("--check", action="store_true", help="verify confinement and Manifest.lean")
    mode.add_argument("--list", action="store_true", help="print extracted obligations")
    args = ap.parse_args()

    errors = check_confinement()
    obligations, op_errors = extract_ops_obligations()
    errors.extend(op_errors)
    if errors:
        for e in errors:
            print(f"error: {e}", file=sys.stderr)
        return 1

    rendered = render_manifest(obligations)
    if args.list:
        for o in obligations:
            print(f"{o['id']}\t[{o['cat']}]\tops.rs:{o['line']} ({o['fn']})\t{o['thm']}\t{o['stmt']}")
        return 0
    if args.write:
        MANIFEST.parent.mkdir(parents=True, exist_ok=True)
        MANIFEST.write_text(rendered, encoding="utf-8")
        print(f"wrote {MANIFEST.relative_to(ROOT)} ({len(obligations)} obligations)")
        return 0
    if not MANIFEST.exists() or MANIFEST.read_text(encoding="utf-8") != rendered:
        print(
            "error: js/vm/proofs/ExactJsRaw/Manifest.lean is out of date with js/vm/src/raw/ops.rs; "
            "run `python3 js/vm/proofs/extract_obligations.py --write`",
            file=sys.stderr,
        )
        return 1
    print(f"ok: {len(obligations)} obligations verified and confined to src/raw/ops.rs")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
