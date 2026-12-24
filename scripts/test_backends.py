"""Offline contract for release pins and generated lock data."""
from pathlib import Path
import tempfile
import tomllib
import unittest

import backends


class BackendLockTests(unittest.TestCase):
    def test_committed_lock_is_complete_and_current(self):
        lock = backends.check()
        self.assertEqual(set(lock["magika"]["artifacts"]), set(backends.TARGETS))
        self.assertEqual(lock["gallery-dl"]["version"], backends.manifest()["gallery-dl"]["version"])

    def test_drift_fails_without_resolving_a_new_version(self):
        original = backends.LOCK.read_text()
        with tempfile.TemporaryDirectory() as folder:
            lock = Path(folder) / "Backends.lock"
            parsed = tomllib.loads(original)
            asset = next(iter(parsed["magika"]["artifacts"].values()))
            for old, new in [(parsed["gallery-dl"]["version"], "0.0.0"),
                             (f'size = {asset["size"]}', 'size = 0'),
                             (f'binary_size = {asset["binary_size"]}', 'binary_size = true'),
                             (f'size = {asset["size"]}\n', ''),
                             (asset["sha256"], "abc"), (asset["binary_sha256"], ""),
                             (asset["url"], "https://invalid.example/magika")]:
                with self.subTest(field=new), self.assertRaises(ValueError):
                    lock.write_text(original.replace(old, new))
                    backends.check(lock)

    def test_floating_versions_and_untrusted_sources_are_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "Backends.toml"
            original = backends.MANIFEST.read_text()
            for old, new in [(backends.manifest()["magika"]["version"], "latest"),
                             ("google/magika", "unknown/magika"), ("on-demand", "bundled")]:
                with self.subTest(field=new), self.assertRaises(ValueError):
                    path.write_text(original.replace(old, new))
                    backends.manifest(path)
