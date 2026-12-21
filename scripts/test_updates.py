import base64
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

import appcast
import engines
import update_sdk as sdk


class ReleaseTests(unittest.TestCase):
    def test_manual_and_native_metadata(self):
        self.assertNotIn("SUFeedURL", sdk.mac_info(None))
        native = sdk.mac_info("fixture")
        self.assertEqual(native["CFBundleVersion"], sdk.VERSION)
        self.assertTrue(native["SURequireSignedFeed"])
        self.assertFalse(native["SUAllowsAutomaticUpdates"])
        self.assertFalse(native["SUEnableAutomaticChecks"])

    def test_invalid_key_or_unstable_tag_blocks_packaging(self):
        with patch.dict(os.environ, GILGAMESH_UPDATE_PUBLIC_KEY=""):
            with self.assertRaises(ValueError):
                sdk.public_key()
        with self.assertRaises(ValueError):
            appcast.validate_tag("v0.0.0-beta")
        appcast.validate_tag("v" + sdk.VERSION)

    def test_rejects_relabelled_builds_and_replaced_artifacts(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for name in (sdk.DMG, sdk.SETUP, sdk.PORTABLE):
                (folder / name).write_bytes(b"package")
            for mac in (True, False):
                sdk.write_manifest(folder, "fixture", mac)
            appcast.validate_builds(folder, "fixture")
            with patch.object(engines, "versions", return_value={"gallery-dl": "0.0.1"}):
                with self.assertRaises(ValueError):
                    appcast.validate_builds(folder, "fixture")
            with self.assertRaises(ValueError):
                appcast.validate_builds(folder, "other public key")
            with patch.object(sdk, "VERSION", "0.0.9"):
                with self.assertRaises(ValueError):
                    appcast.validate_builds(folder, "fixture")
            (folder / sdk.SETUP).write_bytes(b"older release using the same filename")
            with self.assertRaises(ValueError):
                appcast.validate_builds(folder, "fixture")

    def test_platform_feed_references_only_its_pinned_asset(self):
        with tempfile.TemporaryDirectory() as folder:
            for mac, name in [(True, sdk.DMG), (False, sdk.SETUP)]:
                file = Path(folder) / name
                file.write_bytes(b"fixture")
                item = appcast.feed(file, "signature", mac).find("channel/item")
                asset = item.find("enclosure")
                self.assertEqual(asset.get("length"), "7")
                self.assertEqual(asset.get("{%s}edSignature" % appcast.NS), "signature")
                self.assertEqual(asset.get("url"), f"{sdk.RELEASES}/download/v{sdk.VERSION}/{name}")
                self.assertEqual(item.findtext("{%s}version" % appcast.NS), sdk.VERSION)

    @unittest.skipUnless(sys.platform == "darwin" and os.getenv("SPARKLE_SIGN_TOOL"), "requires Sparkle")
    def test_signing_rejects_tampered_payload(self):
        key = base64.b64encode(os.urandom(32))
        tool = Path(os.environ["SPARKLE_SIGN_TOOL"])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / sdk.SETUP
            path.write_bytes(b"test")
            sig = appcast.run_tool(tool, key, "-p", path)
            appcast.run_tool(tool, key, "--verify", path, sig)
            path.write_bytes(b"modified")
            with self.assertRaises(subprocess.CalledProcessError):
                appcast.run_tool(tool, key, "--verify", path, sig)


if __name__ == "__main__":
    unittest.main()
