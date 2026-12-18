#!/usr/bin/env python3
"""Compile FlintTrade's hashed lock for the managed Unsloth Studio.

Upstream pins only minimum versions for much of Studio's Python stack and
publishes no hashes, so FlintTrade keeps its own lock: every PyPI package the
chat-only install ends up with, at one exact version, with the SHA-256 of
every file PyPI serves for it. The desk installs Studio with
``UV_EXCLUDE_NEWER`` set to the lock's date, reinstalls every locked package
with ``--require-hashes``, then compares ``uv pip freeze`` with the lock
(``crates/studio/src/lock.rs``).

The lock is compiled from the requirement files the pinned installer applies
for the chat-only (``--no-torch``) profile, gathered into two inputs:

- ``withdeps.in``: what the installer installs with dependencies.
- ``nodeps.in``: what it installs with ``--no-deps``.

Both are resolved under the installer's own ``constraints.txt``, and on Apple
Silicon under ``overrides-darwin-arm64.txt`` (the installer exports it as
``UV_OVERRIDE``). The no-deps set is resolved first and then constrains the
with-deps resolution, which is how the installed environment ends up as one
consistent set.

Usage::

    # Gather the inputs again from a checkout of the pinned commit.
    python3 scripts/compile_studio_lock.py --assemble /path/to/unsloth
    # Compile every lock with the pinned uv (or one, with --target).
    python3 scripts/compile_studio_lock.py --uv /path/to/uv

The uv version, the cutoff date and the Unsloth commit are read from
``crates/studio/src/pin.rs``, so the lock and the plan can never disagree.
The script refuses any uv but the pinned one.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
STUDIO = ROOT / "crates" / "studio"
LOCKS = STUDIO / "locks"
INPUTS = LOCKS / "inputs"
PIN_RS = STUDIO / "src" / "pin.rs"

PYTHON = "3.13"

# (uv's --python-platform, whether the installer sets UV_OVERRIDE there)
TARGETS = (
    ("x86_64-manylinux_2_28", False),
    ("aarch64-apple-darwin", True),
    # Windows on x86-64. install.ps1 exports no UV_OVERRIDE of its own there
    # (only on Windows on Arm), and the chat-only profile installs no PyTorch,
    # so no CUDA index is involved.
    ("x86_64-pc-windows-msvc", False),
)

# Installed from the checkout (editable) and from unsloth-zoo's git commit,
# never from PyPI, so they are left out of the lock.
FROM_SOURCE = {"unsloth", "unsloth-zoo"}

# Replaced by Diffusers main at a pinned commit (diffusers-main.txt), so the
# release must not be reinstalled over it.
REPLACED = {"diffusers"}

# install_python_stack.py's NO_TORCH_SKIP_PACKAGES at the pinned commit.
NO_TORCH_SKIP = {"torch-stoi", "timm", "torchcodec", "torch-c-dlpack-ext", "openai-whisper", "librosa"}

REQS = Path("studio") / "backend" / "requirements"
WITH_DEPS_SOURCES = (
    REQS / "extras.txt",
    REQS / "studio.txt",
    REQS / "single-env" / "data-designer-deps.txt",
    REQS / "diffusers-pin.txt",
)
NO_DEPS_SOURCES = (
    REQS / "no-torch-runtime.txt",
    REQS / "extras-no-deps.txt",
    REQS / "single-env" / "data-designer.txt",
)
COPIED = (
    REQS / "single-env" / "constraints.txt",
    REQS / "single-env" / "overrides-darwin-arm64.txt",
)


def normalise(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def read_pin(name: str) -> str:
    text = PIN_RS.read_text(encoding="utf-8")
    match = re.search(rf'pub const {name}: &str = "([^"]+)";', text)
    if not match:
        sys.exit(f"{name} is not in {PIN_RS}")
    return match.group(1)


def requirement_lines(path: Path) -> list[str]:
    lines = []
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split(" #", 1)[0].split("\t#", 1)[0].strip()
        if not line or line.startswith("#"):
            continue
        lines.append(line)
    return lines


def requirement_name(line: str) -> str:
    match = re.match(r"[A-Za-z0-9][A-Za-z0-9._-]*", line)
    if not match:
        sys.exit(f"cannot read the name in {line!r}")
    return normalise(match.group(0))


def exact_pins(path: Path) -> set[str]:
    """The names a requirements file pins with ``==``."""
    return {requirement_name(line) for line in requirement_lines(path) if "==" in line.split(";", 1)[0]}


def assemble(checkout: Path) -> None:
    """Write the inputs from a checkout of the pinned Unsloth commit."""
    head = subprocess.run(
        ["git", "-C", str(checkout), "rev-parse", "HEAD"], check=True, capture_output=True, text=True
    ).stdout.strip()
    commit = read_pin("UNSLOTH_COMMIT")
    if head != commit:
        sys.exit(f"{checkout} is at {head}, not the pinned {commit}")
    version = read_pin("UNSLOTH_VERSION")
    with_deps = ["pydantic"]
    for source in WITH_DEPS_SOURCES:
        with_deps += [line for line in requirement_lines(checkout / source) if requirement_name(line) not in NO_TORCH_SKIP]
    no_deps = []
    for source in NO_DEPS_SOURCES:
        no_deps += [line for line in requirement_lines(checkout / source) if requirement_name(line) not in NO_TORCH_SKIP]
    no_deps += [f"unsloth=={version}", f"unsloth-zoo=={version}"]
    note = f"# Gathered by scripts/compile_studio_lock.py --assemble from Unsloth {commit}.\n"
    INPUTS.mkdir(parents=True, exist_ok=True)
    (INPUTS / "withdeps.in").write_text(note + "\n".join(with_deps) + "\n", encoding="utf-8")
    (INPUTS / "nodeps.in").write_text(note + "\n".join(no_deps) + "\n", encoding="utf-8")
    for source in COPIED:
        (INPUTS / source.name).write_bytes((checkout / source).read_bytes())


def check_uv(uv: str, wanted: str) -> None:
    out = subprocess.run([uv, "--version"], check=True, capture_output=True, text=True).stdout.split()
    if len(out) < 2 or out[0] != "uv" or out[1] != wanted:
        sys.exit(f"{uv} is {' '.join(out)}, not the pinned uv {wanted}")


def compile_(uv: str, target: str, overrides: bool, cutoff: str, args: list[str]) -> str:
    cmd = [
        uv,
        "pip",
        "compile",
        "--no-config",
        "--quiet",
        "--no-header",
        "--no-annotate",
        "--index-url",
        "https://pypi.org/simple",
        "--python-version",
        PYTHON,
        "--python-platform",
        target,
        "--exclude-newer",
        cutoff,
        "-c",
        str(INPUTS / "constraints.txt"),
    ]
    if overrides:
        cmd += ["--overrides", str(INPUTS / "overrides-darwin-arm64.txt")]
    result = subprocess.run(cmd + args, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"{target}: uv pip compile failed:\n{result.stderr}")
    return result.stdout


def hashed_blocks(text: str) -> dict[str, tuple[str, str]]:
    """Each ``name==version`` block of a hashed compile, by normalised name."""
    blocks: dict[str, tuple[str, str]] = {}
    current: list[str] = []

    def flush() -> None:
        if not current:
            return
        head = current[0]
        match = re.match(r"([A-Za-z0-9][A-Za-z0-9._-]*)==(\S+) \\$", head)
        if not match:
            sys.exit(f"not a pinned, hashed requirement: {head!r}")
        name = normalise(match.group(1))
        body = "\n".join(current)
        blocks[name] = (match.group(2), body)
        current.clear()

    for line in text.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if line.startswith(" "):
            current.append(line)
        else:
            flush()
            current.append(line)
    flush()
    return blocks


def compile_target(uv: str, target: str, overrides: bool, cutoff: str, header: str) -> str:
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        pins = compile_(uv, target, overrides, cutoff, ["--no-deps", str(INPUTS / "nodeps.in")])
        no_deps = [line for line in pins.splitlines() if line.strip() and not line.startswith("#")]
        no_deps = [line for line in no_deps if requirement_name(line) not in FROM_SOURCE]
        # A package the with-deps files pin exactly is installed again at that pin by a later
        # step (no-torch-runtime.txt goes in before studio.txt), so its no-deps pin does not last.
        exact = exact_pins(INPUTS / "withdeps.in")
        no_deps = [line for line in no_deps if requirement_name(line) not in exact]
        pin_file = work / "nodeps-pins.txt"
        pin_file.write_text("\n".join(no_deps) + "\n", encoding="utf-8")
        with_deps = hashed_blocks(
            compile_(uv, target, overrides, cutoff, ["--generate-hashes", "-c", str(pin_file), str(INPUTS / "withdeps.in")])
        )
        only_no_deps = [line for line in no_deps if requirement_name(line) not in with_deps]
        extra_file = work / "nodeps-only.txt"
        extra_file.write_text("\n".join(only_no_deps) + "\n", encoding="utf-8")
        extra = hashed_blocks(
            compile_(uv, target, overrides, cutoff, ["--no-deps", "--generate-hashes", str(extra_file)])
        )
    for name, (version, _) in extra.items():
        if name in with_deps and with_deps[name][0] != version:
            sys.exit(f"{target}: {name} resolved to {with_deps[name][0]} and {version}")
    merged = {**extra, **with_deps}
    for name in FROM_SOURCE | REPLACED:
        merged.pop(name, None)
    for line in no_deps:
        name = requirement_name(line)
        if name in REPLACED:
            continue
        if name not in merged or f"=={merged[name][0]}" not in line:
            sys.exit(f"{target}: the no-deps pin {line!r} is not in the lock")
    body = "\n".join(merged[name][1] for name in sorted(merged))
    return header + body + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--uv", default="uv", help="the uv to compile with (must be the pinned version)")
    parser.add_argument("--assemble", type=Path, metavar="UNSLOTH", help="gather the inputs from this checkout first")
    parser.add_argument("--assemble-only", action="store_true", help="gather the inputs and stop")
    parser.add_argument(
        "--target",
        action="append",
        choices=[target for target, _ in TARGETS],
        help="compile only this target (repeatable; default: every target)",
    )
    options = parser.parse_args()

    if options.assemble:
        assemble(options.assemble)
        if options.assemble_only:
            return
    uv_version = read_pin("STUDIO_LOCK_UV_VERSION")
    cutoff = read_pin("STUDIO_LOCK_EXCLUDE_NEWER")
    commit = read_pin("UNSLOTH_COMMIT")
    version = read_pin("UNSLOTH_VERSION")
    check_uv(options.uv, uv_version)
    for target, overrides in TARGETS:
        if options.target and target not in options.target:
            continue
        header = (
            "# FlintTrade's hashed lock for the managed Unsloth Studio, chat-only profile.\n"
            "# Generated by scripts/compile_studio_lock.py from crates/studio/locks/inputs; do not edit.\n"
            f"# unsloth: {version} ({commit})\n"
            f"# target: {target}\n"
            f"# python: {PYTHON}\n"
            f"# uv: {uv_version}\n"
            f"# exclude-newer: {cutoff}\n"
        )
        lock = compile_target(options.uv, target, overrides, cutoff, header)
        (LOCKS / f"{target}.txt").write_text(lock, encoding="utf-8")
        print(f"{target}: {lock.count('==')} packages")


if __name__ == "__main__":
    main()
