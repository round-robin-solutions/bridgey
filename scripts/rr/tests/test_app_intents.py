"""Tests for macos/check-app-intents.py. Run: python3 -m unittest discover -s scripts/rr/tests"""

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location("check_app_intents", ROOT / "macos/check-app-intents.py")
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)


class AppIntentsTests(unittest.TestCase):
    """The bug: 1.1.0 shipped without its Shortcuts actions, and the build only printed a warning."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.app = Path(folder.name) / "App.app"
        self.sources = Path(folder.name) / "Sources"
        self.sources.mkdir()
        (self.sources / "A.swift").write_text("struct Ring: AppIntent {\n}\nstruct Phone: AppEntity {}\n", encoding="utf-8")

    def metadata(self, *actions):
        folder = self.app / "Contents/Resources/Metadata.appintents"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "extract.actionsdata").write_text(json.dumps({"actions": {name: {} for name in actions}}), encoding="utf-8")

    def test_missing_metadata_or_a_missing_action_fails(self):
        with self.assertRaises(SystemExit):
            check.main(self.app, self.sources)
        self.metadata("Other")
        with self.assertRaisesRegex(SystemExit, "Ring"):
            check.main(self.app, self.sources)
        self.metadata("Ring")
        check.main(self.app, self.sources)

    def test_the_mac_apps_own_actions_are_found(self):
        self.assertIn("SendFilesIntent", check.declared(ROOT / "macos/Sources/BridgeyMac"))


if __name__ == "__main__":
    unittest.main()
