"""Build and run one local desktop app. Release archives belong to package.py."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

import engines
import package
import update_sdk
from package import MAC, ROOT, run


APP = ROOT / "target/desktop" / ("Gilgamesh.app" if MAC else "Gilgamesh")
BINARY = Path("Contents/MacOS/Gilgamesh" if MAC else "Gilgamesh.exe")
RESOURCES = Path("Contents/Resources" if MAC else ".")
STAMP = RESOURCES / "dev-build.json"


def build_engine(engine, resources, scratch):
    # Only the first build or a dependency change needs Python build tools.
    venv = scratch / f"venv-{engine.NAME}"
    run(sys.executable, "-m", "venv", venv)
    python = venv / ("bin/python" if MAC else "Scripts/python.exe")
    run(python, "-m", "pip", "install", "--disable-pip-version-check",
        f"{engine.NAME}=={engine.version()}", "-r", engine.REQUIREMENTS)
    engine.freeze(resources, python)


def publish(staged):
    # Keep the previous bundle in the staging directory until the swap succeeds.
    if not APP.exists():
        staged.rename(APP)
        return
    if APP.is_symlink() or not (APP / STAMP).is_file():
        raise SystemExit(f"Refusing to replace an unmanaged directory: {APP}")
    previous = staged.parent / "previous"
    APP.rename(previous)
    try:
        staged.rename(APP)
    except BaseException:
        previous.rename(APP)
        raise


def build():
    env = os.environ.copy()
    env.pop("GILGAMESH_UPDATE_SDK", None)
    source = package.build_binary(env, release=False)
    info = plistlib.dumps(update_sdk.mac_info(None)) if MAC else b""
    with source.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256")
    digest.update(info)
    fingerprints = {
        engine.NAME: hashlib.sha256(engine.version().encode() + engine.REQUIREMENTS.read_bytes()
                                   + Path(engine.__file__).read_bytes()).hexdigest()
        for engine in engines.BUNDLED
    }
    stamp = {"app": digest.hexdigest(), "engines": fingerprints}
    try:
        current = json.loads((APP / STAMP).read_bytes())
    except (FileNotFoundError, ValueError):
        current = {}
    cached = current.get("engines") if isinstance(current, dict) else None
    reusable = {
        engine.NAME for engine in engines.BUNDLED
        if isinstance(cached, dict) and cached.get(engine.NAME) == fingerprints[engine.NAME]
        and (APP / RESOURCES / engine.CLI).is_file() and os.access(APP / RESOURCES / engine.CLI, os.X_OK)
    }
    if (len(reusable) == len(engines.BUNDLED) and current == stamp and (APP / BINARY).is_file()
            and os.access(APP / BINARY, os.X_OK) and (not MAC or (APP / "Contents/Info.plist").is_file())):
        return

    APP.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=APP.parent) as tmp:
        scratch = Path(tmp)
        staged = scratch / APP.name
        (staged / BINARY).parent.mkdir(parents=True)
        shutil.copy2(source, staged / BINARY)
        if MAC:
            (staged / "Contents/Info.plist").write_bytes(info)
        resources = staged / RESOURCES
        for engine in engines.BUNDLED:
            if engine.NAME in reusable:
                shutil.copytree(APP / RESOURCES / engine.DIRECTORY, resources / engine.DIRECTORY, symlinks=True)
            else:
                build_engine(engine, resources, scratch)
        engines.verify(resources)
        (staged / STAMP).write_text(json.dumps(stamp), encoding="utf-8")
        if MAC:
            package.sign_mac_app(staged)
        publish(staged)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--path", action="store_true", help="Print the launch path without building")
    mode.add_argument("--build-only", action="store_true", help="Build without launching")
    args = parser.parse_args()
    package.check_platform()
    app = APP if MAC else APP / BINARY
    if not args.path:
        build()
    print(app, flush=True)
    if not args.path and not args.build_only:
        if MAC:
            run("open", "-n", app)
        else:
            os.startfile(app)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from error
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
