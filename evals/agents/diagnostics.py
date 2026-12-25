"""Reproduce original command errors on synthetic files. No model or desktop."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from run import ROOT


class Diagnostics(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        (self.folder / "shots").mkdir()
        (self.folder / "README.md").write_text("verify Greendale\n")

    def check_error(self, command, expected):
        if not shutil.which(command[0]):
            self.skipTest(f"missing {command[0]}")
        result = subprocess.run(command, cwd=self.folder, capture_output=True,
                                text=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(expected, result.stderr)

    def test_glob(self):
        self.check_error(["zsh", "-f", "-c", "ls shots/*.png"], "no matches found")

    def test_optional_file(self):
        self.check_error(["rg", "verif", "README.md", "AGENTS.md"],
                         "AGENTS.md: No such file or directory")

    def test_ls_alias(self):
        (self.folder / "metadata.json").write_text("{}")
        self.check_error(["eza", "-t", "metadata.json"], "for '--time <FIELD>'")

    def test_filters(self):
        self.check_error(["cargo", "test", "--offline", "-p", "onda-domain",
                          "privacy_naming", "setup::tests::onb_6_settings_guide_per_fix"],
                         "unexpected argument 'setup::tests::onb_6_settings_guide_per_fix'")

    def test_setting(self):
        self.check_error([ROOT / "target/debug/onda-cli", "--data-dir", self.folder,
                          "settings", "get", "language"], "unsupported key language")


if __name__ == "__main__":
    unittest.main(verbosity=2)
