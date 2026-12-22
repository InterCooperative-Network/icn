#!/usr/bin/env python3
"""`generate-agent-context-spine.py --brief` must look up the path it was given.

It stripped every leading `.` and `/`, so `.claude/agents/x.md` was looked up as `claude/agents/x.md` and an absolute
path never matched. The reader then got the "no direct guidance match" fallback for the wrong path.

    python3 scripts/tests/test_context_brief_paths.py
"""
from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/generate-agent-context-spine.py"
spec = importlib.util.spec_from_file_location("spine", SCRIPT)
gen = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gen)
FAIL: list[str] = []

SPINE = {"nodes": [
    {"id": "path:claude", "type": "path_guidance", "name": "agents", "match": ".claude/"},
    {"id": "path:undotted", "type": "path_guidance", "name": "wrong", "match": "claude/"},
    {"id": "path:docs", "type": "path_guidance", "name": "docs", "match": "docs/"},
], "edges": []}


def check(desc: str, ok: bool, detail: object = "") -> None:
    print(("  ok   " if ok else "  FAIL ") + desc + ("" if ok else f" :: {detail}"))
    if not ok:
        FAIL.append(desc)


for given, path, areas in (
        (".claude/agents/icn-ops.md", ".claude/agents/icn-ops.md", ["agents"]),
        ("./.claude/agents/icn-ops.md", ".claude/agents/icn-ops.md", ["agents"]),
        ("docs/a.md", "docs/a.md", ["docs"]),
        ("./docs/a.md", "docs/a.md", ["docs"]),
        (" docs/a.md ", "docs/a.md", ["docs"]),
        ("docs", "docs", ["docs"]),
        ("docs/", "docs", ["docs"]),
        (".github/workflows/ci.yml", ".github/workflows/ci.yml", []),
        ("../docs/a.md", "../docs/a.md", []),
        (".", ".", [])):
    entry = gen.compute_brief(SPINE, [given])["paths"][0]
    check(f"{given!r} is looked up as {path!r}", (entry["path"], entry["areas"]) == (path, areas),
          (entry["path"], entry["areas"]))

run = subprocess.run([sys.executable, str(SCRIPT), "--brief", str(ROOT / "docs/a.md"), "/outside/docs/a.md"],
                     capture_output=True, text=True, cwd="/")
got = [e["path"] for e in json.loads(run.stdout)["paths"]] if run.returncode == 0 else run.stderr
check("an absolute path in this repository is made relative; one outside is left alone",
      got == ["docs/a.md", "/outside/docs/a.md"], got)

print("\nall checks passed" if not FAIL else f"\nFAILED: {len(FAIL)}")
sys.exit(1 if FAIL else 0)
