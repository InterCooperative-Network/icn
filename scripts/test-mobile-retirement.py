"""Exercise the retired launcher without installing any app dependencies."""
from pathlib import Path
import json
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]
GUIDE = ROOT / "docs/mobile/EXAMPLE_RETIREMENT.md"
APPS = ("examples/mobile-app", "sdk/react-native/examples/CoopWallet")


class MobileRetirement(unittest.TestCase):
    def test_launcher_stops_before_install(self):
        launcher = ROOT / "scripts/start-mobile-app.sh"
        for args in ([], ["--help"], ["--android"]):
            with self.subTest(args=args):
                result = subprocess.run(
                    ["/bin/bash", str(launcher), *args],
                    cwd=ROOT / "docs", env={"PATH": "/nonexistent"},
                    capture_output=True, text=True, timeout=3, check=False,
                )
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("docs/mobile/EXAMPLE_RETIREMENT.md", result.stderr)
                self.assertIn("Member Shell", result.stderr)
                self.assertEqual(result.stdout, "")
                self.assertNotIn("command not found", result.stderr)

    def test_retained_sources_and_notices(self):
        for app in APPS:
            with self.subTest(app=app):
                folder = ROOT / app
                self.assertIn("Retired in place", (folder / "README.md").read_text()[:320])
                for name in ("App.tsx", "package.json", "package-lock.json"):
                    self.assertTrue((folder / name).is_file(), name)
                self.assertIn(app, GUIDE.read_text())

    def test_archival_steps_are_collapsed(self):
        pages = [ROOT / app / "README.md" for app in APPS]
        pages.extend(ROOT / "docs/testing" / guide for guide in
                     ("QUICK_MOBILE_TEST.md", "MOBILE_APP_TESTING_GUIDE.md"))
        pages.append(ROOT / "docs/deployment/DEPLOYMENT_GUIDE.md")
        for path in pages:
            with self.subTest(page=path):
                text = path.read_text()
                before, marker, rest = text.partition("<details>")
                self.assertIn("Retired in place", before)
                self.assertTrue(marker)
                historical, end, _ = rest.partition("</details>")
                self.assertTrue(end)
                self.assertRegex(historical, r"(?i)<summary>[^<]*retired")
                self.assertRegex(historical, r"npm (install|start)|start-mobile-app[.]sh")

    def test_sdk_still_has_its_own_build_and_tests(self):
        sdk = ROOT / "sdk/react-native"
        scripts = json.loads((sdk / "package.json").read_text())["scripts"]
        self.assertTrue(scripts.get("test") and scripts.get("build"))
        for test in ("qr", "client", "queue-manager"):
            self.assertTrue((sdk / "src" / (test + ".test.ts")).is_file())
        self.assertTrue((ROOT / "web/member-shell/README.md").is_file())


if __name__ == "__main__":
    unittest.main()
