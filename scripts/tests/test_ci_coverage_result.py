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
import subprocess
import sys
import tempfile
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
    every = [s for s in re.split(r"(?m)^      - ", steps)
             if re.search(r"^ +run: .*(cargo llvm-cov|ci-coverage-profiles)", s, re.M)
             and "cargo install" not in s]
    for s in every:
        if re.search(r"^ +continue-on-error:", s, re.M):
            out.append("a coverage step has continue-on-error: a failed run reports success")
        if re.search(r"\|\||;|\|(?!\|)|set \+e", re.search(r"^ +run: (.*)$", s, re.M).group(1)):
            out.append("a coverage command can hide its exit status")
    runs = [s for s in every if "cargo llvm-cov --" in s]
    if [bool(re.search(p, s)) for p, s in zip(("cargo llvm-cov --", "ci-coverage-profiles", "cargo llvm-cov report"),
                                              every)] != [True] * 3 or len(every) != 3:
        out.append("expected three steps in this order: run the tests, set aside unreadable profiles, write the report")
    for s in runs:
        command = re.search(r"^ +run: (.*)$", s, re.M).group(1)
        if "--ignore-run-fail" in command:
            out.append("--ignore-run-fail exits 0 when a test failed")
        for flag in ("--workspace", "--no-fail-fast", "--no-report", "-- --test-threads=1"):
            if flag not in command:
                out.append(f"the test command lacks {flag}")
    image = [re.search(r"^    runs-on: (.*)$", job(text, k), re.M).group(1) for k in ("coverage", "test")]
    if image[0] != image[1]:
        out.append(f"coverage runs on {image[0]}, the Test job on {image[1]}")
    said = [s for s in re.split(r"(?m)^      - ", steps) if "steps.tests.outcome" in s]
    if len(said) != 1 or "        if: always()\n" not in said[0] or "steps.report.outcome" not in said[0]:
        out.append("no step that always says whether the tests passed, and whether the report was written")
    if said and not all(f"steps.profiles.outputs.{k} " in said[0] for k in ("unreadable", "total")):
        out.append("a partial report is not called partial")
    if "hashFiles(" in re.sub(r"(?m)^ *#.*$", "", steps):
        out.append("a step depends on hashFiles(), which failed in this job after the report was written")
    return out


def summary(text: str, lcov: str | None = "LF:8\nLH:6\nend_of_record\nLF:2\nLH:1\n", **env: str) -> str:
    """What the last step prints for these outcomes and this report file: the step's own script, run."""
    script = re.search(r"Say what this run shows\n.*?        run: \|\n((?:          .*\n)+)", job(text, "coverage"), re.S).group(1)
    with tempfile.TemporaryDirectory() as td:
        (Path(td) / "icn").mkdir()
        if lcov is not None:
            (Path(td) / "icn/lcov.info").write_text(lcov)
        return subprocess.run(["bash", "-e", "-c", re.sub(r"(?m)^ {10}", "", script)], capture_output=True, text=True, cwd=td,
                              env={"PATH": "/usr/bin:/bin", "GITHUB_STEP_SUMMARY": "/dev/null", **env}).stdout


def main() -> int:
    text = CI.read_text()
    check("a failed coverage run is reported, and does not block", problems(text) == [], problems(text))

    s = summary(text, OUTCOME="success", REPORT="success", UNREADABLE="2", TOTAL="1105")
    check("a report without some profiles is called partial, with the numbers", "PASSED" in s and "PARTIAL: 2 of 1105" in s, s)
    s = summary(text, OUTCOME="success", REPORT="success", UNREADABLE="0", TOTAL="1105")
    check("a complete one is not, and the share of lines is over all files", "report written: 70.0% of 10 lines ran." in s and "PARTIAL" not in s, s)
    for name, lcov, words in (("an empty", "", "it names no lines"), ("a missing", None, "could not be counted")):
        s = summary(text, lcov, OUTCOME="success", REPORT="success", UNREADABLE="0", TOTAL="1105")
        check(f"{name} report file still gets a result, without a share", "PASSED" in s and words in s and "%" not in s, s)
    s = summary(text, OUTCOME="failure", REPORT="skipped", UNREADABLE="", TOTAL="")
    check("a failed test run has no report and says so", "FAILED" in s and "NOT WRITTEN" in s and "PARTIAL" not in s, s)

    run = "        run: cargo llvm-cov --workspace --no-fail-fast --no-report -- --test-threads=1\n"
    report = "        run: cargo llvm-cov report --lcov --output-path ./lcov.info\n"
    old = job(text, "coverage")
    check("the coverage command is the one the controls below change", text.count(run) == 1)
    for name, bad in (
            ("step-level continue-on-error", text.replace(run, run + "        continue-on-error: true\n")),
            ("a phase-dependent continue-on-error", text.replace(
                run, run + "        continue-on-error: ${{ env.GATE_RATCHET_PHASE_COVERAGE != 'blocking' }}\n")),
            ("a swallowed exit status", text.replace(run, run.rstrip("\n") + " || true\n")),
            ("a swallowed report failure", text.replace(report, report.rstrip("\n") + " || true\n")),
            ("a report step that cannot fail", text.replace(report, report + "        continue-on-error: true\n")),
            ("tests and report in one step", text.replace(run, run.replace("--no-report", "--lcov"))),
            ("no check of the profiles", re.sub(r"(?m)^        run: python3 \.\./scripts/ci-coverage-prof.*\n", "", text)),
            ("no word on the report", text.replace("          REPORT: ${{ steps.report.outcome }}\n", "")),
            ("no word on left-out profiles", text.replace("          UNREADABLE: ${{ steps.profiles.outputs.unreadable }}\n", "")),
            ("a condition with hashFiles()", text.replace("steps.report.outcome == 'success'", "hashFiles('./icn/lcov.info') != ''")),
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
