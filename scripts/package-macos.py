#!/usr/bin/env python3
"""Package the Apple Silicon app and create its signed Sparkle update feed."""

import argparse
import base64
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tomllib
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parent.parent
SPARKLE = "http://www.andymatuschak.org/xml-namespaces/sparkle"
MIN_MACOS = "12.0"


def bundle_info(version, public_key, repository):
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ValueError("Invalid GitHub repository")
    if len(base64.b64decode(public_key, validate=True)) != 32:
        raise ValueError("SPARKLE_PUBLIC_ED_KEY must be a base64 Ed25519 public key")
    return {
        "CFBundleIdentifier": "com.private.mediavault",
        "CFBundleName": "Private Media Vault",
        "CFBundleDisplayName": "Private Media Vault",
        "CFBundleExecutable": "private-media-vault",
        "CFBundleIconFile": "icon.icns",
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": version,
        "CFBundleShortVersionString": version,
        "LSMinimumSystemVersion": MIN_MACOS,
        "NSHighResolutionCapable": True,
        "SUFeedURL": f"https://github.com/{repository}/releases/latest/download/appcast.xml",
        "SUPublicEDKey": public_key,
        "SUEnableAutomaticChecks": True,
        "SUAutomaticallyUpdate": True,
        "SUScheduledCheckInterval": 3600,
        "SUEnableSystemProfiling": False,
        "SUShowReleaseNotes": False,
        "SUVerifyUpdateBeforeExtraction": True,
        "SURequireSignedFeed": True,
    }


def write_appcast(path, version, repository, archive, signature):
    if len(base64.b64decode(signature, validate=True)) != 64:
        raise ValueError("Invalid update signature")
    ET.register_namespace("sparkle", SPARKLE)
    rss = ET.Element("rss", version="2.0")
    channel = ET.SubElement(rss, "channel")
    ET.SubElement(channel, "title").text = "Private Media Vault"
    item = ET.SubElement(channel, "item")
    ET.SubElement(item, "title").text = f"Private Media Vault {version}"
    ET.SubElement(item, "link").text = f"https://github.com/{repository}/releases/tag/v{version}"
    ET.SubElement(item, f"{{{SPARKLE}}}version").text = version
    ET.SubElement(item, f"{{{SPARKLE}}}minimumSystemVersion").text = MIN_MACOS
    ET.SubElement(item, f"{{{SPARKLE}}}hardwareRequirements").text = "arm64"
    ET.SubElement(item, "enclosure", {
        "url": f"https://github.com/{repository}/releases/download/v{version}/{archive.name}",
        "type": "application/octet-stream",
        "length": str(archive.stat().st_size),
        f"{{{SPARKLE}}}edSignature": signature,
    })
    ET.indent(rss)
    ET.ElementTree(rss).write(path, encoding="utf-8", xml_declaration=True)


def run(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sparkle-dir", type=Path, required=True)
    args = parser.parse_args()
    sdk = args.sparkle_dir.resolve()
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("Only stable versions are distributed through this feed")
    tag = os.environ.get("RELEASE_TAG", f"v{version}")
    if tag != f"v{version}":
        raise ValueError("Release tag must match workspace.package.version")
    repository = os.environ.get("GITHUB_REPOSITORY", "ddd3h/PrivateMediaVault")
    public_key = os.environ["SPARKLE_PUBLIC_ED_KEY"].strip()
    info = bundle_info(version, public_key, repository)
    run("swift", ROOT / "scripts/validate-update-key.swift")

    out = ROOT / "dist-release" / version
    out.mkdir(parents=True, exist_ok=False)
    app = out / "Private Media Vault.app"
    contents = app / "Contents"
    for folder in ("MacOS", "Resources", "Frameworks"):
        (contents / folder).mkdir(parents=True)
    shutil.copy2(ROOT / "target/release/private-media-vault", contents / "MacOS/private-media-vault")
    shutil.copy2(ROOT / "resources/icon.icns", contents / "Resources/icon.icns")
    shutil.copy2(sdk / "LICENSE", contents / "Resources/Sparkle-LICENSE")
    run("ditto", sdk / "Sparkle.framework", contents / "Frameworks/Sparkle.framework")
    with (contents / "Info.plist").open("wb") as file:
        plistlib.dump(info, file)
    # Preserve Sparkle's signed helpers. Only the outer app needs our ad-hoc signature.
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--deep", "--strict", app)
    archive = out / f"Private-Media-Vault-{version}-arm64.zip"
    run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, archive)

    def sign(path, *options):
        # Never put the secret on the command line or in the release directory.
        return run(sdk / "bin/sign_update", "--ed-key-file", "-", path, *options,
                   input=os.environ["SPARKLE_PRIVATE_KEY"].strip() + "\n",
                   text=True, capture_output=True).stdout.strip()

    signature = sign(archive, "-p")
    sign(archive, "--verify", signature)
    feed = out / "appcast.xml"
    write_appcast(feed, version, repository, archive, signature)
    sign(feed)
    sign(feed, "--verify")

    # Keep the familiar DMG for first installs. Sparkle uses the signed ZIP.
    image = out / "dmg"
    image.mkdir()
    run("ditto", app, image / app.name)
    (image / "Applications").symlink_to("/Applications")
    run("hdiutil", "create", "-volname", "Private Media Vault", "-srcfolder", image,
        "-format", "UDZO", out / f"Private-Media-Vault-{version}-arm64.dmg")


if __name__ == "__main__":
    main()
