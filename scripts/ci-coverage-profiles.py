#!/usr/bin/env python3
"""Set aside coverage profiles that llvm-profdata cannot read, before cargo-llvm-cov merges them all.

One damaged profile makes the whole merge fail, and some damage crashes llvm-profdata instead of giving an error
(https://github.com/llvm/llvm-project/issues/212150). Our tests kill child processes, and a process killed while it
writes its profile can leave a damaged one. This tries every profile alone, names each one that fails, and moves it to
a directory of its own, where the workflow keeps it.

Leaving a profile out makes coverage slightly too low, never too high. More than one in twenty is no longer slight.

In a workflow the counts are also given as the step outputs `unreadable` and `total`.

Exit codes: 0 the remaining profiles can be merged; 1 there are none, or too many were unreadable; 2 usage error.

    python3 scripts/ci-coverage-profiles.py <directory with *.profraw> <path of llvm-profdata> <directory for unreadable ones>
"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

LIMIT = 20   # at most one in LIMIT may be unreadable


def problem(profdata: str, profile: Path) -> str | None:
    """Why this profile cannot be merged, or None. An empty one is fine: the process ended before it wrote anything."""
    if profile.stat().st_size == 0:
        return None
    with tempfile.TemporaryDirectory() as td:
        p = subprocess.run([profdata, "merge", "-sparse", str(profile), "-o", str(Path(td) / "out")],
                           capture_output=True, text=True, errors="replace")
    if p.returncode < 0:
        return f"llvm-profdata was killed by signal {-p.returncode}"
    if p.returncode:
        return (p.stderr.strip().splitlines() or ["no message"])[-1][:200]
    return None


def main(argv: list[str]) -> int:
    if len(argv) != 3 or not Path(argv[0]).is_dir():
        print(__doc__, file=sys.stderr)
        return 2
    where, profdata, aside = Path(argv[0]), argv[1], Path(argv[2])
    profiles = sorted(where.glob("*.profraw"))
    if not profiles:
        print(f"no profiles in {where}: the tests wrote no coverage data")
        return 1
    with ThreadPoolExecutor(4) as pool:
        bad = [(f, why) for f, why in zip(profiles, pool.map(lambda f: problem(profdata, f), profiles)) if why]
    for f, why in bad:
        print(f"unreadable: {f.name} ({f.stat().st_size} bytes): {why}")
        aside.mkdir(parents=True, exist_ok=True)
        shutil.move(f, aside / f.name)
    print(f"{len(bad)} of {len(profiles)} coverage profiles were unreadable and are left out of the report")
    if out := os.environ.get("GITHUB_OUTPUT"):
        with open(out, "a") as f:
            f.write(f"unreadable={len(bad)}\ntotal={len(profiles)}\n")
    if len(bad) * LIMIT > len(profiles):
        print("that is too many for a report that means anything")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
