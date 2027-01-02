"""Run with python3 scripts/tests/live/test_economic_receipt_chain_demo.py -v.

Uses real, locally built PR binaries and fresh loopback gateways. Negative
controls change only the token request in private copies. Allow ~2 minutes.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
DEMO = ROOT / "scripts/local_economic_receipt_chain_demo.sh"
WRAPPER = ROOT / "scripts/local_receipt_chain_13of13_rehearsal.sh"
CHECKS = {
    "Governance receipt present",
    "Returned chain matches requested decision",
    "Decision hash integrity (recomputed)",
    "Allocation receipts present",
    "Allocation provenance linked",
    "Settlement intents present",
    "Intent provenance linked",
    "No orphaned intents",
    "Structural chain complete",
    "Execution counters consistent",
    "Execution complete",
    "Chain complete contract",
    "Journal entries present",
    "Journal provenance matches decision",
}


class ReceiptDemo(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "scripts").mkdir()
        self.demo = self.root / "scripts" / DEMO.name
        shutil.copyfile(DEMO, self.demo)
        # Use precisely one build for the wrapper, its child, and the controls.
        target = self.root / "icn/target/release"
        target.mkdir(parents=True)
        self.env = dict(os.environ, KEEP="0", NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        self.env.pop("ICN_TOKEN", None)
        for name in ("icnd", "icnctl"):
            binary = Path(os.environ.get(name.upper(), ROOT / "icn/target/release" / name))
            self.assertTrue(os.access(binary, os.X_OK), f"Missing executable {binary}")
            (target / name).symlink_to(binary.resolve())
            self.env[name.upper()] = str(binary.resolve())

    def run_script(self, script, *args):
        # Never print the daemon transcript or token-mint logs on failure.
        return subprocess.run(
            ["bash", str(script), *args], cwd=self.root, env=self.env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=150,
        )

    def check_denial(self, before, after, message):
        source = self.demo.read_text()
        self.assertEqual(source.count(before), 1, "Update the token fixture")
        self.demo.write_text(source.replace(before, after))
        result = self.run_script(self.demo)
        self.assertEqual(result.returncode, 1)
        self.assertIsNotNone(re.search(r"decision_hash = [0-9a-f]{64}", result.stdout))
        self.assertTrue(message in result.stdout, "Unexpected audit error")
        if "FATAL: audit verify did NOT report a complete chain" not in result.stdout:
            self.fail("Denied request did not fail at the audit boundary")
        if "RESULT: PASS" in result.stdout:
            self.fail("Denied request reported a pass")

    def test_matching_coop_without_read_is_forbidden(self):
        self.check_denial(",settlements:read", "", "Gateway returned error: 403")

    def test_foreign_coop_with_read_is_hidden(self):
        # icnctl maps HTTP 404 to this same message for absent and hidden chains.
        self.check_denial('--coop-id "$DOMAIN"', '--coop-id default',
                          "No receipt chain found for decision hash:")

    def test_auth_companion_rejects_anonymous_and_verifies_explicit_token(self):
        companion = self.demo.with_name("local_audit_verify_auth_demo.sh")
        shutil.copyfile(DEMO.with_name(companion.name), companion)
        result = self.run_script(companion)
        self.assertEqual(result.returncode, 0, "Authentication proof failed")
        for marker in ("no-token request is rejected with 401", "Receipt Chain Audit:",
                       "Result: VERIFIED ", "RESULT: PASS (audit-verify authentication only)"):
            if marker not in result.stdout:
                self.fail(f"Missing authentication proof: {marker}")

    def test_real_rehearsal_and_all_verifier_checks(self):
        # Keep evidence private and fresh, including on repeated runs.
        (self.root / "docs").symlink_to(ROOT / "docs", target_is_directory=True)
        wrapper = self.demo.with_name(WRAPPER.name)
        shutil.copyfile(WRAPPER, wrapper)
        result = self.run_script(wrapper, "--fresh", "--no-build")
        self.assertEqual(result.returncode, 0, "Live rehearsal or evidence validation failed")
        out = self.root / "demo/output/receipt-chain-13of13"
        audit = json.loads((out / "audit-verify.json").read_text())
        match = re.search(r"decision_hash = ([0-9a-f]{64})", result.stdout)
        self.assertIsNotNone(match)
        self.assertEqual(audit["decisionHash"], match.group(1))
        checks = audit["checks"]
        self.assertIs(audit["summary"]["verified"], True)
        self.assertEqual(audit["summary"]["passed"], len(checks))
        self.assertEqual(audit["summary"]["total"], len(checks))
        self.assertLessEqual(CHECKS, {c["name"] for c in checks})
        self.assertTrue(all(c["passed"] is True for c in checks))
        self.assertTrue((out / "rehearsal-evidence-export.json").is_file())


if __name__ == "__main__":
    unittest.main()
