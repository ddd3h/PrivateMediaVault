import base64
import importlib.util
from pathlib import Path
import plistlib
import tempfile
import unittest
import xml.etree.ElementTree as ET


spec = importlib.util.spec_from_file_location(
    "package_macos", Path(__file__).resolve().parents[1] / "package-macos.py"
)
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class UpdateMetadataTest(unittest.TestCase):
    def test_bundle_roundtrip_and_feed_share_version_and_origin(self):
        public_key = base64.b64encode(bytes(range(32))).decode()
        info = plistlib.loads(plistlib.dumps(package.bundle_info("0.2.1", public_key, "owner/repo")))
        self.assertEqual(info["SUPublicEDKey"], public_key)
        self.assertTrue(info["SURequireSignedFeed"])
        self.assertTrue(info["SUVerifyUpdateBeforeExtraction"])
        self.assertTrue(info["SUAutomaticallyUpdate"])
        self.assertTrue(info["SUEnableAutomaticChecks"])
        self.assertEqual(info["SUScheduledCheckInterval"], 3600)
        self.assertFalse(info["SUEnableSystemProfiling"])
        self.assertEqual(info["SUFeedURL"], "https://github.com/owner/repo/releases/latest/download/appcast.xml")
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "Private-Media-Vault-0.2.1-arm64.zip"
            archive.write_bytes(b"test archive data")
            feed = Path(directory) / "appcast.xml"
            signature = base64.b64encode(bytes(range(64))).decode()
            package.write_appcast(feed, "0.2.1", "owner/repo", archive, signature)
            item = ET.parse(feed).find("channel/item")
            self.assertEqual(item.find(f"{{{package.SPARKLE}}}version").text, info["CFBundleVersion"])
            self.assertEqual(item.find(f"{{{package.SPARKLE}}}minimumSystemVersion").text, info["LSMinimumSystemVersion"])
            enclosure = item.find("enclosure")
            self.assertEqual(enclosure.get("url"), "https://github.com/owner/repo/releases/download/v0.2.1/" + archive.name)
            self.assertEqual(int(enclosure.get("length")), archive.stat().st_size)
            self.assertEqual(enclosure.get(f"{{{package.SPARKLE}}}edSignature"), signature)

    def test_rejects_missing_invalid_or_wrong_size_public_key(self):
        for key in ("", "not base64", base64.b64encode(b"too short").decode()):
            with self.subTest(key=key), self.assertRaises(ValueError):
                package.bundle_info("0.2.1", key, "owner/repo")

    def test_rejects_unexpected_feed_origin(self):
        with self.assertRaises(ValueError):
            package.bundle_info("0.2.1", base64.b64encode(bytes(32)).decode(), "https://example.com/repo")

    def test_rejects_invalid_signature_before_creating_feed(self):
        with tempfile.TemporaryDirectory() as directory:
            feed = Path(directory) / "appcast.xml"
            with self.assertRaises(ValueError):
                package.write_appcast(feed, "0.2.1", "owner/repo", Path("missing.zip"), "invalid")
            self.assertFalse(feed.exists())


class LaunchCheckWiringTest(unittest.TestCase):
    def test_app_checks_for_updates_at_launch(self):
        root = Path(__file__).resolve().parents[2]
        app = (root / "crates/vault-app/src/app.rs").read_text(encoding="utf-8")
        bridge = (root / "crates/vault-app/src/updater_macos.m").read_text(encoding="utf-8")
        self.assertIn(".check_at_launch()", app)
        self.assertIn("pmv_updater_check_at_launch", bridge)
        self.assertIn("checkForUpdatesInBackground", bridge)


if __name__ == "__main__":
    unittest.main()
