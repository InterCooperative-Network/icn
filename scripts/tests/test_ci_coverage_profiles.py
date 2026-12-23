#!/usr/bin/env python3
"""Tests for scripts/ci-coverage-profiles.py, with a stand-in for llvm-profdata that crashes on some files.

    python3 scripts/tests/test_ci_coverage_profiles.py
"""
from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "ci-coverage-profiles.py"
STUB = """#!/bin/sh
# merge -sparse FILE -o OUT
case "$(cat "$3")" in
  good) exit 0 ;;
  crash) kill -ILL $$ ;;
  *) echo "error: $3: malformed instrumentation profile data" >&2; exit 1 ;;
esac
"""
FAIL: list[str] = []
OUT: list[str] = []      # what the last run gave as step outputs


def run(files: dict[str, str], closed: tuple[str, ...] = ()) -> tuple[int, str, set[str], set[str]]:
    with tempfile.TemporaryDirectory() as td:
        d = Path(td) / "cov"
        d.mkdir()
        for name, text in files.items():
            (d / name).write_text(text)
            if name in closed:
                (d / name).chmod(0)
        stub = Path(td) / "llvm-profdata"
        stub.write_text(STUB)
        stub.chmod(0o755)
        p = subprocess.run([sys.executable, "-I", str(SCRIPT), str(d), str(stub), str(Path(td) / "aside")], capture_output=True, text=True,
                           env={"PATH": "/usr/bin:/bin", "GITHUB_OUTPUT": str(Path(td) / "outputs")})
        OUT[:] = (Path(td) / "outputs").read_text().split() if (Path(td) / "outputs").exists() else []
        return (p.returncode, p.stdout + p.stderr, {f.name for f in d.glob("*.profraw")},
                {f.name for f in Path(td).glob("aside/*")})


def check(desc: str, ok: bool, detail: object = "") -> None:
    print(("  ok   " if ok else "  FAIL ") + desc + ("" if ok else f" :: {detail}"))
    if not ok:
        FAIL.append(desc)


good = {f"g{i}.profraw": "good" for i in range(40)}
r = run(good)
check("readable profiles are all kept", r[0] == 0 and r[2] == set(good) and not r[3] and "0 of 40" in r[1], r)
r = run({**good, "c.profraw": "crash", "m.profraw": "damaged"})
check("one that crashes the tool and one that is malformed are set aside, not deleted",
      r[0] == 0 and r[2] == set(good) and r[3] == {"c.profraw", "m.profraw"}, r)
check("each is named with its reason, and the total is given",
      "c.profraw (5 bytes): llvm-profdata was killed by signal 4" in r[1] and "malformed" in r[1] and "2 of 42" in r[1], r)
check("the counts are step outputs too", OUT == ["unreadable=2", "total=42"], OUT)
r = run({**good, "z.profraw": "good"}, closed=("z.profraw",))
check("a profile written under `umask 0777` is made readable and kept, not left out",
      r[0] == 0 and "z.profraw" in r[2] and not r[3] and "made readable: z.profraw" in r[1] and OUT == ["unreadable=0", "total=41"], (r, OUT))
r = run({**good, "z.profraw": "crash"}, closed=("z.profraw",))
check("one that is damaged as well is still set aside, and can be read there", r[0] == 0 and r[3] == {"z.profraw"} and "made readable" in r[1], r)
r = run({**good, "e.profraw": ""})
check("an empty profile is not a damaged one", r[0] == 0 and "e.profraw" in r[2], r)
r = run({**good, **{f"b{i}.profraw": "damaged" for i in range(3)}})
check("too many unreadable profiles fail the step", r[0] == 1 and "too many" in r[1] and OUT == ["unreadable=3", "total=43"], (r, OUT))
r = run({})
check("no profiles at all fails the step", r[0] == 1 and "no coverage data" in r[1], r)
check("a missing directory is a usage error",
      subprocess.run([sys.executable, "-I", str(SCRIPT), "/nonexistent", "x", "y"], capture_output=True).returncode == 2)

print("\nall checks passed" if not FAIL else f"\nFAILED: {len(FAIL)}")
sys.exit(1 if FAIL else 0)
