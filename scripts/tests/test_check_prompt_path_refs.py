#!/usr/bin/env python3
"""Tests for scripts/check-prompt-path-refs.py.

Each case builds a disposable fixture repository, runs the checker as a subprocess, and asserts on
the exit status AND the reason. A rule that cannot fail is not a rule, so every "rejects" case first
runs the unmutated fixture and requires it to be clean.

    python3 scripts/tests/test_check_prompt_path_refs.py
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

CHECKER = Path(__file__).resolve().parents[1] / "check-prompt-path-refs.py"
results: list[tuple[str, bool, str]] = []


def record(name: str, ok: bool, detail: str = "") -> None:
    results.append((name, ok, detail))
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f" :: {detail}"))


def fixture(td: Path) -> Path:
    (td / "AGENTS.md").write_text("# fixture\n")
    for rel in (
        "icn/crates/icn-ledger/src/fork_resolution.rs",
        "icn/crates/icn-net/src/actor/mod.rs",
        "icn/crates/icn-trust/src/trust_cache.rs",
        "icn/bins/icnd/src/main.rs",
        "docs/a.md",
        "ops/state/truth/policy.json",
        ".claude/skills/demo/SKILL.md",
        ".claude/skills/demo/scripts/scan.sh",
    ):
        f = td / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text("x\n")
    (td / ".claude/agents").mkdir(parents=True, exist_ok=True)
    (td / ".claude/agents/a.md").write_text("Ledger: `crates/icn-ledger/src/fork_resolution.rs`\n")
    return td


def run(root: Path, *extra: str) -> tuple[int, str]:
    p = subprocess.run([sys.executable, "-I", str(CHECKER), "--repo-root", str(root), *extra],
                       capture_output=True, text=True)
    return p.returncode, p.stdout + p.stderr


def case(name: str, agent_text: str, expect_rc: int, must_mention: str | None = None,
         must_not_mention: str | None = None, skill_text: str | None = None) -> None:
    with tempfile.TemporaryDirectory() as td:
        root = fixture(Path(td))
        rc0, out0 = run(root)
        if rc0 != 0:
            record(name, False, f"unmutated fixture was not clean: {out0.strip()[:300]}")
            return
        (root / ".claude/agents/a.md").write_text(agent_text)
        if skill_text is not None:
            (root / ".claude/skills/demo/SKILL.md").write_text(skill_text)
        rc, out = run(root)
        if rc != expect_rc:
            record(name, False, f"rc={rc}, wanted {expect_rc}: {out.strip()[:300]}")
        elif must_mention and must_mention not in out:
            record(name, False, f"rc ok but output lacks {must_mention!r}: {out.strip()[:300]}")
        elif must_not_mention and must_not_mention in out:
            record(name, False, f"output wrongly mentions {must_not_mention!r}: {out.strip()[:300]}")
        else:
            record(name, True)


# --- rejects --------------------------------------------------------------------------------
case("dead top-level path is rejected", "See `docs/gone.md`.\n", 1, "docs/gone.md")
case("dead crates/ path is rejected (resolved under icn/)",
     "| Fork | `crates/icn-ledger/src/fork_detector.rs` |\n", 1, "fork_detector.rs")
case("dead crate-relative path is rejected",
     "| NetworkActor | `icn-net/src/actor.rs` |\n", 1, "icn-net/src/actor.rs")
case("the file is reported with its line number",
     "ok\nok\nSee `docs/gone.md`.\n", 1, "a.md:3:")
case("one dead member of a brace group is rejected",
     "See `docs/{a,b}.md`.\n", 1, "docs/b.md", must_not_mention="docs/a.md`")
case("dead bins/ path is rejected (resolved under icn/)",
     "Touching `bins/icnd/src/no_such_file.rs` needs the workspace.\n", 1, "bins/icnd/src/no_such_file.rs")
case("dead path in another top-level directory is rejected", "See `web/gone/`.\n", 1, "web/gone/")
case("a binary referenced without its bins/ directory is rejected",
     "Touching `icnd/src/main.rs` needs the workspace.\n", 1, "icnd/src/main.rs")

# --- accepts --------------------------------------------------------------------------------
case("live crates/ path resolves under icn/", "`crates/icn-trust/src/trust_cache.rs`\n", 0)
case("live crate-relative directory resolves under icn/crates/", "`icn-net/src/actor/`\n", 0)
case("live bins/ path resolves", "`bins/icnd/src/main.rs`\n", 0)
case("a json-pointer anchor is stripped", "`ops/state/truth/policy.json#merge.admin_bypass`\n", 0)
case("a :line suffix is stripped", "`docs/a.md:12-20`\n", 0)
case("a glob is not a literal path", "`docs/*.md` and `docs/<name>.md` and `docs/$X.md`\n", 0)
case("a build-output directory is not checked", "`website/dist/` and `icn/target/release/`\n", 0)
case("the allow marker skips a deliberate reference", "`docs/gone.md` was removed <!-- path-ok -->\n", 0)
case("a path with spaces is prose, not a path", "`docs/some thing that is prose`\n", 0)
case("a file bundled beside the skill resolves from the skill's directory",
     "ignored\n", 0, skill_text="Run `scripts/scan.sh` from this skill.\n")

# --- dead references found in the prompts, as a pinned regression -------------------------
ORIGINAL_AUDIT = """\
| Fork detection | `crates/icn-ledger/src/fork_detector.rs` |
| Fuel metering | `crates/icn-ccl/src/fuel.rs` |
| NetworkActor | `icn-net/src/actor.rs` |
| Trust graph storage | `crates/icn-trust/src/trust_graph.rs` |
| Trust score computation | `crates/icn-trust/src/trust_score.rs` |
| TrustPolicyOracle | `crates/icn-trust/src/oracle.rs` |
| Trust cache | `crates/icn-trust/src/cache.rs` |
| ConstraintSet (kernel side) | `crates/icn-kernel-api/src/policy.rs` |
Touching `icnd/src/main.rs` requires workspace-wide verify.
"""
with tempfile.TemporaryDirectory() as td:
    root = fixture(Path(td))
    (root / ".claude/agents/a.md").write_text(ORIGINAL_AUDIT)
    rc, out = run(root, "--json")
    import json
    dead = json.loads(out)["dead"] if rc == 1 else []
    record("each of the nine dead references found in the prompts is detected",
           rc == 1 and len(dead) == 9, f"rc={rc} dead={len(dead)}")

# --- volatile claims --------------------------------------------------------------------------
case("a machine-specific /home/ubuntu root is rejected", "Run from /home/ubuntu/work.\n", 1, "machine-root")
case("an ssh@ example with the same user is exempt", "scp x ubuntu@host:/home/ubuntu/x\n", 0)
case("the retired projects/icn clone is rejected", "cd ~/projects/icn && ls\n", 1, "legacy-root")
case("...but may be named when the line says it is legacy", "The legacy ~/projects/icn clone is not truth.\n", 0)
case("a hardcoded crate count is rejected", "ICN has 38 crates.\n", 1, "hardcoded-count")
case("a hardcoded workspace-crate count with a hyphen is rejected", "the 39-crates workspace\n", 1, "hardcoded-count")
case("a hardcoded skill count is rejected", "We ship 28 skills.\n", 1, "hardcoded-count")
case("a small number in prose is not a count claim", "Use 3 crates at most.\n", 0)
case("a numbered sprint is rejected", "Current: Sprint 47.\n", 1, "sprint-number")
case("the word sprint with no number is fine", "Sprint cadence is owned by the sprint registry.\n", 0)
case("the volatile-ok marker allows a deliberate mention", "Historical: 38 crates <!-- volatile-ok -->\n", 0)
case("a volatile claim in a SKILL is rejected too", "ok\n", 1, "sprint-number", skill_text="Sprint 12 notes\n")

case("'folder' is not the legacy word 'older'", "Use the `projects/icn` folder.\n", 1, "legacy-root")
# --- usage ----------------------------------------------------------------------------------
with tempfile.TemporaryDirectory() as td:
    rc, out = run(Path(td))
    record("a directory that is not a repository root is a usage error (rc 2)", rc == 2, f"rc={rc}")

failed = [r for r in results if not r[1]]
print(f"\n{len(results) - len(failed)}/{len(results)} cases passed")
if not failed:
    print("check-prompt-path-refs enforcement verified: every rule rejects its own violation.")
sys.exit(1 if failed else 0)
