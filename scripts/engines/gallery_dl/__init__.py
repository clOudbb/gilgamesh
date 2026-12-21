"""Build and validate the private gallery-dl runtime."""

from importlib import metadata
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import zipfile

from . import compatibility
from .releases import check_updates

ROOT = Path(__file__).resolve().parents[3]
NAME = "gallery-dl"
SOURCE_FILES = ("__init__.py", "compatibility.py", "releases.py", "requirements.txt")
REQUIREMENTS = Path(__file__).with_name("requirements.txt")
DIRECTORY = Path("engine")
CLI = DIRECTORY / ("gallery-dl.exe" if sys.platform == "win32" else NAME)


def version():
    lines = REQUIREMENTS.read_text(encoding="utf-8").splitlines()
    pins = [line.strip().removeprefix("gallery-dl==") for line in lines
            if line.strip().startswith("gallery-dl==")]
    if len(pins) != 1 or not re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+", pins[0]):
        raise ValueError(f"Expected one gallery-dl==X.Y.Z requirement in {REQUIREMENTS}")
    return pins[0]


def verify(resources):
    actual = subprocess.check_output([resources / CLI, "--config-ignore", "--version"],
                                     text=True, timeout=30).strip()
    expected = version()
    if actual != expected:
        raise ValueError(f"Expected {NAME} {expected}, found {actual}.")


def freeze(resources, python=sys.executable):
    if python == sys.executable and metadata.version(NAME) != version():
        raise SystemExit(f"Install {NAME} {version()} in the packaging environment.")
    entry = subprocess.check_output(
        [python, "-I", "-X", "utf8", "-c", "import gallery_dl; print(gallery_dl.__file__)"], encoding="utf-8",
    ).strip()
    with tempfile.TemporaryDirectory(prefix="freeze-") as scratch:
        subprocess.run([python, "-m", "PyInstaller", "--onedir", "--noupx",
            "--name", "gallery-dl", "--collect-all", "gallery_dl", "--hidden-import", "sqlite3",
            "--distpath", scratch + "/dist", "--workpath", scratch + "/work",
            "--specpath", scratch, str(Path(entry).with_name("__main__.py"))], check=True,
            env=dict(os.environ, PYINSTALLER_CONFIG_DIR=scratch))
        shutil.copytree(Path(scratch) / "dist/gallery-dl", resources / DIRECTORY, symlinks=True)


def notices(dest):
    gallery = Path(metadata.distribution(NAME).locate_file("gallery_dl"))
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


def smoke(resources, build_env):
    cli = resources / CLI
    compatibility.check(cli)
    env = dict(build_env, GILGAMESH_GALLERY_DL=str(cli), NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
    # The CLI integration test runs outside a .app and must not import the
    # app-only Sparkle framework. The native bridge is exercised separately.
    env.pop("GILGAMESH_UPDATE_SDK", None)
    subprocess.run(["cargo", "test", "--locked", "loopback_download", "--", "--ignored"],
                   env=env, cwd=ROOT, check=True)
