#!/usr/bin/env python3
"""Write resolved Rust packages' licence names for About Settings."""
import json
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parent.parent
metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1"], cwd=root))
packages = {package["id"]: package for package in metadata["packages"]}
linked = set()
for node in metadata["resolve"]["nodes"]:
    linked.add(node["id"])
lines = ["# Name, version and licence of Rust packages resolved for Settings."]
for package_id in sorted(linked, key=lambda pid: (packages[pid]["name"], packages[pid]["version"])):
    package = packages[package_id]
    lines.append("\t".join([package["name"], package["version"], package.get("license") or package.get("license_file") or "Unknown"]))
(root / "crates/stormsettings/third-party.txt").write_text("\n".join(lines) + "\n")
