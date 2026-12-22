#!/usr/bin/env python3
"""The Test Coverage job must not be green when its test run failed.

The step that runs the tests had `continue-on-error`, so a panic in a test ended the run early and the job still
reported success. The job itself is observational and must stay non-blocking (docs/ci/GATE_RATCHET_PLAN.md).

It must also run the tests the way the Test job does: same runner image, one at a time. Otherwise it fails for
reasons the Test job does not have.

    python3 scripts/tests/test_ci_coverage_result.py
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

CI = Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"
FAIL: list[str] = []


def check(desc: str, ok: bool, detail: object = "") -> None:
    print(("  ok   " if ok else "  FAIL ") + desc + ("" if ok else f" :: {detail}"))
    if not ok:
        FAIL.append(desc)


def job(text: str, key: str) -> str:
    found = re.search(rf"^  {key}:\n((?:    .*\n|\n)+)", text, re.M)
    assert found, f"no job {key!r} in ci.yml"
    return found.group(1)


def problems(text: str) -> list[str]:
    """Why a failed coverage run would be hidden, or would block; empty when neither."""
    body, out = job(text, "coverage"), []
    head, _, steps = body.partition("    steps:\n")
    if "    continue-on-error: true\n" not in head:
        out.append("job-level continue-on-error is gone: coverage would fail the workflow")
    runs = [s for s in re.split(r"(?m)^      - ", steps) if re.search(r"^ +run: .*cargo llvm-cov", s, re.M)]
    if len(runs) != 1:
        out.append(f"expected one step that runs cargo llvm-cov, found {len(runs)}")
    for s in runs:
        if re.search(r"^ +continue-on-error:", s, re.M):
            out.append("the test step has continue-on-error: a failed run reports success")
        if re.search(r"\|\||;|\|(?!\|)|set \+e", re.search(r"^ +run: (.*)$", s, re.M).group(1)):
            out.append("the test command can hide its exit status")
        command = re.search(r"^ +run: (.*)$", s, re.M).group(1)
        if "--ignore-run-fail" in command:
            out.append("--ignore-run-fail exits 0 when a test failed")
        for flag in ("--workspace", "--no-fail-fast", "-- --test-threads=1"):
            if flag not in command:
                out.append(f"the test command lacks {flag}")
    image = [re.search(r"^    runs-on: (.*)$", job(text, k), re.M).group(1) for k in ("coverage", "test")]
    if image[0] != image[1]:
        out.append(f"coverage runs on {image[0]}, the Test job on {image[1]}")
    said = [s for s in re.split(r"(?m)^      - ", steps) if "steps.tests.outcome" in s]
    if len(said) != 1 or "        if: always()\n" not in said[0]:
        out.append("no step that always says whether the tests passed, failed or did not run")
    return out


def main() -> int:
    text = CI.read_text()
    check("a failed coverage run is reported, and does not block", problems(text) == [], problems(text))

    run = ("        run: cargo llvm-cov --workspace --no-fail-fast --lcov --output-path ./lcov.info"
           " -- --test-threads=1\n")
    old = job(text, "coverage")
    check("the coverage command is the one the controls below change", text.count(run) == 1)
    for name, bad in (
            ("step-level continue-on-error", text.replace(run, run + "        continue-on-error: true\n")),
            ("a phase-dependent continue-on-error", text.replace(
                run, run + "        continue-on-error: ${{ env.GATE_RATCHET_PHASE_COVERAGE != 'blocking' }}\n")),
            ("a swallowed exit status", text.replace(run, run.rstrip("\n") + " || true\n")),
            ("--ignore-run-fail", text.replace(run, run.replace("--no-fail-fast", "--no-fail-fast --ignore-run-fail"))),
            ("stopping at the first failure", text.replace(run, run.replace(" --no-fail-fast", ""))),
            ("parallel tests", text.replace(run, run.replace(" -- --test-threads=1", ""))),
            ("fewer packages", text.replace(run, run.replace("--workspace", "-p icn-core"))),
            ("another runner image", text.replace(old, old.replace("ubuntu-24.04", "ubuntu-latest"))),
            ("no word when setup fails", text.replace(old, old.replace("        if: always()\n", ""))),
            ("a blocking job", text.replace(job(text, "coverage"), job(text, "coverage").replace(
                "    continue-on-error: true\n", "", 1)))):
        check(f"control: {name} is rejected", bad != text and problems(bad) != [])

    print("\nall checks passed" if not FAIL else f"\nFAILED: {len(FAIL)}")
    return 1 if FAIL else 0


if __name__ == "__main__":
    sys.exit(main())
