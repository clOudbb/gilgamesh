"""The same engine set is used for discovery, assembly and release verification."""

from pathlib import Path
import shutil

from . import gallery_dl

BUNDLED = (gallery_dl,)


def versions():
    return {engine.NAME: engine.version() for engine in BUNDLED}


def verify(resources):
    for engine in BUNDLED:
        engine.verify(resources)


def copy_sources(source, dest):
    """Include only the build sources needed to reproduce the bundled engines."""
    paths = [Path("__init__.py")]
    for engine in BUNDLED:
        folder = Path(engine.__file__).parent.name
        paths.extend(Path(folder, name) for name in engine.SOURCE_FILES)
    for path in paths:
        file = source / path
        if source.is_symlink() or file.parent.is_symlink() or file.is_symlink():
            raise ValueError(f"Refusing to package a symlink: {file}")
        (dest / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(file, dest / path)
