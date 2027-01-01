#!/usr/bin/env python3
"""List every outside package in the desk's installers, as CycloneDX 1.5.

The installers hold three programs: the desk, its engine and the program that
tests strategies. This lists every Rust package compiled into any of them, on
any of the systems, with its version, licence and checksum. It reads the
committed lockfiles through ``cargo metadata --locked``, so the same commit
always gives the same list. Packages used only to build or test are left out,
and so are the system libraries that the AppImage carries from Ubuntu.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tomllib
import uuid
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
# Each program in apps/desk/packaging/installers.toml, and its workspace.
PROGRAMS = {"flinttrade-desk": "apps/desk", "flinttrade-host": ".", "flinttrade-script": "."}


def cargo_metadata(folder: Path) -> dict[str, Any]:
    """What cargo says about a workspace, every system included."""
    done = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=folder, check=True, stdout=subprocess.PIPE
    )
    metadata: dict[str, Any] = json.loads(done.stdout)
    return metadata


def checksums(lockfile: str) -> dict[tuple[str, str], str]:
    """The SHA-256 of each downloaded package, by name and version."""
    return {
        (package["name"], package["version"]): package["checksum"]
        for package in tomllib.loads(lockfile)["package"]
        if "checksum" in package
    }


def compiled_in(metadata: dict[str, Any], program: str) -> list[dict[str, Any]]:
    """The outside packages that *program* is made of."""
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    roots = [
        package["id"]
        for package in packages.values()
        if package["source"] is None
        and any(target["name"] == program and "bin" in target["kind"] for target in package["targets"])
    ]
    if len(roots) != 1:
        raise ValueError(f"expected one package that makes {program}, found {len(roots)}")
    seen, waiting = set(roots), list(roots)
    while waiting:
        for dependency in nodes[waiting.pop()]["deps"]:
            # No kind is an ordinary dependency; the others are "build" and "dev".
            if dependency["pkg"] not in seen and any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                seen.add(dependency["pkg"])
                waiting.append(dependency["pkg"])
    return [packages[name] for name in seen if packages[name]["source"] is not None]


def component(package: dict[str, Any], sums: dict[tuple[str, str], str]) -> dict[str, Any]:
    """One package, as CycloneDX writes it."""
    name, version = package["name"], package["version"]
    purl = f"pkg:cargo/{name}@{version}"
    if package["source"].startswith("git+"):
        purl += f"?vcs_url={package['source']}"
    entry: dict[str, Any] = {"type": "library", "bom-ref": purl, "name": name, "version": version, "purl": purl}
    if package["license"]:
        # An old way to write OR.
        entry["licenses"] = [{"expression": package["license"].replace("/", " OR ")}]
    if (name, version) in sums:
        entry["hashes"] = [{"alg": "SHA-256", "content": sums[name, version]}]
    return entry


def render_sbom() -> str:
    """The whole list as text."""
    version = (ROOT / "VERSION").read_text(encoding="utf-8").strip().removeprefix("v")
    components: dict[str, dict[str, Any]] = {}
    used_by: dict[str, set[str]] = {}
    for folder in sorted(set(PROGRAMS.values())):
        metadata = cargo_metadata(ROOT / folder)
        sums = checksums((ROOT / folder / "Cargo.lock").read_text(encoding="utf-8"))
        for program in sorted(name for name, place in PROGRAMS.items() if place == folder):
            for package in compiled_in(metadata, program):
                entry = component(package, sums)
                components[entry["bom-ref"]] = entry
                used_by.setdefault(entry["bom-ref"], set()).add(program)
    for ref, programs in used_by.items():
        components[ref]["properties"] = [{"name": "flinttrade:program", "value": name} for name in sorted(programs)]
    listed = [components[ref] for ref in sorted(components)]
    document = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        # The same list always has the same number.
        "serialNumber": f"urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, version + json.dumps(listed, sort_keys=True))}",
        "version": 1,
        "metadata": {"component": {"type": "application", "name": "FlintTrade Desk", "version": version}},
        "components": listed,
    }
    return json.dumps(document, indent=2) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--output", default="sbom.json", help="the file to write; '-' prints it")
    parser.add_argument("--check", action="store_true", help="exit 1 if the file is missing or out of date")
    args = parser.parse_args()
    rendered = render_sbom()
    if args.output == "-":
        print(rendered, end="")
        return 0
    output = Path(args.output)
    if args.check:
        if output.exists() and output.read_text(encoding="utf-8") == rendered:
            print(f"{output} up to date")
            return 0
        print(f"{output} is missing or out of date")
        return 1
    output.write_text(rendered, encoding="utf-8", newline="\n")
    print(f"{output}: {rendered.count('"bom-ref"')} packages")
    return 0


if __name__ == "__main__":
    sys.exit(main())
