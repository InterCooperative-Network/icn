#!/usr/bin/env python3
"""Say what the weekly Security Audit established, and never call an unfinished audit a pass.

An exit code cannot tell "found a vulnerability" from "could not download the advisory database": cargo-audit and
cargo-deny return 1 for both. So a tool counts as finished only when its own machine-readable report is complete.

Reads the step outcomes from the environment (INSTALL_AUDIT, RUN_AUDIT, INSTALL_DENY, RUN_DENY, INSTALL_OUTDATED,
RUN_OUTDATED) and the reports named by AUDIT_REPORT (`cargo audit --json`) and DENY_REPORT (`cargo deny --format json
check`). Exits 0 only for `passed`. The state `infrastructure-failure` is not set here: it is what the reporting job
concludes when this program never got to speak (security_audit_issue.js).

Tested by test_security_audit_result.py.
"""
import json
import os
import sys

PASSED = "passed"
FINDINGS = "findings"
INCOMPLETE = "incomplete"
SKIPPED = "skipped"
INSTALL_FAILED = "install-failed"
LISTED = "listed"  # only for the informational check, whose output this program does not judge

# Worst first. Everything before FINDINGS means that the audit was not carried out in full.
ORDER = [INSTALL_FAILED, SKIPPED, INCOMPLETE, FINDINGS, PASSED]
MEANING = {
    PASSED: "ran to the end, no findings",
    LISTED: "ran to the end, not judged",
    FINDINGS: "ran to the end, with findings",
    INCOMPLETE: "started, but did not finish",
    SKIPPED: "did not run",
    INSTALL_FAILED: "did not run: it could not be installed",
}
DENY_CHECKS = ("advisories", "bans", "licenses", "sources")


class Unusable(Exception):
    """The report does not show a finished check."""


def count(value, what):
    if not isinstance(value, int) or isinstance(value, bool) or value < 0:
        raise Unusable(f"no usable number for {what}")
    return value


def read_audit(text):
    """(findings, detail) of a finished `cargo audit --json`."""
    try:
        report = json.loads(text)
        found, lock, database = report["vulnerabilities"], report["lockfile"], report["database"]
        findings = count(found["count"], "vulnerabilities")
        listed = len(found["list"])
        dependencies = count(lock["dependency-count"], "dependencies")
        advisories = count(database["advisory-count"], "advisories")
        notices = sum(len(v) for v in report["warnings"].values())
    except (ValueError, KeyError, TypeError, AttributeError) as e:
        raise Unusable(f"no complete report ({type(e).__name__})") from e
    if listed != findings:
        raise Unusable(f"the report counts {findings} vulnerabilities but lists {listed}")
    if not dependencies or not advisories:
        raise Unusable(f"{dependencies} dependencies compared with {advisories} advisories")
    return findings, f"{findings} vulnerabilities, {notices} notices, {dependencies} dependencies checked"


def read_deny(text):
    """(findings, detail) of a finished `cargo deny --format json check`: one JSON object per line, the summary last."""
    summaries = []
    for line in text.splitlines():
        try:
            entry = json.loads(line)
        except ValueError:
            continue  # cargo's own progress lines
        if isinstance(entry, dict) and entry.get("type") == "summary":
            summaries.append(entry.get("fields"))
    if len(summaries) != 1:
        raise Unusable(f"{len(summaries)} summaries in the report instead of one")
    errors = {}
    for check in DENY_CHECKS:
        try:
            errors[check] = count(summaries[0][check]["errors"], check)
        except (KeyError, TypeError) as e:
            raise Unusable(f"the check of {check} is missing from the summary") from e
    return sum(errors.values()), ", ".join(f"{check} {n}" for check, n in errors.items()) + " errors"


def judge(installed, ran, read, report_path):
    """(state, detail) of one tool."""
    if installed == "failure":
        return INSTALL_FAILED, "see the log of its install step"
    if installed != "success":
        return SKIPPED, f"its installation ended as {installed or 'not reached'}"
    if ran in ("skipped", ""):
        return SKIPPED, "the step was not reached"
    if ran not in ("success", "failure"):
        return INCOMPLETE, f"the step ended as {ran}"
    if read is None:
        # Its output is for people to read, so finishing says nothing about what it found.
        return (LISTED, "the list is in the log") if ran == "success" else (INCOMPLETE, "the step failed")
    try:
        with open(report_path, encoding="utf-8", errors="replace") as f:
            findings, detail = read(f.read())
    except OSError:
        return INCOMPLETE, "it left no report"
    except Unusable as e:
        return INCOMPLETE, str(e)
    if findings:
        return FINDINGS, detail
    if ran == "failure":
        return INCOMPLETE, f"it failed without naming a finding ({detail})"
    return PASSED, detail


def overall(required):
    return min((state for state, _ in required.values()), key=ORDER.index)


def main(env=os.environ):
    get = lambda name: env.get(name, "")
    required = {
        "cargo audit": judge(get("INSTALL_AUDIT"), get("RUN_AUDIT"), read_audit, get("AUDIT_REPORT")),
        "cargo deny": judge(get("INSTALL_DENY"), get("RUN_DENY"), read_deny, get("DENY_REPORT")),
    }
    informational = {"cargo outdated": judge(get("INSTALL_OUTDATED"), get("RUN_OUTDATED"), None, None)}

    state = overall(required)
    describe = lambda name, s, detail: f"{name} {MEANING[s]}" + (f" ({detail})" if detail else "")
    headline = "; ".join(describe(name, *result) for name, result in required.items())
    table = ["| Check | Decides the result | What happened | Detail |", "|---|---|---|---|"]
    for group, decides in ((required, "yes"), (informational, "no")):
        for name, (s, detail) in group.items():
            table.append(f"| `{name}` | {decides} | {MEANING[s]} | {detail} |")
    summary = f"## Security audit: {state}\n\n" + "\n".join(table) + "\n"
    if ORDER.index(state) < ORDER.index(FINDINGS):
        summary += "\n**This audit is incomplete. It is no statement that the dependencies are safe.**\n"

    print(summary)
    for name, (s, detail) in informational.items():
        if s != LISTED:
            print(f"::warning title=Informational check::{describe(name, s, detail)}")
    for path, text in ((get("GITHUB_STEP_SUMMARY"), summary), (get("GITHUB_OUTPUT"), f"state={state}\nheadline={headline}\n")):
        if path:
            with open(path, "a", encoding="utf-8") as f:
                f.write(text)
    if state != PASSED:
        print(f"::error title=Security audit {state}::{headline}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
