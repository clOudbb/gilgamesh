"""Report upstream versions for a maintainer. Never change the pinned builds."""

import argparse
import http.client
import json
from pathlib import Path
import urllib.request

import engines


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "Gilgamesh-release-check"})
    with urllib.request.urlopen(request, timeout=15) as response:
        return json.load(response)


def report(read=fetch):
    rows = [
        "## Download engines",
        "",
        "| Engine | Locked | Latest stable | Published (UTC) | Status |",
        "| --- | --- | --- | --- | --- |",
    ]
    details = []
    for engine in engines.BUNDLED:
        current = engine.version()  # A broken local pin is a build error, not an outage.
        try:
            latest, date, status, notes = engine.check_updates(current, read)
        except (OSError, http.client.HTTPException, ValueError, KeyError, TypeError) as error:
            latest, date, status = "unknown", "—", f"Check failed ({type(error).__name__})"
            notes = ["Retry the upstream check or keep the locked version."]
        rows.append(f"| {engine.NAME} | {current} | {latest} | {date} | {status} |")
        if notes:
            details.extend(["", f"### {engine.NAME}", "", *notes])
    return "\n".join([
        *rows, *details, "",
        "Candidates have not been verified. Builds use only committed pins. "
        "To upgrade, review the notes, change the selected pin and test before tagging.",
    ])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify-installed", type=Path, metavar="RESOURCES",
                        help="Check the installed binaries against local pins without network access")
    args = parser.parse_args()
    if args.verify_installed is not None:
        engines.verify(args.verify_installed.resolve(strict=True))
    else:
        print(report())
