#!/usr/bin/env python3
"""check-prompt-path-refs.py — repository paths named in prompt surfaces must exist.

Agents, rules, commands, skills and the CLAUDE.md/AGENTS.md files tell a model where code lives.
A path that no longer exists sends it to a dead end, and nothing else in the repository noticed
(the skill registry scans skills for retired roots, not for dead paths, and does not scan agents
at all). This check resolves every backticked repository path in those files against the checkout.

What counts as a reference
  A backtick span that, after stripping a trailing `:line`, `#anchor` or punctuation, either
    - starts with a top-level repository directory (docs/, scripts/, icn/, web/ and so on: TOP_LEVEL),
    - starts with a directory of the Cargo workspace such as `crates/`, `apps/` or `bins/` (UNDER_ICN;
      these also resolve under `icn/`), or
    - starts with a crate directory name (`icn-net/src/actor.rs`, resolved under `icn/crates/`).
  Paths with a build-output component (dist, target, node_modules, build) are not checked.
  Brace groups (`a/{x,y}.json`) are expanded. A span containing `*`, `<`, `>`, `$`, `~`, spaces or a
  URL scheme is not a literal path and is skipped. A span on a line that also contains an allow
  marker (`<!-- path-ok -->`) is skipped, for deliberate references to removed files.

It also rejects volatile claims in the same files (rules in VOLATILE_RULES): a machine-specific
`/home/ubuntu` root, the retired `projects/icn` clone unless the line marks it legacy, hardcoded
crate/skill/agent/ADR/endpoint counts, and numbered sprints. A deliberate mention carries
`<!-- volatile-ok -->`.

Exit codes: 0 every reference resolves; 1 at least one dead reference; 2 usage or I/O error.

Usage:
    python3 scripts/check-prompt-path-refs.py [--repo-root PATH] [--json] [FILE ...]
With no FILE arguments the default prompt surfaces are scanned.
"""

from __future__ import annotations

import argparse
import itertools
import json
import re
import sys
from pathlib import Path

DEFAULT_GLOBS = (
    "CLAUDE.md",
    "AGENTS.md",
    "ops/CLAUDE.md",
    "website/CLAUDE.md",
    ".claude/project_rules.md",
    ".claude/agents/*.md",
    ".claude/commands/*.md",
    ".claude/rules/*.md",
    ".github/agents/*.md",
    ".github/copilot-instructions.md",
    "tools/claude-code/plugins/*/agents/*.md",
    "tools/claude-code/plugins/*/commands/*.md",
    "tools/claude-code/plugins/*/skills/*/SKILL.md",
    ".claude/skills/*/SKILL.md",
    ".agents/skills/*/SKILL.md",
    ".codex/skills/*/SKILL.md",
    "docs/ai/*.md",
)
TOP_LEVEL = (
    "docs/", "scripts/", "ops/", "icn/", "crates/", "apps/", "sdk/", "website/",
    "tools/", ".claude/", ".agents/", ".github/", ".codex/", "deploy/", "bins/", "config/", "contracts/",
    "demo/", "docker/", "examples/", "institutions/", "monitoring/", "sims/", "web/",
)
CRATE_RELATIVE = re.compile(r"^icn[\w-]*/")   # `icn-net/src/actor.rs` means icn/crates/icn-net/src/actor.rs
GENERATED = {"dist", "target", "node_modules", "build"}  # build output: absent in a clean checkout
UNDER_ICN = ("crates/", "apps/", "bins/", "config/", "examples/")   # also live in the Cargo workspace
ALLOW_MARKER = "path-ok"
VOLATILE_MARKER = "volatile-ok"
# Claims that were true on one machine or one day and rot silently. Each rule is (id, pattern, line
# exemption). A deliberate mention carries `<!-- volatile-ok -->`; legacy roots may be named as such.
LEGACY_WORDS = re.compile(r"(?i)legacy|\bolder\b|retired|not truth|never (use|treat)|do not (use|assume)")
VOLATILE_RULES = [
    ("machine-root", re.compile(r"/home/ubuntu"), re.compile(r"ubuntu@")),
    ("legacy-root", re.compile(r"projects/icn\b"), LEGACY_WORDS),
    ("hardcoded-count", re.compile(r"\b\d{2,3}[ -](?:workspace )?(?:crates|skills|agents|ADRs|endpoints)\b"), None),
    ("sprint-number", re.compile(r"\b[Ss]print ?\d{1,3}\b"), None),
]
SPAN = re.compile(r"`([^`\n]+)`")
BRACE = re.compile(r"\{([^{}]*)\}")
NON_LITERAL = re.compile(r"[*<>$~\s|]|://")


def expand_braces(s: str) -> list[str]:
    m = BRACE.search(s)
    if not m:
        return [s]
    head, tail = s[: m.start()], s[m.end():]
    parts = m.group(1).split(",")
    out: list[str] = []
    for p in parts:
        out.extend(expand_braces(head + p + tail))
    return out


def normalize(span: str) -> str | None:
    """Return a candidate repository path for a backtick span, or None if it is not one."""
    s = span.strip()
    s = re.sub(r"[#:]\d+(-\d+)?$", "", s)      # path:12 or path:12-20
    s = re.sub(r"#[A-Za-z][\w.\-]*$", "", s)  # path#anchor or path#json.pointer
    s = s.rstrip(".,;:)")
    if not (s.startswith(TOP_LEVEL) or CRATE_RELATIVE.match(s)):
        return None
    if GENERATED & set(s.split("/")):
        return None
    if NON_LITERAL.search(s.replace("{", "").replace("}", "").replace(",", "")):
        return None
    return s


def resolves(root: Path, rel: str, here: Path | None = None) -> bool:
    if here is not None and (here / rel).exists():   # a file bundled next to the skill that names it
        return True
    if (root / rel).exists():
        return True
    if rel.startswith(UNDER_ICN) and (root / "icn" / rel).exists():
        return True
    if CRATE_RELATIVE.match(rel) and (root / "icn" / "crates" / rel).exists():
        return True
    return False


def scan_file(root: Path, path: Path) -> list[dict]:
    dead: list[dict] = []
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError) as exc:
        raise SystemExit(f"cannot read {path}: {exc}") from exc
    for n, line in enumerate(lines, 1):
        if VOLATILE_MARKER not in line:
            for rid, rx, exempt in VOLATILE_RULES:
                m = rx.search(line)
                if m and not (exempt and exempt.search(line)):
                    dead.append({"file": str(path.relative_to(root)), "line": n,
                                 "path": f"volatile claim [{rid}]: {m.group(0)}"})
        if ALLOW_MARKER in line:
            continue
        for m in SPAN.finditer(line):
            cand = normalize(m.group(1))
            if cand is None:
                continue
            for rel in expand_braces(cand):
                if not resolves(root, rel, path.parent):
                    dead.append({"file": str(path.relative_to(root)), "line": n, "path": rel})
    return dead


def collect(root: Path, files: list[str]) -> list[Path]:
    if files:
        return [Path(f) if Path(f).is_absolute() else root / f for f in files]
    seen: dict[Path, None] = {}
    for g in DEFAULT_GLOBS:
        for p in sorted(root.glob(g)):
            if p.is_file():
                seen[p] = None
    return list(seen)


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--repo-root", default=".")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("files", nargs="*")
    a = ap.parse_args(argv)
    root = Path(a.repo_root).resolve()
    if not (root / "AGENTS.md").is_file():
        print(f"not a repository root (no AGENTS.md): {root}", file=sys.stderr)
        return 2
    paths = collect(root, a.files)
    dead = list(itertools.chain.from_iterable(scan_file(root, p) for p in paths))
    if a.json:
        print(json.dumps({"scanned": len(paths), "dead": dead}, indent=2))
    else:
        for d in dead:
            what = d["path"] if d["path"].startswith("volatile claim") else f"dead path reference `{d['path']}`"
            print(f"{d['file']}:{d['line']}: {what}")
        status = "FAIL" if dead else "clean"
        print(f"check-prompt-path-refs: {status} ({len(paths)} files scanned, {len(dead)} dead)")
    return 1 if dead else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
