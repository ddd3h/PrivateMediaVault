import importlib.util
import io
import os
from pathlib import Path
import tarfile
import tempfile
import unittest


spec = importlib.util.spec_from_file_location(
    "package_libvlc", Path(__file__).resolve().parents[1] / "package-libvlc.py"
)
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)

ROOT = Path(__file__).resolve().parents[2]
RELEASE_URL = "https://github.com/ddd3h/PrivateMediaVault/releases/download/libvlc-3.0.24/libvlc-3.0.24-arm64.tar.gz"


def make_fake_app(base, with_core=True):
    macos = Path(base) / "VLC.app/Contents/MacOS"
    (macos / "lib").mkdir(parents=True)
    (macos / "plugins").mkdir(parents=True)
    (macos / "lib/libvlc.dylib").write_bytes(b"libvlc")
    if with_core:
        (macos / "lib/libvlccore.dylib").write_bytes(b"libvlccore")
    (macos / "lib/libvlc.5.dylib").symlink_to("libvlc.dylib")
    (macos / "plugins/libfoo_plugin.dylib").write_bytes(b"plugin")
    return Path(base) / "VLC.app"


def make_source_tar(path, members):
    with tarfile.open(path, "w:xz") as tar:
        for name, data in members.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))


class ReleaseInfoTest(unittest.TestCase):
    def test_known_version_has_sha256_values(self):
        info = package.release_info("3.0.24")
        for key in ("dmg_sha256", "source_sha256"):
            self.assertEqual(len(info[key]), 64)
            int(info[key], 16)

    def test_unknown_version_is_rejected(self):
        with self.assertRaises(ValueError):
            package.release_info("9.9.9")


class FetchTest(unittest.TestCase):
    def test_refuses_non_https_url(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(ValueError):
                package.fetch("http://example.com/x", Path(directory) / "x", "0" * 64)


class StageFromAppTest(unittest.TestCase):
    def test_copies_libraries_and_plugins_and_keeps_symlinks(self):
        with tempfile.TemporaryDirectory() as directory:
            app = make_fake_app(directory)
            stage = Path(directory) / "stage"
            stage.mkdir()
            package.stage_from_app(app, stage)
            self.assertTrue((stage / "lib/libvlc.dylib").is_file())
            self.assertTrue((stage / "lib/libvlccore.dylib").is_file())
            self.assertTrue((stage / "plugins/libfoo_plugin.dylib").is_file())
            self.assertTrue((stage / "lib/libvlc.5.dylib").is_symlink())

    def test_rejects_missing_libvlccore(self):
        with tempfile.TemporaryDirectory() as directory:
            app = make_fake_app(directory, with_core=False)
            stage = Path(directory) / "stage"
            stage.mkdir()
            with self.assertRaises(ValueError):
                package.stage_from_app(app, stage)


class AddLicensesTest(unittest.TestCase):
    def test_extracts_copying_files(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "vlc-3.0.24.tar.xz"
            make_source_tar(source, {
                "vlc-3.0.24/COPYING": b"GPL text",
                "vlc-3.0.24/COPYING.LIB": b"LGPL text",
            })
            stage = Path(directory) / "stage"
            stage.mkdir()
            package.add_licenses(source, stage, "3.0.24")
            self.assertEqual((stage / "licenses/COPYING").read_bytes(), b"GPL text")
            self.assertEqual((stage / "licenses/COPYING.LIB").read_bytes(), b"LGPL text")

    def test_rejects_missing_copying_lib(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "vlc-3.0.24.tar.xz"
            make_source_tar(source, {"vlc-3.0.24/COPYING": b"GPL text"})
            stage = Path(directory) / "stage"
            stage.mkdir()
            with self.assertRaises(ValueError):
                package.add_licenses(source, stage, "3.0.24")


class BuildArchiveTest(unittest.TestCase):
    def make_stage(self, base):
        stage = Path(base) / "stage"
        (stage / "lib").mkdir(parents=True)
        (stage / "plugins").mkdir()
        (stage / "licenses").mkdir()
        (stage / "lib/libvlc.dylib").write_bytes(b"libvlc")
        (stage / "lib/libvlc.dylib").chmod(0o755)
        (stage / "lib/libvlccore.dylib").write_bytes(b"libvlccore")
        (stage / "lib/libvlc.5.dylib").symlink_to("libvlc.dylib")
        (stage / "plugins/libfoo_plugin.dylib").write_bytes(b"plugin")
        (stage / "licenses/COPYING").write_bytes(b"GPL")
        (stage / "SOURCE.txt").write_text("source", encoding="utf-8")
        return stage

    def test_is_deterministic_and_has_expected_layout(self):
        with tempfile.TemporaryDirectory() as directory:
            stage = self.make_stage(directory)
            first = Path(directory) / "first.tar.gz"
            second = Path(directory) / "second.tar.gz"
            sha_first = package.build_archive(stage, first)
            for path in stage.rglob("*"):
                if not path.is_symlink():
                    os.utime(path, (1_000_000_000, 1_000_000_000))
            sha_second = package.build_archive(stage, second)
            self.assertEqual(first.read_bytes(), second.read_bytes())
            self.assertEqual(sha_first, sha_second)

            with tarfile.open(first, "r:gz") as tar:
                members = tar.getmembers()
                names = {member.name: member for member in members}
                # tarfile strips the trailing slash of directory entries on read, so the root is "libvlc".
                self.assertTrue(all(member.name == "libvlc" or member.name.startswith("libvlc/")
                                    for member in members))
                self.assertIn("libvlc/lib/libvlc.dylib", names)
                self.assertIn("libvlc/plugins/libfoo_plugin.dylib", names)
                self.assertTrue(all(member.mtime == 0 for member in members))
                self.assertTrue(names["libvlc/lib/libvlc.5.dylib"].issym())
                self.assertEqual(names["libvlc/lib/libvlc.dylib"].mode, 0o755)


class NotesTest(unittest.TestCase):
    def test_notes_contain_hash_size_and_url(self):
        sha = "a" * 64
        text = package.notes("3.0.24", "libvlc-3.0.24-arm64.tar.gz", sha, 12345)
        self.assertIn(sha, text)
        self.assertIn("12345", text)
        self.assertIn(RELEASE_URL, text)


class WorkflowGuardTest(unittest.TestCase):
    def test_workflow_publishes_prerelease_that_is_not_latest(self):
        text = (ROOT / ".github/workflows/libvlc.yml").read_text(encoding="utf-8")
        self.assertIn("libvlc-*", text)
        self.assertIn("--prerelease", text)
        self.assertIn("--latest=false", text)


if __name__ == "__main__":
    unittest.main()
