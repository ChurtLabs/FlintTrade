"""Look for keys in the repository's files, and name only where they are."""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KEYS = {
    "a private key": re.compile(rb"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
    "an OpenAI or Anthropic key": re.compile(rb"\bsk-(?!unsloth-)[A-Za-z0-9_-]{20,}"),
    "an Unsloth Studio key": re.compile(rb"\bsk-unsloth-[0-9a-f]{32}"),
    "a GitHub token": re.compile(rb"\b(?:gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{40,})"),
    "an AWS key": re.compile(rb"\bAKIA[0-9A-Z]{16}\b"),
    "a Google key": re.compile(rb"\bAIza[0-9A-Za-z_-]{35}"),
    "a signed token": re.compile(rb"\beyJ[A-Za-z0-9_-]{15,}\.eyJ[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}"),
}

# Made-up keys that tests use.
PRETEND = (
    b"0123456789abcdef0123456789abcdef",
    b"fedcba9876543210fedcba9876543210",
    b"eyJzdWIiOiJvcGVyYXRvciIsImlhdCI6MTcw",
)


def found(text: bytes) -> list[tuple[int, str]]:
    """Each line that holds a key, with the kind of key."""
    return [
        (number, kind)
        for number, line in enumerate(text.splitlines(), 1)
        for kind, pattern in KEYS.items()
        if pattern.search(line) and not any(pretend in line for pretend in PRETEND)
    ]


def main() -> int:
    listed = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
        cwd=ROOT, capture_output=True, check=True,
    ).stdout
    failed = False
    for name in filter(None, listed.decode().split("\0")):
        path = ROOT / name
        if not path.is_file():
            continue
        for number, kind in found(path.read_bytes()):
            print(f"{name}:{number}: looks like {kind}")
            failed = True
    print("Found something that looks like a key." if failed else "No keys found.")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
