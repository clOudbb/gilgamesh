"""Build a native, local desktop distribution using a dedicated Python venv."""

from importlib import metadata
from pathlib import Path
import argparse
import json
import os
import platform
import plistlib
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import zipfile

import update_sdk as updates


ROOT = Path(__file__).resolve().parents[1]
MAC = sys.platform == "darwin"
VERSION = "1.32.20"


def run(*args, **opts):
    subprocess.run(args, cwd=ROOT, check=True, **opts)


def notices(dest, gallery):
    dest.mkdir(parents=True)
    shutil.copy2(ROOT / "scripts/LICENSE-Radix-Colors", dest)
    shutil.copy2(__file__, dest)
    shutil.copy2(ROOT / "scripts/update_sdk.py", dest)
    python = Path(sysconfig.get_path("stdlib")) / "LICENSE.txt"
    if not python.is_file():
        python = Path(sys.base_prefix) / "LICENSE.txt"
    shutil.copy2(python, dest / "LICENSE-Python.txt")
    with zipfile.ZipFile(dest / "gallery-dl-source.zip", "w", zipfile.ZIP_DEFLATED, strict_timestamps=False) as archive:
        for file in gallery.rglob("*"):
            if file.is_file() and "__pycache__" not in file.parts:
                archive.write(file, file.relative_to(gallery.parent))
    names = ["gallery_dl", "requests", "certifi", "urllib3", "idna",
             "charset-normalizer", "pyinstaller"]
    versions = {}
    for name in names:
        dist = metadata.distribution(name)
        versions[name] = dist.version
        for file in dist.files or []:
            if file.name.lower().startswith(("license", "copying", "notice")):
                shutil.copy2(dist.locate_file(file), dest / f"{name}-{file.name}")
    (dest / "runtime.json").write_text(
        json.dumps({"python": sys.version, "packages": versions}, indent=2), encoding="utf-8")
    info = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1",
         "--filter-platform", "aarch64-apple-darwin" if MAC else "x86_64-pc-windows-msvc"],
        cwd=ROOT))
    with zipfile.ZipFile(dest / "rust-licenses.zip", "w", zipfile.ZIP_DEFLATED, strict_timestamps=False) as archive:
        for pkg in info["packages"]:
            if pkg["source"] is None:
                continue
            base = Path(pkg["manifest_path"]).parent
            name = f'{pkg["name"]}-{pkg["version"]}'
            archive.writestr(name + "/metadata.txt", f'{pkg["license"]}\n{pkg["repository"]}\n')
            for file in base.iterdir():
                if file.is_file() and file.name.lower().startswith(("license", "copying", "notice")):
                    archive.write(file, name + "/" + file.name)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--updates", action="store_true", help="Build the native update distribution")
    parser.add_argument("--output", type=Path, help="Copy release assets to a new directory")
    args = parser.parse_args()
    if args.output and not args.updates:
        parser.error("--output requires --updates")
    if not ((MAC and platform.machine() == "arm64") or
            (sys.platform == "win32" and platform.machine().lower() in ("amd64", "x86_64"))):
        raise SystemExit("Build on macOS Apple Silicon or Windows x64.")
    if sys.prefix == sys.base_prefix or metadata.version("gallery_dl") != VERSION:
        raise SystemExit("Use the isolated build environment in scripts/README.md.")
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix="desktop-", dir=target))
    build_env = os.environ.copy()
    build_env.pop("GILGAMESH_UPDATE_SDK", None)
    key = updates.public_key() if args.updates else None
    sdk = updates.prepare_sdk(output / "sdk", MAC) if key else None
    if sdk and MAC:
        build_env["GILGAMESH_UPDATE_SDK"] = str(sdk)
        updates.smoke_sparkle(output, sdk, key)
        run(sys.executable, "scripts/test_updates.py",
            env=dict(build_env, SPARKLE_SIGN_TOOL=str(sdk / "bin/sign_update")))
    run("cargo", "build", "--locked", "--release", env=build_env)
    gallery = Path(metadata.distribution("gallery_dl").locate_file("gallery_dl"))
    suffix = "" if MAC else ".exe"
    package = output / ("Gilgamesh.app" if MAC else "Gilgamesh")
    binary = package / "Contents/MacOS" if MAC else package
    resources = package / "Contents/Resources" if MAC else package
    binary.mkdir(parents=True)
    shutil.copy2(target / "release" / ("gilgamesh" + suffix), binary / ("Gilgamesh" + suffix))
    if MAC:
        with (package / "Contents/Info.plist").open("wb") as fp:
            plistlib.dump(updates.mac_info(key), fp)
        if sdk:
            shutil.copytree(sdk / "Sparkle.framework", package / "Contents/Frameworks/Sparkle.framework",
                            symlinks=True)
    with tempfile.TemporaryDirectory(prefix="freeze-") as scratch:
        run(sys.executable, "-m", "PyInstaller", "--onedir", "--noupx",
            "--name", "gallery-dl", "--collect-all", "gallery_dl", "--hidden-import", "sqlite3",
            "--distpath", scratch + "/dist", "--workpath", scratch + "/work",
            "--specpath", scratch, str(gallery / "__main__.py"),
            env=dict(os.environ, PYINSTALLER_CONFIG_DIR=scratch))
        shutil.copytree(Path(scratch) / "dist/gallery-dl", resources / "engine", symlinks=True)
    notices(resources / "Notices", gallery)
    if MAC:
        if sdk:
            shutil.copy2(sdk / "LICENSE", resources / "Notices/LICENSE-Sparkle")
        run("codesign", "--force", "--sign", "-", str(package))
        run("codesign", "--verify", "--strict", str(package))
        if sdk:
            run("codesign", "--verify", "--deep", "--strict", str(package))
    cli = resources / "engine" / ("gallery-dl" + suffix)
    run(str(cli), "--config-ignore", "--version")
    env = dict(build_env, GILGAMESH_GALLERY_DL=str(cli), NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
    # The CLI integration test runs outside a .app and must not import the
    # app-only Sparkle framework. The native bridge is exercised separately.
    env.pop("GILGAMESH_UPDATE_SDK", None)
    run("cargo", "test", "--locked", "loopback_download", "--", "--ignored", env=env)
    assets = []
    if MAC and sdk:
        stage = output / "image"
        stage.mkdir()
        package.rename(stage / package.name)
        (stage / "Applications").symlink_to("/Applications")
        dmg = output / updates.DMG
        run("hdiutil", "create", "-fs", "HFS+", "-volname", "Gilgamesh",
            "-srcfolder", str(stage), "-format", "UDZO", str(dmg))
        run("hdiutil", "verify", str(dmg))
        assets.append(dmg)
    elif MAC:
        run("ditto", "-c", "-k", "--keepParent", str(package), str(output / "Gilgamesh-macOS-arm64.zip"))
    else:
        portable = output / (updates.PORTABLE if sdk else "Gilgamesh-Windows-x64.zip")
        shutil.make_archive(str(portable.with_suffix("")), "zip", output, package.name)
        assets.append(portable)
        if sdk:
            # The portable executable is deliberately built without a DLL import.
            env = dict(build_env, GILGAMESH_UPDATE_SDK=str(sdk), GILGAMESH_UPDATE_PUBLIC_KEY=key)
            env["PATH"] = str(sdk / "x64/Release") + os.pathsep + env["PATH"]
            run("cargo", "test", "--locked", "update::platform::tests", env=env)
            run("cargo", "build", "--locked", "--release", env=env)
            shutil.copy2(target / "release/gilgamesh.exe", binary / "Gilgamesh.exe")
            shutil.copy2(sdk / "x64/Release/WinSparkle.dll", binary)
            for license_file in sdk.glob("COPYING*"):
                shutil.copy2(license_file, resources / "Notices" / f"WinSparkle-{license_file.name}")
            assets.append(updates.windows_installer(package, output))
    if args.output:
        args.output.mkdir()
        for file in assets:
            shutil.copy2(file, args.output)
        updates.write_manifest(args.output, key, MAC)
    print(f"Verified native package: {output}")


if __name__ == "__main__":
    main()
