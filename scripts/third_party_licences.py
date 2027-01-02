"""Collect the licence texts of every outside package in the desk's installers.

MIT, BSD, Apache and most other licences ask that their text goes with each
copy, so the installers carry what this writes. The packages are the ones
scripts/generate-sbom.py lists; the texts are the files in each package's own
source, and a text that many packages share is written once.
"""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
NAMES = ("licen", "copying", "notice", "unlicense")


def texts(source: Path) -> list[str]:
    """The licence files at the top of a package's source."""
    files = [path for path in sorted(source.iterdir()) if path.is_file() and path.name.lower().startswith(NAMES)]
    return [path.read_text(encoding="utf-8", errors="replace").strip() for path in files]


def render(packages: list[dict[str, Any]]) -> str:
    """Every package with its licence, then each text with the packages it covers."""
    found: dict[str, set[str]] = {}
    listed = []
    for package in packages:
        name = f"{package['name']} {package['version']}"
        listed.append(f"{name}: {package['license'] or 'see its licence below'} ({package['repository'] or 'crates.io'})")
        for text in texts(Path(package["manifest_path"]).parent):
            found.setdefault(text, set()).add(name)
    parts = ["FlintTrade is built from these packages:\n\n" + "\n".join(sorted(set(listed)))]
    for text, names in sorted(found.items(), key=lambda item: sorted(item[1])):
        parts.append("=" * 72 + "\n" + ", ".join(sorted(names)) + "\n\n" + text)
    return "\n\n".join(parts) + "\n"


def collect() -> str:
    spec = importlib.util.spec_from_file_location("generate_sbom", ROOT / "scripts" / "generate-sbom.py")
    assert spec is not None and spec.loader is not None
    sbom = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(sbom)
    packages: dict[str, dict[str, Any]] = {}
    for folder in sorted(set(sbom.PROGRAMS.values())):
        metadata = sbom.cargo_metadata(ROOT / folder)
        for program in (name for name, place in sbom.PROGRAMS.items() if place == folder):
            packages.update((package["id"], package) for package in sbom.compiled_in(metadata, program))
    return render(list(packages.values()))


if __name__ == "__main__":
    Path(sys.argv[1]).write_text(collect(), encoding="utf-8", newline="\n")
