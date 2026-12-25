"""Replay the real Bash helper with isolated run roots and no desktop access."""

import argparse
import subprocess
import tempfile
import unittest
from pathlib import Path

from run import BASE, HELPER, HERE, source

BEFORE_BASH_FIX = "5564d5ec5a526001f0b977e28e6d5578f5dd846e"


class Desktop(unittest.TestCase):
    revision = None

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name in ("dirname", "mkdir", "touch", "ln", "mktemp", "rm", "date", "ls"):
            for parent in (Path("/bin"), Path("/usr/bin")):
                if (parent / name).exists():
                    (self.bin / name).symlink_to(parent / name)
                    break
        self.script = self.root / HELPER
        self.script.parent.mkdir(parents=True)
        (self.root / "build/Onda.app").mkdir(parents=True)
        cli = self.root / "target/debug/onda-cli"
        cli.parent.mkdir(parents=True)
        cli.write_text("#!/bin/bash\nexit 0\n")
        cli.chmod(0o700)
        self.evidence = self.root / "onda-verify-evidence/greendale"

    def run_helper(self, command, *args, desktop="ready"):
        code = source(HELPER, self.revision)
        entry = 'main "$@"'
        self.assertTrue(code.rstrip().endswith(entry))
        self.assertEqual(code.count('"/tmp/onda-verify-'), 3)
        code = code.replace('"/tmp/onda-verify-', '"${PWD}/onda-verify-')
        code = code.rstrip()[:-len(entry)] + (HERE / "desktop.sh").read_text()
        self.script.write_text(code + '\nmain "$@"\n')
        result = subprocess.run(
            ["/bin/bash", self.script, command, "greendale", *args],
            env={"PATH": str(self.bin), "DESKTOP": desktop, "HOME": str(self.root)},
            cwd=self.root, text=True, capture_output=True, timeout=5,
        )
        print(f"{self._testMethodName}: {result.returncode} "
              f"{result.stderr.strip() or result.stdout.strip()}", flush=True)
        return result

    def test_empty_settings(self):
        result = self.run_helper("launch", "--model", "system-speech")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("opened", result.stdout)

    def test_fresh_no_model(self):
        result = self.run_helper("launch", "--fresh")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("opened", result.stdout)

    def test_missing_model(self):
        result = self.run_helper("launch", "--setting", "soundFeedbackEnabled=false")
        self.assertEqual(result.returncode, 1)
        self.assertIn("parakeet-tdt-v2", result.stderr)
        self.assertIn("--model system-speech", result.stderr)
        self.assertFalse((self.root / "built").exists())
        self.assertFalse((self.root / "onda-verify-runs").exists())
        self.assertFalse(self.evidence.exists())

    def test_menu_at_startup(self):
        result = self.run_helper("menu", "press", "Open Onda", desktop="starting")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root / "dispatched").read_text(), "menu 42 press Open Onda\n")

    def test_missing_status_item(self):
        result = self.run_helper("menu", "list", desktop="missing")
        self.assertEqual(result.returncode, 1)
        self.assertIn("no status item", result.stderr)
        self.assertIn("doctor", result.stderr)
        self.assertFalse((self.root / "dispatched").exists())

    def test_permission_denied(self):
        result = self.run_helper("menu", "list", desktop="denied")
        self.assertEqual(result.returncode, 1)
        self.assertIn("needs Accessibility", result.stderr)
        self.assertEqual(len((self.root / "calls").read_text().splitlines()), 1)

    def test_repeat_capture(self):
        self.evidence.mkdir(parents=True)
        previous = self.evidence / "general.png"
        previous.write_text("first take")
        result = self.run_helper("screenshot", "general")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(previous.read_text(), "first take")
        new = Path(result.stdout.strip())
        self.assertEqual(new.parent.resolve(), self.evidence.resolve())
        self.assertEqual(new.read_text(), "new take")
        self.assertEqual(len(list(self.evidence.iterdir())), 2)

    def test_failed_capture(self):
        self.evidence.mkdir(parents=True)
        result = self.run_helper("screenshot", "general", desktop="failed")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(self.evidence.iterdir()), [])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    versions = parser.add_mutually_exclusive_group()
    versions.add_argument("--baseline", action="store_true")
    versions.add_argument("--historical", action="store_true")
    args = parser.parse_args()
    if args.historical:
        Desktop.revision = BEFORE_BASH_FIX
        if subprocess.check_output(["/bin/bash", "-c", "echo ${BASH_VERSION}"]).startswith(b"3.2"):
            unittest.main(argv=["replay", "Desktop.test_empty_settings"])
        else:
            parser.error("historical replay requires macOS /bin/bash 3.2")
    Desktop.revision = BASE if args.baseline else None
    unittest.main(argv=["replay"])
