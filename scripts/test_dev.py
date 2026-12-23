"""Exercise local build reuse and rollback without starting a GUI or using the network."""

from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import dev
from engines import gallery_dl


class DesktopBuildTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.app = root / "desktop" / dev.APP.name
        self.binary = root / "binary"
        self.binary.write_bytes(b"first")
        self.binary.chmod(0o755)
        self.requirements = root / "requirements.txt"
        self.requirements.write_bytes(b"engine")
        self.enterContext(patch.object(dev, "APP", self.app))
        self.enterContext(patch.object(dev.engines, "BUNDLED", (gallery_dl,)))
        self.enterContext(patch.object(gallery_dl, "REQUIREMENTS", self.requirements))
        self.compile = self.enterContext(patch.object(dev.package, "build_binary", return_value=self.binary))
        self.freeze = self.enterContext(patch.object(dev, "build_engine", side_effect=self.make_engine))
        self.check = self.enterContext(patch.object(dev.engines, "verify"))
        self.enterContext(patch.object(dev.package, "sign_mac_app"))

    @staticmethod
    def make_engine(engine, resources, scratch):
        destination = resources / engine.DIRECTORY
        destination.mkdir(parents=True)
        (destination / engine.CLI.name).write_bytes(b"cli")
        (destination / engine.CLI.name).chmod(0o755)

    def test_reuse_and_replace_one_app(self):
        dev.build()
        with patch.object(dev, "publish") as publish:
            dev.build()
            publish.assert_not_called()
        self.assertEqual(self.compile.call_count, 2)
        self.binary.write_bytes(b"second")
        dev.build()
        self.assertEqual((self.app / dev.BINARY).read_bytes(), b"second")
        self.freeze.assert_called_once()
        self.requirements.write_bytes(b"new engine")
        dev.build()
        self.assertEqual(self.freeze.call_count, 2)
        self.assertEqual(list(self.app.parent.iterdir()), [self.app])

    def test_changing_locked_version_invalidates_bundled_engine(self):
        dev.build()
        with patch.object(gallery_dl, "version", return_value="9.0.0"):
            dev.build()
        self.assertEqual(self.freeze.call_count, 2)

    def test_changing_one_pin_reuses_the_other_engine(self):
        other = SimpleNamespace(NAME="other", version=lambda: "1.0.0", DIRECTORY=Path("other"), CLI=Path("other/tool.exe"),
                                REQUIREMENTS=self.requirements.with_name("other.txt"), __file__=__file__)
        other.REQUIREMENTS.write_bytes(b"other")
        with patch.object(dev.engines, "BUNDLED", (gallery_dl, other)):
            dev.build()
            self.freeze.reset_mock()
            self.requirements.write_bytes(b"new version")
            dev.build()
            self.freeze.assert_called_once()
            self.assertIs(self.freeze.call_args.args[0], gallery_dl)
            self.assertEqual((self.app / dev.RESOURCES / other.CLI).read_bytes(), b"cli")

    def test_failed_build_never_launches_the_previous_app(self):
        dev.build()
        self.compile.side_effect = subprocess.CalledProcessError(1, "cargo")
        with patch.object(sys, "argv", ["dev.py"]), patch.object(dev, "run") as run, \
                patch.object(dev.os, "startfile", create=True) as start:
            with self.assertRaises(subprocess.CalledProcessError):
                dev.main()
            run.assert_not_called()
            start.assert_not_called()
        self.assertEqual((self.app / dev.BINARY).read_bytes(), b"first")

    def test_failed_validation_and_failed_replacement_preserve_old_bundle(self):
        dev.build()
        self.binary.write_bytes(b"second")
        self.check.side_effect = subprocess.CalledProcessError(1, "gallery-dl")
        with self.assertRaises(subprocess.CalledProcessError):
            dev.build()
        self.assertEqual((self.app / dev.BINARY).read_bytes(), b"first")
        with self.assertRaises(FileNotFoundError):
            dev.publish(self.app.parent / "missing")
        self.assertEqual((self.app / dev.BINARY).read_bytes(), b"first")

    def test_unmanaged_output_is_preserved(self):
        self.app.mkdir(parents=True)
        note = self.app / "notes.txt"
        note.write_bytes(b"keep")
        with self.assertRaises(SystemExit):
            dev.build()
        self.assertEqual(note.read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main()
