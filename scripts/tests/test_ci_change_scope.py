#!/usr/bin/env python3
"""ci.yml may take the docs-only fast path only when every changed file is a doc.

The required checks report success without running anything when `docs_only` is true. dorny/paths-filter answers
"does ANY changed file match", so `docs_only` was true for a pull request that mixed one doc with a workflow or
script change, and its Test job passed with every step skipped. These cases read the filter lists and the output
expression from ci.yml itself and evaluate them the way the action does.

    python3 scripts/tests/test_ci_change_scope.py
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

CI = Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"
EXPRESSION = ("${{ steps.filter.outputs.touches_docs == 'true' && "
              "steps.outside.outputs.outside_docs == 'false' }}")
FAIL: list[str] = []


def check(desc: str, ok: bool, detail: object = "") -> None:
    print(("  ok   " if ok else "  FAIL ") + desc + ("" if ok else f" :: {detail}"))
    if not ok:
        FAIL.append(desc)


def patterns(text: str, name: str) -> list[str]:
    """The quoted list items under the one line `name:` (comments between items are allowed)."""
    blocks = re.findall(rf"^( +){name}:\n((?:\1 +(?:- '[^']+'|#.*)\n)+)", text, re.M)
    assert len(blocks) == 1, f"{name}: expected one filter list, found {len(blocks)}"
    return re.findall(r"^ +- '([^']+)'$", blocks[0][1], re.M)


def matches(pattern: str, path: str) -> bool:
    """The subset of picomatch (dot: true) these lists use: literals, `*`, `**` and a leading `!`."""
    if pattern.startswith("!"):
        return not matches(pattern[1:], path)
    assert not re.search(r"[?\[\]{}()+@!]", pattern), f"pattern syntax not modelled here: {pattern}"
    out = re.escape(pattern).replace(r"\*\*/", "(?:.*/)?").replace(r"\*\*", ".*").replace(r"\*", "[^/]*")
    return re.fullmatch(out, path) is not None


def docs_only(touches: list[str], outside: list[str], files: list[str]) -> bool:
    some = any(any(matches(p, f) for p in touches) for f in files)
    every = any(all(matches(p, f) for p in outside) for f in files)
    return some and not every


def main() -> int:
    text = CI.read_text()
    touches, outside = patterns(text, "touches_docs"), patterns(text, "outside_docs")

    check("the docs_only output is the expression evaluated here", f"      docs_only: {EXPRESSION}\n" in text)
    step = re.search(r"        id: outside\n        with:\n          predicate-quantifier: every\n          filters:", text)
    check("the outside step uses the `every` quantifier", step is not None)
    first = re.search(r"        id: filter\n        with:\n          filters:", text)
    check("the filter step keeps the default quantifier", first is not None)
    check("outside_docs is everything except exactly the touches_docs list",
          outside == ["**"] + ["!" + p for p in touches], (touches, outside))

    for want, files in (
            (True, ["docs/ci/CI_CURRENT_STATUS.md"]),
            (True, ["AGENTS.md", "CLAUDE.md"]),
            (True, ["website/src/pages/index.astro", "docs/a.md", ".github/ISSUE_POLICY.md"]),
            (True, ["docs/scripts/doc_control_check.py"]),
            (False, ["docs/ci/CI_CURRENT_STATUS.md", ".github/workflows/ci.yml"]),
            (False, ["docs/a.md", "scripts/icn-evidence.py"]),
            (False, ["AGENTS.md", "ops/state/truth/agents.json"]),
            (False, ["website/a.css", "sdk/typescript/src/index.ts"]),
            (False, ["docs/a.md", "icn/crates/icn-store/src/lib.rs"]),
            (False, ["docs/a.md", "icn/deny.toml"]),
            (False, ["README.md", "sdk/README.md"]),
            (False, [".github/workflows/ci.yml"]),
            (False, ["docs/a.md", ".agents/skills/push/SKILL.md"]),
            (False, [])):
        got = docs_only(touches, outside, files)
        check(f"docs_only is {want} for {files}", got is want, got)

    old = any(matches(p, f) for p in touches for f in ["docs/a.md", ".github/workflows/ci.yml"])
    check("control: the docs list alone would have called that mixed change docs-only", old)

    # Every fast-path consumer keeps the second, Rust-specific guard.
    lone = [ln.strip() for ln in text.splitlines()
            if re.search(r"if: needs\.changes\.outputs\.docs_only == 'true'", ln) and "has_rust != 'true'" not in ln]
    check("no fast path skips on docs_only without the has_rust guard", not lone, lone)

    print("\nall checks passed" if not FAIL else f"\nFAILED: {len(FAIL)}")
    return 1 if FAIL else 0


if __name__ == "__main__":
    sys.exit(main())
