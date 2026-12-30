"""Synthetic checks for the operator-facing consent report."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).resolve().parents[1] / "check-provider-consent.py"


class ConsentReport(unittest.TestCase):
    def check_report(self, source, status, phrase):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "icn.toml"
            if source is not None:
                path.write_text(source, encoding="utf-8")
            result = subprocess.run(
                [sys.executable, str(CHECK), str(path)], capture_output=True, text=True
            )
            self.assertEqual(result.returncode, status)
            output = result.stdout + result.stderr
            self.assertIn(phrase, output)
            self.assertIn("Running state unknown", output)
            self.assertNotIn("PRIVATE", output)
            if status:
                self.assertEqual(result.stdout, "")
            if source is not None:
                self.assertEqual(path.read_text(encoding="utf-8"), source)
            else:
                self.assertFalse(path.exists())
            return output

    def test_consent_and_withdrawal(self):
        for source in ["[compute]\naccept_tasks=true # PRIVATE", "compute.accept_tasks=true"]:
            output = self.check_report(source, 0, "File setting ON")
            self.assertIn("restart icnd", output)
            self.assertIn("false", output)

    def test_absent_unrelated_and_disabled(self):
        for source in ["", "[other]\naccept_tasks=true", "[compute]\naccept_tasks=false"]:
            self.check_report(source, 0, "File setting OFF")

    def test_missing_and_invalid_are_unknown(self):
        for source in [None, "[PRIVATE", "compute=1", 'compute.accept_tasks="PRIVATE"',
                       "compute.accept_tasks=1", "compute.accept_tasks=0"]:
            self.check_report(source, 2, "Unknown")


if __name__ == "__main__":
    unittest.main()
