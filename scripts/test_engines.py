"""Offline contracts for the engines that ship in the app."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import engines
from engines import gallery_dl


class BundleTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(engines, "BUNDLED", (gallery_dl,)))

    def test_only_declared_build_sources_are_distributed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            source = root / "engines"
            dest = root / "notices"
            (source / "gallery_dl").mkdir(parents=True)
            files = ["__init__.py", "gallery_dl/__init__.py", "gallery_dl/compatibility.py",
                     "gallery_dl/releases.py", "gallery_dl/requirements.txt"]
            for name in [*files, ".env", "gallery_dl/private.txt"]:
                (source / name).write_text(name)
            engines.copy_sources(source, dest)
            self.assertCountEqual([p.read_text() for p in dest.rglob("*") if p.is_file()], files)
            with patch.object(Path, "is_symlink", return_value=True), self.assertRaises(ValueError):
                engines.copy_sources(source, dest)

    def test_installed_checks_include_each_engine(self):
        resources = Path("resources")
        other = Mock(NAME="other")
        with patch.object(engines, "BUNDLED", (gallery_dl, other)), patch.object(gallery_dl, "verify") as first:
            engines.verify(resources)
            first.assert_called_once_with(resources)
            other.verify.assert_called_once_with(resources)

    def test_bundled_version_comes_from_the_lock(self):
        with patch("backends.check", return_value={"gallery-dl": {"version": "1.40.2"}}):
            self.assertEqual(engines.versions()["gallery-dl"], "1.40.2")
        self.assertNotIn("gallery-dl", gallery_dl.REQUIREMENTS.read_text())

    def test_installed_binary_must_match_the_pin_exactly(self):
        with patch("subprocess.check_output", return_value="0.0.0\n") as probe:
            with self.assertRaisesRegex(ValueError, "gallery-dl"):
                engines.verify(Path("resources"))
            probe.return_value = gallery_dl.version() + "\r\n"
            engines.verify(Path("resources"))


if __name__ == "__main__":
    unittest.main()
