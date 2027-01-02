#!/usr/bin/env python3
"""Tests for security_audit_result.py and for the wiring of the two workflows around it.

The rule they pin: an audit that was not carried out in full is never a pass, and never looks like one that found
something. From 2026-11-23 on the weekly audit was skipped every week and reported the same way as real findings.

Run: python3 .github/scripts/test_security_audit_result.py
"""
import contextlib
import importlib.util
import io
import json
import re
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("security_audit_result", HERE / "security_audit_result.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

WEEKLY = (HERE.parent / "workflows/security-audit.yml").read_text()
CI = (HERE.parent / "workflows/ci.yml").read_text()


def audit(found=0, dependencies=844, advisories=1691, **changes):
    """What `cargo audit --json` writes, cut down to the fields that are read."""
    return json.dumps({
        "database": {"advisory-count": advisories, "last-commit": None, "last-updated": None},
        "lockfile": {"dependency-count": dependencies},
        "vulnerabilities": {"found": found > 0, "count": found, "list": [{}] * found},
        "warnings": {"unmaintained": [{}, {}], "yanked": [{}]},
        **changes,
    })


def deny(advisories=0, bans=0, licenses=0, sources=0, drop=None):
    """What `cargo deny --format json check` writes: diagnostics, then one summary."""
    errors = {"advisories": advisories, "bans": bans, "licenses": licenses, "sources": sources}
    fields = {k: {"errors": n, "helps": 0, "notes": 0, "warnings": 2} for k, n in errors.items() if k != drop}
    return "\n".join([
        "    Updating crates.io index",
        json.dumps({"type": "diagnostic", "fields": {"severity": "warning", "code": "duplicate"}}),
        json.dumps({"type": "summary", "fields": fields}),
    ])


# Written by cargo-deny when it cannot fetch what it needs. Its exit code is 1, the same as for a finding.
DENY_DOWNLOAD_FAILED = json.dumps({"type": "log", "fields": {
    "level": "ERROR", "message": "`cargo metadata` exited with an error: error: failed to download"}})

OK = {"INSTALL_AUDIT": "success", "RUN_AUDIT": "success", "INSTALL_DENY": "success", "RUN_DENY": "success",
      "INSTALL_OUTDATED": "success", "RUN_OUTDATED": "success"}


class Verdict(unittest.TestCase):
    def run_with(self, audit_report=None, deny_report=None, **outcomes):
        """(exit code, state, headline, summary) for these reports and step outcomes."""
        with tempfile.TemporaryDirectory() as d:
            env = {**OK, **outcomes}
            for name, text, default in (("AUDIT_REPORT", audit_report, audit()), ("DENY_REPORT", deny_report, deny())):
                env[name] = f"{d}/{name}"
                text = default if text is None else text
                if text is not False:
                    Path(env[name]).write_text(text)
            env["GITHUB_OUTPUT"], env["GITHUB_STEP_SUMMARY"] = f"{d}/output", f"{d}/summary"
            with contextlib.redirect_stdout(io.StringIO()) as out:
                code = mod.main(env)
            self.log = out.getvalue()
            output = dict(line.split("=", 1) for line in Path(env["GITHUB_OUTPUT"]).read_text().splitlines())
            return code, output["state"], output["headline"], Path(env["GITHUB_STEP_SUMMARY"]).read_text()

    def assert_not_finished(self, state, result):
        code, got, headline, summary = result
        self.assertEqual((code, got), (1, state), headline)
        self.assertIn("This audit is incomplete", summary)

    def test_a_finished_audit_without_findings_passes(self):
        code, state, headline, summary = self.run_with()
        self.assertEqual((code, state), (0, "passed"))
        self.assertIn("844 dependencies checked", headline)
        self.assertNotIn("incomplete", summary)
        # Nobody read what cargo outdated listed, so nobody may say that it found nothing.
        self.assertIn("`cargo outdated` | no | ran to the end, not judged", summary)
        self.assertNotIn("::warning", self.log)

    def test_findings_of_either_tool(self):
        for reports, outcome in (({"audit_report": audit(20)}, "RUN_AUDIT"), ({"deny_report": deny(advisories=24)}, "RUN_DENY"),
                                 ({"deny_report": deny(licenses=1)}, "RUN_DENY")):
            code, state, headline, summary = self.run_with(**reports, **{outcome: "failure"})
            self.assertEqual((code, state), (1, "findings"), headline)
            self.assertNotIn("This audit is incomplete", summary)

    def test_findings_count_even_when_the_step_succeeded(self):
        self.assertEqual(self.run_with(audit_report=audit(1))[1], "findings")

    def test_a_tool_that_cannot_be_installed(self):
        for tool in ("AUDIT", "DENY"):
            self.assert_not_finished("install-failed", self.run_with(**{f"INSTALL_{tool}": "failure", f"RUN_{tool}": "skipped"}))

    def test_a_skipped_check(self):
        for tool in ("AUDIT", "DENY"):
            self.assert_not_finished("skipped", self.run_with(**{f"RUN_{tool}": "skipped"}))
            self.assert_not_finished("skipped", self.run_with(**{f"RUN_{tool}": ""}))
            self.assert_not_finished("skipped", self.run_with(**{f"INSTALL_{tool}": "skipped", f"RUN_{tool}": "skipped"}))

    def test_no_outcome_at_all_is_not_a_pass(self):
        self.assert_not_finished("skipped", self.run_with(**dict.fromkeys(OK, "")))

    def test_a_failed_download_is_not_a_finding(self):
        result = self.run_with(deny_report=DENY_DOWNLOAD_FAILED, RUN_DENY="failure")
        self.assert_not_finished("incomplete", result)
        self.assert_not_finished("incomplete", self.run_with(audit_report="", RUN_AUDIT="failure"))

    def test_an_unusable_report_is_never_a_pass(self):
        reports = {
            "no file": (False, False),
            "empty": ("", ""),
            "cut off": (audit()[:-20], deny()[:-20]),
            "another type": ("[]", "[]"),
            "nothing was compared": (audit(dependencies=0), deny(drop="advisories")),
            "no advisories": (audit(advisories=0), deny(drop="sources")),
            "count and list differ": (audit(vulnerabilities={"count": 0, "list": [{}]}), deny() + "\n" + deny()),
            "not a number": (audit(vulnerabilities={"count": None, "list": []}), deny(bans=True)),
        }
        for name, (a, d) in reports.items():
            with self.subTest(name, tool="cargo audit"):
                self.assert_not_finished("incomplete", self.run_with(audit_report=a))
            with self.subTest(name, tool="cargo deny"):
                self.assert_not_finished("incomplete", self.run_with(deny_report=d))

    def test_a_failure_without_a_finding_is_incomplete(self):
        for tool in ("AUDIT", "DENY"):
            self.assert_not_finished("incomplete", self.run_with(**{f"RUN_{tool}": "failure"}))
            self.assert_not_finished("incomplete", self.run_with(**{f"RUN_{tool}": "cancelled"}))

    def test_findings_do_not_hide_that_the_other_tool_did_not_run(self):
        result = self.run_with(audit_report=audit(20), RUN_AUDIT="failure", INSTALL_DENY="failure", RUN_DENY="skipped")
        self.assert_not_finished("install-failed", result)
        self.assertIn("20 vulnerabilities", result[2])

    def test_the_informational_check_never_decides(self):
        for outcomes in ({"INSTALL_OUTDATED": "failure", "RUN_OUTDATED": "skipped"}, {"RUN_OUTDATED": "failure"}):
            code, state, _, summary = self.run_with(**outcomes)
            self.assertEqual((code, state), (0, "passed"))
            self.assertIn("`cargo outdated` | no | did not run" if "INSTALL_OUTDATED" in outcomes else "`cargo outdated` | no | started", summary)
            self.assertIn("::warning", self.log)


class Wiring(unittest.TestCase):
    def steps(self, text):
        """{name: body} of every named step."""
        parts = re.split(r"^ {6}- name: (.+)$", text, flags=re.M)
        return dict(zip(parts[1::2], parts[2::2]))

    def test_every_tool_is_installed_on_its_own_and_cannot_stop_the_others(self):
        steps = self.steps(WEEKLY)
        for tool in ("audit", "deny", "outdated"):
            body = steps[f"Install cargo-{tool}"]
            self.assertEqual(body.count("cargo install"), 1)
            self.assertIn("continue-on-error: true", body)
        for name, tool in (("Run cargo-audit", "audit"), ("Run cargo-deny full check", "deny"),
                           ("Check for outdated dependencies", "outdated")):
            self.assertEqual(re.findall(r"if: (.+)", steps[name]), [f"steps.install_{tool}.outcome == 'success'"])
            self.assertIn("continue-on-error: true", steps[name])

    def test_both_workflows_install_the_same_fixed_versions(self):
        def versions(text):
            found = re.findall(r"cargo install (cargo-(?:audit|deny|outdated))(?: --version (\S+))? --locked", text)
            self.assertEqual(len(found), len(re.findall(r"cargo install cargo-(?:audit|deny|outdated)", text)))
            return dict(found)
        weekly, ci = versions(WEEKLY), versions(CI)
        self.assertEqual(set(weekly), {"cargo-audit", "cargo-deny", "cargo-outdated"})
        self.assertTrue(all(weekly.values()))
        self.assertEqual(ci, {tool: weekly[tool] for tool in ("cargo-audit", "cargo-deny")})

    def test_the_verdict_reads_the_steps_it_names_and_always_runs(self):
        gate = self.steps(WEEKLY)["Security gate result"]
        self.assertIn("if: always()", gate)
        self.assertNotIn("continue-on-error", gate)
        for variable, step in (("INSTALL_AUDIT", "install_audit"), ("RUN_AUDIT", "audit"), ("INSTALL_DENY", "install_deny"),
                               ("RUN_DENY", "deny"), ("INSTALL_OUTDATED", "install_outdated"), ("RUN_OUTDATED", "outdated")):
            self.assertIn(f"{variable}: ${{{{ steps.{step}.outcome }}}}", gate)
            self.assertIn(f"id: {step}\n", WEEKLY)

    def test_the_report_does_not_depend_on_the_audit_job_reaching_its_end(self):
        job = WEEKLY[WEEKLY.index("  report:\n    name"):]
        self.assertIn("if: always() && needs.security-audit.result != 'success'", job)
        self.assertNotIn("issues: write", WEEKLY[:WEEKLY.index(job)])


if __name__ == "__main__":
    unittest.main()
