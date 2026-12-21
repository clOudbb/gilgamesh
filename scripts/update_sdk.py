"""Fetch pinned upstream release SDKs into an isolated build directory."""
import base64
import hashlib
import json
import os
import plistlib
from pathlib import Path
import re
import shutil
import subprocess
import tomllib
import urllib.request
import zipfile

import engines


ROOT = Path(__file__).resolve().parents[1]
PACKAGE = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf8"))["package"]
VERSION = PACKAGE["version"]
RELEASES = PACKAGE["repository"] + "/releases"
BUNDLE_ID = "app.gilgamesh.desktop"
MAC_FEED = "appcast-macos.xml"
WIN_FEED = "appcast-windows.xml"
DMG = f"Gilgamesh-{VERSION}-macOS-arm64.dmg"
SETUP = f"Gilgamesh-{VERSION}-Windows-x64.exe"
PORTABLE = f"Gilgamesh-{VERSION}-Windows-x64-portable.zip"

SPARKLE = ("https://github.com/sparkle-project/Sparkle/releases/download/2.11.0/Sparkle-2.11.0.tar.xz",
           "34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e")
WINSPARKLE = ("https://github.com/vslavik/winsparkle/releases/download/v0.9.4/WinSparkle-0.9.4.zip",
              "6037df37fc263bd1650a1c4949681a9d40ffe991d01f35892a406cb5d103c976")


def public_key():
    key = os.environ.get("GILGAMESH_UPDATE_PUBLIC_KEY", "").strip()
    if len(base64.b64decode(key, validate=True)) != 32:
        raise ValueError("Set GILGAMESH_UPDATE_PUBLIC_KEY to the base64 Ed25519 public key")
    if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", VERSION):
        raise ValueError("Only stable numeric versions may use the update feed")
    return key


def prepare_sdk(dest: Path, mac: bool):
    url, digest = SPARKLE if mac else WINSPARKLE
    dest.mkdir()
    cached = os.environ.get("GILGAMESH_UPDATE_ARCHIVE")
    if cached:
        archive = Path(cached).resolve()
    else:
        archive = dest / url.rsplit("/", 1)[1]
        with urllib.request.urlopen(url, timeout=90) as response, archive.open("wb") as f:
            shutil.copyfileobj(response, f)
    with archive.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            raise ValueError("Unexpected updater SDK checksum")
    if mac:
        subprocess.run(["tar", "-xf", archive, "-C", dest, "./Sparkle.framework", "./LICENSE", "./bin/sign_update"],
                       check=True)
        return dest
    with zipfile.ZipFile(archive) as sdk:
        sdk.extractall(dest)
    return dest / "WinSparkle-0.9.4"


def mac_info(key):
    info = dict(CFBundleExecutable="Gilgamesh", CFBundleName="Gilgamesh",
                CFBundleIdentifier=BUNDLE_ID, CFBundlePackageType="APPL",
                CFBundleShortVersionString=VERSION, CFBundleVersion=VERSION,
                NSHighResolutionCapable=True)
    if key:
        # The coordinator alone schedules checks. Installation always needs consent.
        info.update(LSMinimumSystemVersion="12.0", SUPublicEDKey=key,
                    SUFeedURL=f"{RELEASES}/latest/download/{MAC_FEED}",
                    SUEnableAutomaticChecks=False, SUAllowsAutomaticUpdates=False,
                    SUEnableSystemProfiling=False, SUVerifyUpdateBeforeExtraction=True,
                    SURequireSignedFeed=True, SURequireFeedBundleIdentifier=True,
                    SUSignedFeedFailureExpirationInterval=0)
    return info


def windows_installer(payload: Path, output: Path):
    # Only remove paths actually shipped in the payload. Never recursively
    # delete the install directory or touch a library created underneath it.
    cleanup = output / "cleanup.nsh"
    with cleanup.open("w", encoding="utf-8-sig") as out:
        print("!macro RemoveApp directory", file=out)
        for path in sorted(payload.rglob("*"), reverse=True):
            relative = str(path.relative_to(payload)).replace("/", "\\").replace("$", "$$")
            command = "RMDir" if path.is_dir() else "Delete"
            print(f'    {command} "${{directory}}\\{relative}"', file=out)
        print('    RMDir "${directory}"', file=out)
        print("!macroend", file=out)
    installer = output / SETUP
    compiler = shutil.which("makensis")
    if not compiler:
        compiler = str(Path(os.environ["ProgramFiles(x86)"]) / "NSIS/makensis.exe")
    subprocess.run([compiler, "-V2", f"-DVERSION={VERSION}", f"-DOUTPUT={installer}",
                    f"-DPAYLOAD={payload}", f"-DCLEANUP={cleanup}",
                    ROOT / "scripts/windows.nsi"], check=True)
    return installer


def manifest(directory, key, mac):
    assets = [DMG] if mac else [SETUP, PORTABLE]
    digests = {}
    for name in assets:
        with (directory / name).open("rb") as f:
            digests[name] = hashlib.file_digest(f, "sha256").hexdigest()
    return dict(platform="macOS-arm64" if mac else "Windows-x64", version=VERSION,
                engines=engines.versions(), public_key=key, sha256=digests, revision=os.getenv("GITHUB_SHA"))


def write_manifest(directory, key, mac):
    data = manifest(directory, key, mac)
    name = "build-macos.json" if mac else "build-windows.json"
    (directory / name).write_text(json.dumps(data), encoding="utf8")


def smoke_sparkle(output, sdk, key):
    contents = output / "UpdateTest.app/Contents"
    executable = contents / "MacOS/Gilgamesh"
    executable.parent.mkdir(parents=True)
    info = mac_info(key)
    info["CFBundleIdentifier"] += ".test"
    with (contents / "Info.plist").open("wb") as f:
        plistlib.dump(info, f)
    subprocess.run(["clang", "-fobjc-arc", "-fblocks", "-F", sdk, "-framework", "AppKit",
                    "-framework", "Sparkle", "-Xlinker", "-rpath", "-Xlinker", sdk,
                    ROOT / "scripts/test_sparkle.m", "-o", executable], check=True)
    subprocess.run([executable], check=True, timeout=20)
