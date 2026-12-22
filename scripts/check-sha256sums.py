#!/usr/bin/env python3
"""Check (or write) the SHA256SUMS.txt that sits beside the desk's installers.

``SHA256SUMS.txt`` uses ``sha256sum``'s own format, one line per artefact:
``<64 lower-case hex digits>  <file name>``. The check passes only when

* every line is well formed and names a plain file name in the same folder
  (no folders, no ``..``), each name once;
* every named file exists and its SHA-256 matches the line;
* every other file in the folder is listed, so an artefact cannot be added
  or swapped next to the sums without failing.

Usage::

    python3 scripts/check-sha256sums.py DIR            # check DIR/SHA256SUMS.txt
    python3 scripts/check-sha256sums.py DIR --write    # write it, then check it

On a computer that has ``sha256sum`` the same file also checks with
``sha256sum --check SHA256SUMS.txt`` inside DIR. Stdlib only.
"""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
from pathlib import Path

SUMS_NAME = "SHA256SUMS.txt"
# sha256sum writes two spaces (text mode) or a space and an asterisk (binary
# mode) between the digest and the name; accept both when reading.
_LINE = re.compile(r"^(?P<digest>[0-9a-f]{64}) (?:\*| )(?P<name>[^\r\n]+)$")


def sha256_of(path: Path) -> str:
    """The SHA-256 of *path*'s bytes, as lower-case hex."""
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def artefacts(folder: Path) -> list[Path]:
    """Every regular file in *folder* except the sums file, by name."""
    return sorted(
        (path for path in folder.iterdir() if path.is_file() and path.name != SUMS_NAME),
        key=lambda path: path.name,
    )


def render_sums(folder: Path) -> str:
    """The SHA256SUMS.txt text for every artefact in *folder*."""
    files = artefacts(folder)
    if not files:
        raise ValueError(f"{folder} holds no artefacts to sum")
    return "".join(f"{sha256_of(path)}  {path.name}\n" for path in files)


def write_sums(folder: Path) -> Path:
    """Write *folder*/SHA256SUMS.txt over every artefact in it."""
    target = folder / SUMS_NAME
    target.write_text(render_sums(folder), encoding="utf-8", newline="\n")
    return target


def _plain_name(name: str) -> bool:
    return (
        name not in {"", ".", ".."}
        and "/" not in name
        and "\\" not in name
        and name == name.strip()
        and name != SUMS_NAME
    )


def check_sums(folder: Path) -> list[str]:
    """Problems with *folder*/SHA256SUMS.txt; an empty list means it matches."""
    sums_path = folder / SUMS_NAME
    if not sums_path.is_file():
        return [f"{SUMS_NAME} is missing from {folder}"]
    problems: list[str] = []
    listed: dict[str, str] = {}
    text = sums_path.read_text(encoding="utf-8")
    for number, line in enumerate(text.splitlines(), start=1):
        if not line.strip():
            continue
        match = _LINE.match(line)
        if not match:
            problems.append(f"line {number} is not '<sha256>  <file name>'")
            continue
        name = match.group("name")
        if not _plain_name(name):
            problems.append(f"line {number} names {name!r}, which is not a plain file name")
            continue
        if name in listed:
            problems.append(f"{name} is listed more than once")
            continue
        listed[name] = match.group("digest")
    if not listed and not problems:
        problems.append(f"{SUMS_NAME} lists no artefacts")
    for name, expected in listed.items():
        path = folder / name
        if not path.is_file():
            problems.append(f"{name} is listed but missing")
        elif sha256_of(path) != expected:
            problems.append(f"{name} does not match its SHA-256")
    for path in artefacts(folder):
        if path.name not in listed:
            problems.append(f"{path.name} is not listed in {SUMS_NAME}")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=Path, help="the folder that holds the artefacts")
    parser.add_argument("--write", action="store_true", help=f"write {SUMS_NAME} first")
    args = parser.parse_args(argv)
    folder: Path = args.folder
    if not folder.is_dir():
        print(f"{folder} is not a folder", file=sys.stderr)
        return 1
    if args.write:
        try:
            write_sums(folder)
        except ValueError as error:
            print(str(error), file=sys.stderr)
            return 1
    problems = check_sums(folder)
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        return 1
    count = len(artefacts(folder))
    print(f"{SUMS_NAME} matches all {count} artefact(s) in {folder}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
