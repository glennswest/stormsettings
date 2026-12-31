#!/usr/bin/env python3
"""Write the Settings binary's runtime crate licences for About Settings."""
import json
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parent.parent
metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-unknown-linux-gnu"], cwd=root))
packages = {package["id"]: package for package in metadata["packages"]}
nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
binary = next(pid for pid in metadata["workspace_members"] if packages[pid]["name"] == "stormsettings")
linked = set()
todo = [binary]
while todo:
    package_id = todo.pop()
    if package_id in linked:
        continue
    linked.add(package_id)
    todo.extend(dep["pkg"] for dep in nodes[package_id]["deps"] if any(kind["kind"] is None for kind in dep["dep_kinds"]))
lines = ["# Name, version and licence of Settings runtime crates (x86_64 Linux)."]
for package_id in sorted(linked, key=lambda pid: (packages[pid]["name"], packages[pid]["version"])):
    package = packages[package_id]
    lines.append("\t".join([package["name"], package["version"], package.get("license") or package.get("license_file") or "Unknown"]))
(root / "crates/stormsettings/third-party.txt").write_text("\n".join(lines) + "\n")
