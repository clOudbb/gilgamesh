"""Sign the stable release assets and produce two Sparkle feeds on macOS."""
import argparse
import base64
import hashlib
import html
import json
import os
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET

import update_sdk as sdk


NS = "http://www.andymatuschak.org/xml-namespaces/sparkle"
ET.register_namespace("sparkle", NS)


def validate_tag(tag):
    if tag != "v" + sdk.VERSION:
        raise ValueError("The release tag must match the Cargo package version")


def run_tool(tool, key, *args):
    # Never put the private seed in argv, files or the child environment.
    result = subprocess.run([tool, "--ed-key-file", "-", *args], input=key,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    return result.stdout.decode().strip()


def derive_public_key(seed):
    swift = """
    import CryptoKit
    import Foundation
    let seed = FileHandle.standardInput.readDataToEndOfFile()
    let key = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
    print(key.publicKey.rawRepresentation.base64EncodedString())
    """
    return subprocess.check_output(["swift", "-e", swift], input=seed).decode().strip()


def feed(asset, signature, mac):
    rss = ET.Element("rss", version="2.0")
    channel = ET.SubElement(rss, "channel")
    ET.SubElement(channel, "title").text = "Gilgamesh"
    if mac:
        ET.SubElement(channel, f"{{{NS}}}bundleIdentifier").text = sdk.BUNDLE_ID
    item = ET.SubElement(channel, "item")
    ET.SubElement(item, "title").text = f"Gilgamesh {sdk.VERSION}"
    ET.SubElement(item, f"{{{NS}}}version").text = sdk.VERSION
    ET.SubElement(item, f"{{{NS}}}shortVersionString").text = sdk.VERSION
    if mac:
        ET.SubElement(item, f"{{{NS}}}minimumSystemVersion").text = "12.0"
    notes = (sdk.ROOT / "CHANGELOG.md").read_text(encoding="utf8").split("\n## ")[1]
    ET.SubElement(item, "description").text = "<p>" + "<br/>".join(
        html.escape(s.lstrip("# ")) for s in notes.splitlines()[1:] if s) + "</p>"
    enclosure = ET.SubElement(item, "enclosure",
                              url=f"{sdk.RELEASES}/download/v{sdk.VERSION}/{asset.name}",
                              length=str(asset.stat().st_size), type="application/octet-stream")
    enclosure.set(f"{{{NS}}}edSignature", signature)
    ET.indent(rss)
    return ET.ElementTree(rss)


def validate_builds(directory, key):
    builds = {"build-macos.json": True, "build-windows.json": False}
    names = {sdk.DMG, sdk.SETUP, sdk.PORTABLE}
    if {f.name for f in directory.iterdir()} != names | builds.keys():
        raise ValueError("Expected both build manifests and three versioned packages")
    for name, mac in builds.items():
        expected = json.loads((directory / name).read_bytes())
        if expected != sdk.manifest(directory, key, mac):
            raise ValueError(f"Package identity or checksum differs from {name}")
    return names


def sign(directory, tag, tool, key):
    validate_tag(tag)
    seed = base64.b64decode(key, validate=True)
    if len(seed) != 32 or derive_public_key(seed) != sdk.public_key():
        raise ValueError("Signing key does not match the embedded public key")
    names = validate_builds(directory, sdk.public_key())
    for name, xml, mac in [(sdk.DMG, sdk.MAC_FEED, True), (sdk.SETUP, sdk.WIN_FEED, False)]:
        asset = directory / name
        signature = run_tool(tool, key, "-p", asset)
        run_tool(tool, key, "--verify", asset, signature)
        path = directory / xml
        feed(asset, signature, mac).write(path, encoding="utf-8", xml_declaration=True)
        if mac:
            run_tool(tool, key, path)
            run_tool(tool, key, "--verify", path)
    with (directory / "SHA256SUMS").open("w", encoding="utf8") as out:
        for name in sorted(names):
            with (directory / name).open("rb") as f:
                print(hashlib.file_digest(f, "sha256").hexdigest(), name, sep="  ", file=out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("tag")
    args = parser.parse_args()
    private = os.environ.pop("GILGAMESH_UPDATE_PRIVATE_KEY").strip().encode("ascii")
    with tempfile.TemporaryDirectory() as tmp:
        kit = sdk.prepare_sdk(Path(tmp) / "sdk", True)
        sign(args.directory, args.tag, kit / "bin/sign_update", private)
