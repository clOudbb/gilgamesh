"""Use PyPI for the shipped distribution. GitHub notes are supplemental."""

from datetime import datetime
import http.client
import re


def numbered(version):
    return tuple(map(int, version.split(".")))


TOPICS = {
    "Twitter": "Twitter saved profile sources and replies",
    "Pixiv": "Pixiv author filters",
    "Pawchive": "Pawchive media URLs",
    "archive": "archive skip and sync",
    "cookies": "session cookies",
    "filters": "saved filters",
    "EXTS_IMAGE": "image extension filters",
    "CLI": "CLI invocation and output",
}


def highlights(body):
    # Keep context for nested extractor bullets. Never emit upstream Markdown or commands.
    heading = section = ""
    changes = []
    for line in body.splitlines():
        if line.startswith("### "):
            section = heading = line[4:]
        elif line.startswith("- **") and line.endswith("**"):
            heading = line[4:-2]
        elif line.lstrip().startswith("- "):
            scope = heading if line[0].isspace() else section
            text = line.lstrip()[2:].split(" ([", 1)[0]
            text = re.sub(r"https?://\S+", "", f"{scope} - {text}")
            text = re.sub(r"[^a-zA-Z0-9 _.,/()'&+-]+", " ", text)
            changes.append(" ".join(text.split())[:140])
    selected = []
    for topic in TOPICS:
        matches = [s for s in changes if re.search(rf"\b{topic}\b", s, re.IGNORECASE)]
        selected.extend(matches[:3])
    return list(dict.fromkeys(selected or changes[:2]))[:8]


def check_updates(current, read):
    releases = read("https://pypi.org/pypi/gallery-dl/json")["releases"]
    if not isinstance(releases, dict):
        raise ValueError("Invalid release index")
    dates = {}
    for version, files in releases.items():
        if re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+", version):
            available = [f["upload_time_iso_8601"] for f in files if f["yanked"] is False]
            if available:
                dates[version] = datetime.fromisoformat(min(available)).date().isoformat()
    latest = max(dates, key=numbered)
    if numbered(latest) <= numbered(current):
        status = "Current" if numbered(latest) == numbered(current) else "Ahead of upstream"
        return latest, dates[latest], status, []

    try:
        entries = read("https://api.github.com/repos/mikf/gallery-dl/releases?per_page=30")
        bodies = {item["tag_name"]: item["body"] for item in entries if isinstance(item["body"], str)}
    except (OSError, http.client.HTTPException, ValueError, KeyError, TypeError):
        bodies = {}
    notes = ["Selected changes only. Review the linked notes and retest the affected features."]
    for version in sorted(dates, key=numbered, reverse=True):
        if numbered(version) <= numbered(current):
            break
        body = bodies.get("v" + version, "")
        matches = [hint for name, hint in TOPICS.items() if re.search(rf"\b{name}\b", body, re.IGNORECASE)]
        hint = "Retest " + ", ".join(matches) if matches else ("See release notes" if body else "Notes unavailable")
        notes.append(f"- [{version}](https://github.com/mikf/gallery-dl/releases/tag/v{version}) — {hint}")
        notes.extend(f"  - `{change}`" for change in highlights(body))
    return latest, dates[latest], "Update available", notes
