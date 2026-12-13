#!/usr/bin/env python3
"""Repackage the official VLC 3.0.x arm64 libVLC for the app's on-demand download."""

import argparse
import gzip
import hashlib
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
VLC_RELEASES = {
    "3.0.24": {
        "dmg_sha256": "64a89d93cdd30b0e97131743e246373db82d6826ea882d265d46d74b136da2b7",
        "source_sha256": "e7cab503d1d7d5849b89d2cf0e1ee60d0ef6d012407791b644b9cfc0cc225fdf",
    },
}
DMG_URL = "https://download.videolan.org/pub/videolan/vlc/{version}/macosx/vlc-{version}-arm64.dmg"
SOURCE_URL = "https://download.videolan.org/pub/videolan/vlc/{version}/vlc-{version}.tar.xz"
REPOSITORY = "ddd3h/PrivateMediaVault"


def release_info(version):
    """Return the pinned SHA-256 values for a VLC version."""
    if version not in VLC_RELEASES:
        raise ValueError(f"Unknown VLC version {version}; add it to VLC_RELEASES")
    return VLC_RELEASES[version]


def fetch(url, dest, sha256):
    """Download an https URL to dest and check its SHA-256."""
    if not url.startswith("https://"):
        raise ValueError(f"Refusing non-HTTPS URL {url}")
    digest = hashlib.sha256()
    with urllib.request.urlopen(url, timeout=60) as response, open(dest, "wb") as file:
        while block := response.read(1024 * 1024):
            digest.update(block)
            file.write(block)
    if digest.hexdigest() != sha256:
        Path(dest).unlink()
        raise ValueError(f"SHA-256 mismatch for {url}")


def stage_from_app(app, stage):
    """Copy libvlc, libvlccore and the plugins out of VLC.app into stage."""
    src = Path(app) / "Contents/MacOS"
    required = (src / "lib/libvlc.dylib", src / "lib/libvlccore.dylib")
    if not all(path.is_file() for path in required) or not (src / "plugins").is_dir() \
            or not any((src / "plugins").iterdir()):
        raise ValueError("VLC.app layout not recognised")
    shutil.copytree(src / "lib", stage / "lib", symlinks=True)
    shutil.copytree(src / "plugins", stage / "plugins", symlinks=True)


def add_licenses(source_tar, stage, version):
    """Copy the GPL and LGPL texts from the VLC source tarball into stage/licenses."""
    prefix = f"vlc-{version}/"
    licenses = Path(stage) / "licenses"
    licenses.mkdir(parents=True, exist_ok=True)
    with tarfile.open(source_tar, "r:xz") as tar:
        for name in ("COPYING", "COPYING.LIB"):
            try:
                member = tar.getmember(prefix + name)
            except KeyError:
                raise ValueError(f"{prefix}{name} is missing from the source tarball") from None
            extracted = tar.extractfile(member)
            if extracted is None:
                raise ValueError(f"{prefix}{name} is not a regular file")
            (licenses / name).write_bytes(extracted.read())


def write_source_note(stage, version, info):
    """Write SOURCE.txt describing where the bundled binaries and source come from."""
    text = f"""libVLC {version} for Apple Silicon (arm64)

The libvlc and libvlccore libraries and the plugins in this archive are unmodified
binaries from the official VLC media player {version} arm64 disk image:
  {DMG_URL.format(version=version)}
  SHA-256: {info["dmg_sha256"]}

VLC is distributed under the GNU GPL version 2 or later and the GNU LGPL version 2.1
or later. The license texts are in licenses/COPYING and licenses/COPYING.LIB.

The corresponding source code is the VLC {version} source tarball:
  {SOURCE_URL.format(version=version)}
  SHA-256: {info["source_sha256"]}
It is also attached to the GitHub release libvlc-{version}.
"""
    (Path(stage) / "SOURCE.txt").write_text(text, encoding="utf-8")


def _tar_entries(root):
    """Yield every path below root in sorted depth-first order."""
    for child in sorted(root.iterdir()):
        yield child
        if child.is_dir() and not child.is_symlink():
            yield from _tar_entries(child)


def build_archive(stage, out_file):
    """Write a reproducible libvlc/ tar.gz of stage and return its SHA-256."""
    stage = Path(stage)
    out_file = Path(out_file)
    with out_file.open("wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
                paths = [(stage, "libvlc/")]
                paths += [(path, "libvlc/" + path.relative_to(stage).as_posix())
                          for path in _tar_entries(stage)]
                for path, arcname in paths:
                    info = tar.gettarinfo(str(path), arcname)
                    info.mtime = 0
                    info.uid = info.gid = 0
                    info.uname = info.gname = ""
                    if info.isdir():
                        info.mode = 0o755
                    elif info.issym():
                        pass
                    else:
                        info.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
                    if info.isreg():
                        with path.open("rb") as file:
                            tar.addfile(info, file)
                    else:
                        tar.addfile(info)
    return hashlib.sha256(out_file.read_bytes()).hexdigest()


def notes(version, archive, sha256, size):
    """Return the Markdown release notes, including the RELEASE snippet for the app."""
    info = release_info(version)
    url = f"https://github.com/{REPOSITORY}/releases/download/libvlc-{version}/{archive}"
    return f"""# libVLC {version} for Apple Silicon

Repackaged, unmodified libVLC {version} (libvlc, libvlccore and plugins) from the official
VLC media player {version} arm64 disk image, for Private Media Vault's on-demand download.
This is a prerelease and is not the app's latest release.

- Binary source: {DMG_URL.format(version=version)} (SHA-256 `{info["dmg_sha256"]}`)
- Corresponding source: {SOURCE_URL.format(version=version)} (SHA-256 `{info["source_sha256"]}`),
  attached to this release as `vlc-{version}.tar.xz`
- Licenses: GPLv2+ / LGPLv2.1+; texts are in `licenses/` inside the archive

## Archive

- File: `{archive}`
- SHA-256: `{sha256}`
- Size: {size} bytes

## Install in the app

Paste into `crates/vault-player/src/install.rs`:

```
pub const RELEASE: Release = Release {{
    version: "{version}",
    url: "{url}",
    sha256: "{sha256}",
    size: {size},
}};
```
"""


def run(*args, **kwargs):
    """Run a command, raising on failure."""
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--out", type=Path, default=Path("dist-libvlc"))
    args = parser.parse_args()
    if sys.platform != "darwin":
        sys.exit("package-libvlc.py must run on macOS (it mounts the VLC disk image)")
    version = args.version
    info = release_info(version)
    out = ROOT / args.out

    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        dmg = tmp / f"vlc-{version}-arm64.dmg"
        fetch(DMG_URL.format(version=version), dmg, info["dmg_sha256"])
        mnt = tmp / "mnt"
        mnt.mkdir()
        # The input answers a licence prompt if the disk image has one.
        run("hdiutil", "attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", mnt,
            dmg, input=b"Y\n", capture_output=True)
        stage = tmp / "libvlc"
        stage.mkdir()
        try:
            stage_from_app(mnt / "VLC.app", stage)
        finally:
            run("hdiutil", "detach", mnt)
        archs = subprocess.run(["lipo", "-archs", stage / "lib/libvlc.dylib"],
                               capture_output=True, text=True, check=True).stdout
        if "arm64" not in archs.split():
            raise ValueError(f"libvlc.dylib is not arm64: {archs.strip()}")

        source = tmp / f"vlc-{version}.tar.xz"
        fetch(SOURCE_URL.format(version=version), source, info["source_sha256"])
        add_licenses(source, stage, version)
        write_source_note(stage, version, info)

        out.mkdir(parents=True, exist_ok=True)
        archive_name = f"libvlc-{version}-arm64.tar.gz"
        archive = out / archive_name
        sha256 = build_archive(stage, archive)
        size = archive.stat().st_size
        shutil.copy2(source, out / source.name)
        (out / f"{archive_name}.sha256").write_text(f"{sha256}  {archive_name}\n", encoding="utf-8")
        text = notes(version, archive_name, sha256, size)
        (out / "NOTES.md").write_text(text, encoding="utf-8")
        print(text)


if __name__ == "__main__":
    main()
