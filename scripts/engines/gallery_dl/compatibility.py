"""Offline regression checks against the frozen CLI in a candidate package."""

import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile


def check(cli):
    with tempfile.TemporaryDirectory() as folder:
        def output(*args):
            command = [cli, "--config-ignore", "--no-input", "--no-colors", "--retries", "0",
                       "--proxy", "http://127.0.0.1:1", "-o", "cache.file=:memory:", *args]
            return subprocess.check_output(command, cwd=folder, timeout=30, text=True).splitlines()

        # Preserve the original on-disk contract, independent of the candidate's writer.
        db = sqlite3.connect(Path(folder) / "archive.sqlite3")
        try:
            db.execute("CREATE TABLE archive (entry TEXT PRIMARY KEY) WITHOUT ROWID")
            db.execute("INSERT INTO archive VALUES ('directlink127.0.0.1:1/media/fixture.png')")
            db.commit()
        finally:
            db.close()
        lines = output("--download-archive", "archive.sqlite3", "--Print", "skip:skipped file",
                       "http://127.0.0.1:1/media/fixture.png")
        if "skipped file" not in lines:
            raise ValueError("The packaged CLI did not recognize a previous direct-link archive entry")

        # -g lists dispatched URLs without following them. Review any change before release.
        profile = "https://x.com/artist"
        for sources, paths in [
            (["tweets"], ["tweets"]),
            (["media", "replies", "reposts"], ["media", "with_replies", "reposts"]),
        ]:
            urls = output("-g", "-o", f"extractor.twitter.include={json.dumps(sources)}", profile)
            if urls != [f"{profile}/{path}" for path in paths]:
                raise ValueError(f"Review X profile dispatch for {sources}: {urls}")
