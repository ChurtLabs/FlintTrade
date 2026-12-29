"""Number the order rule and charge tables, or pack them for publishing.

Usage:
    python scripts/rule_files.py --number
    python scripts/rule_files.py --pack rules.json

Every published set of tables has a number that only grows, so an old set can
never pass as a new one. ``--number`` gives the tables the next number when
they have changed since the last; run it after changing a table and commit the
result. ``--pack`` writes the tables and their number as one file.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path
from typing import Any

TABLES = Path(__file__).resolve().parents[1] / "crates" / "core" / "data" / "orders"
NUMBER = "set.json"


def tables(folder: Path) -> dict[str, str]:
    """Every table's text, by file name."""
    return {
        path.name: path.read_bytes().decode("utf-8") for path in sorted(folder.glob("*.json")) if path.name != NUMBER
    }


def digest(files: dict[str, str]) -> str:
    """One SHA-256 over all the tables."""
    return hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()


def current(folder: Path) -> dict[str, Any]:
    """The number and the digest of the tables it was given for."""
    number: dict[str, Any] = json.loads((folder / NUMBER).read_text(encoding="utf-8"))
    return number


def renumber(folder: Path) -> bool:
    """Give changed tables the next number. Says whether they had changed."""
    now, last = digest(tables(folder)), current(folder)
    if now == last["sha256"]:
        return False
    text = json.dumps({"number": last["number"] + 1, "sha256": now}, indent=1) + "\n"
    (folder / NUMBER).write_text(text, encoding="utf-8", newline="\n")
    return True


def pack(folder: Path) -> str:
    """The tables and their number as one file.

    Raises:
        ValueError: The tables changed and were not given a new number.
    """
    files, last = tables(folder), current(folder)
    if digest(files) != last["sha256"]:
        raise ValueError("the tables have changed: run python scripts/rule_files.py --number")
    return json.dumps({"number": last["number"], "files": files}, indent=1, sort_keys=True, ensure_ascii=False) + "\n"


def main(argv: list[str] | None = None) -> int:
    """Run the command."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    what = parser.add_mutually_exclusive_group(required=True)
    what.add_argument("--number", action="store_true", help="give changed tables the next number")
    what.add_argument("--pack", type=Path, help="write the tables as one file here")
    args = parser.parse_args(argv)
    if args.number:
        print("numbered" if renumber(TABLES) else "nothing changed")
        return 0
    try:
        args.pack.write_text(pack(TABLES), encoding="utf-8", newline="\n")
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
