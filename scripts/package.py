"""Build a native, local desktop distribution using a dedicated Python venv."""

from pathlib import Path
import argparse
import json
import os
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
import zipfile

import engines
import update_sdk as updates


ROOT = Path(__file__).resolve().parents[1]
MAC = sys.platform == "darwin"


def run(*args, **opts):
    subprocess.run(args, cwd=ROOT, check=True, **opts)


def check_platform():
    if not ((MAC and platform.machine() == "arm64") or
            (sys.platform == "win32" and platform.machine().lower() in ("amd64", "x86_64"))):
        raise SystemExit("Build on macOS Apple Silicon or Windows x64.")


def build_binary(env, *, release):
    # Let Cargo select the executable, including when CARGO_TARGET_DIR is set.
    command = ["cargo", "build", "--locked", "--bin", "gilgamesh", "--message-format=json-render-diagnostics"]
    if release:
        command.append("--release")
    result = subprocess.run(
        command,
        cwd=ROOT, env=env, stdout=subprocess.PIPE, encoding="utf-8", check=True,
    )
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if (event["reason"] == "compiler-artifact" and event["target"]["name"] == "gilgamesh"
                and event["executable"]):
            return Path(event["executable"])
    raise SystemExit("Cargo did not report a Gilgamesh executable.")


def sign_mac_app(package):
    run("codesign", "--force", "--sign", "-", str(package))
    run("codesign", "--verify", "--strict", str(package))


def notices(dest):
    dest.mkdir(parents=True)
    shutil.copy2(ROOT / "scripts/LICENSE-Radix-Colors", dest)
    shutil.copy2(__file__, dest)
    shutil.copy2(ROOT / "scripts/update_sdk.py", dest)
    for name in ("Backends.toml", "Backends.lock", "scripts/backends.py", "scripts/requirements-build.txt"):
        shutil.copy2(ROOT / name, dest)
    engines.copy_sources(ROOT / "scripts/engines", dest / "engines")
    for engine in engines.BUNDLED:
        engine.notices(dest)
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
    check_platform()
    if sys.prefix == sys.base_prefix:
        raise SystemExit("Use the isolated build environment in scripts/README.md.")
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="package-", dir=target) as scratch:
        build_release(args, Path(scratch))


def build_release(args, output):
    build_env = os.environ.copy()
    build_env.pop("GILGAMESH_UPDATE_SDK", None)
    key = updates.public_key() if args.updates else None
    sdk = updates.prepare_sdk(output / "sdk", MAC) if key else None
    if sdk and MAC:
        build_env["GILGAMESH_UPDATE_SDK"] = str(sdk)
        updates.smoke_sparkle(output, sdk, key)
        run(sys.executable, "scripts/test_updates.py",
            env=dict(build_env, SPARKLE_SIGN_TOOL=str(sdk / "bin/sign_update")))
    source = build_binary(build_env, release=True)
    suffix = "" if MAC else ".exe"
    package = output / ("Gilgamesh.app" if MAC else "Gilgamesh")
    binary = package / "Contents/MacOS" if MAC else package
    resources = package / "Contents/Resources" if MAC else package
    binary.mkdir(parents=True)
    shutil.copy2(source, binary / ("Gilgamesh" + suffix))
    if MAC:
        with (package / "Contents/Info.plist").open("wb") as fp:
            plistlib.dump(updates.mac_info(key), fp)
        if sdk:
            shutil.copytree(sdk / "Sparkle.framework", package / "Contents/Frameworks/Sparkle.framework",
                            symlinks=True)
    for engine in engines.BUNDLED:
        engine.freeze(resources)
    engines.verify(resources)
    notices(resources / "Notices")
    if MAC:
        if sdk:
            shutil.copy2(sdk / "LICENSE", resources / "Notices/LICENSE-Sparkle")
        sign_mac_app(package)
        if sdk:
            run("codesign", "--verify", "--deep", "--strict", str(package))
    for engine in engines.BUNDLED:
        engine.smoke(resources, build_env)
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
        archive = output / f"Gilgamesh-{updates.VERSION}-macOS-arm64.zip"
        run("ditto", "-c", "-k", "--keepParent", str(package), str(archive))
        assets.append(archive)
    else:
        portable = output / (updates.PORTABLE if sdk else f"Gilgamesh-{updates.VERSION}-Windows-x64.zip")
        shutil.make_archive(str(portable.with_suffix("")), "zip", output, package.name)
        assets.append(portable)
        if sdk:
            # The portable executable is deliberately built without a DLL import.
            env = dict(build_env, GILGAMESH_UPDATE_SDK=str(sdk), GILGAMESH_UPDATE_PUBLIC_KEY=key)
            env["PATH"] = str(sdk / "x64/Release") + os.pathsep + env["PATH"]
            run("cargo", "test", "--locked", "update::platform::tests", env=env)
            source = build_binary(env, release=True)
            shutil.copy2(source, binary / "Gilgamesh.exe")
            shutil.copy2(sdk / "x64/Release/WinSparkle.dll", binary)
            for license_file in sdk.glob("COPYING*"):
                shutil.copy2(license_file, resources / "Notices" / f"WinSparkle-{license_file.name}")
            assets.append(updates.windows_installer(package, output))
    # Explicit CI output stays isolated from local archives and other versions.
    if args.output:
        args.output.mkdir(parents=True)
        for file in assets:
            shutil.copy2(file, args.output)
        updates.write_manifest(args.output, key, MAC)
    else:
        dist = ROOT / "dist"
        dist.mkdir(exist_ok=True)
        for file in assets:
            file.replace(dist / file.name)
    print(f"Verified native package: {args.output or ROOT / 'dist'}")


if __name__ == "__main__":
    main()
