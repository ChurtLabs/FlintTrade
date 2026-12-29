"""Record and select the prebuilt Rust extensions that ship with the desktop shell.

FlintTrade's Python backend imports two Rust extensions built with maturin:
``flinttrade-ticks`` (module ``tick_engine``) and ``flinttrade-native`` (module
``flinttrade_native``). A user's machine has no Rust compiler, so the desktop
release workflow builds one abi3 wheel of each for the shell's platform and
ships them beside the bootstrap resources, in ``native-wheels/``.

The shell checks out exactly the FlintTrade commit it was built from
(``source-ref.json``), and release CI builds the wheels from that same commit.
Each wheel is bound to a digest of the Rust and Python inputs it was built from,
and the bootstrap installs it only when the checkout's inputs give the same
digest, so a wheel never runs against sources it was not built from. Because the
source is pinned, a digest that does not match means the install is broken, and
the bootstrap stops rather than starting the backend without the extensions.

Subcommands:

``manifest``  (release CI) write ``manifest.json`` for the wheels in a directory.
``select``    (bootstrap) print the verified wheel paths to install, one per line.
``check``     (bootstrap) import every module whose wheel ``select`` would install.

Exit status: 0 success, 2 a manifest or wheel failed verification, 3 a wheel was
built from other sources than the checkout (both stop the bootstrap), 64 usage
error.

Deliberately carries NO shebang and stays non-executable: every caller spawns it
with an explicit interpreter (the staged virtual environment's Python with
``-I -S``, or CI's Python).
"""

from __future__ import annotations

import argparse
import hashlib
import importlib
import json
import os
import re
import stat
import sys
from pathlib import Path, PurePosixPath

SCHEMA_VERSION = 1
MANIFEST_NAME = "manifest.json"

# Every input that can change what a wheel contains. Directories are walked in
# full; build output and caches are left out. Keep this list in step with the
# crates each package builds from (tests/test_native_wheels.py checks it).
PACKAGES: dict[str, dict[str, object]] = {
    "flinttrade-ticks": {
        "module": "tick_engine",
        "inputs": (
            ".cargo/config.toml",
            "Cargo.lock",
            "Cargo.toml",
            "crates/backtest/Cargo.toml",
            "crates/backtest/playbooks",
            "crates/backtest/src",
            "crates/backtest-py",
            "crates/core/Cargo.toml",
            "crates/core/data",
            "crates/core/src",
            "crates/strategy/Cargo.toml",
            "crates/strategy/src",
            "packages/core/ticks/pyproject.toml",
            "packages/core/ticks/python",
            "rust-toolchain.toml",
        ),
    },
    "flinttrade-native": {
        "module": "flinttrade_native",
        "inputs": (
            ".cargo/config.toml",
            "Cargo.lock",
            "Cargo.toml",
            "crates/automation/Cargo.toml",
            "crates/automation/src",
            "crates/core/Cargo.toml",
            "crates/core/data",
            "crates/core/src",
            "crates/models/Cargo.toml",
            "crates/models/src",
            "crates/py",
            "crates/store/Cargo.toml",
            "crates/store/schemas",
            "crates/store/src",
            "crates/strategy/Cargo.toml",
            "crates/strategy/src",
            "crates/view/Cargo.toml",
            "crates/view/src",
            "packages/core/native/pyproject.toml",
            "packages/core/native/python",
            "rust-toolchain.toml",
        ),
    },
}

_SKIPPED_DIRECTORIES = {"__pycache__", "target", ".pytest_cache"}
# Compiled extensions that an editable build leaves inside python/; never inputs.
_SKIPPED_SUFFIXES = {".pyc", ".pyo", ".so", ".pyd", ".dylib", ".dll"}
_DIGEST = re.compile(r"^[0-9a-f]{64}$")


class VerificationError(Exception):
    """A manifest or wheel is not what the release recorded."""


class SourceMismatchError(Exception):
    """A wheel was built from other Rust sources than the checkout it would run with."""


SOURCE_MISMATCH_MESSAGE = (
    "this FlintTrade install is broken: its prebuilt Rust extensions were built from other sources "
    "than the FlintTrade release it runs. Reinstall the FlintTrade app."
)


def _normalised_bytes(path: Path) -> bytes:
    # Git may check text out with CRLF on Windows; the inputs are text, and the
    # compiler treats both line endings alike.
    return path.read_bytes().replace(b"\r\n", b"\n")


def _input_files(root: Path, entry: str) -> list[tuple[str, Path]]:
    target = root / PurePosixPath(entry)
    try:
        metadata = target.lstat()
    except FileNotFoundError as error:
        raise VerificationError(f"native build input is missing from the checkout: {entry}") from error
    if stat.S_ISLNK(metadata.st_mode):
        raise VerificationError(f"native build input is a link: {entry}")
    if stat.S_ISREG(metadata.st_mode):
        return [(entry, target)]
    if not stat.S_ISDIR(metadata.st_mode):
        raise VerificationError(f"native build input is not a file or directory: {entry}")
    files: list[tuple[str, Path]] = []
    for directory, directories, names in os.walk(target):
        directories[:] = sorted(name for name in directories if name not in _SKIPPED_DIRECTORIES)
        for name in sorted(names):
            path = Path(directory) / name
            if path.suffix in _SKIPPED_SUFFIXES:
                continue
            metadata = path.lstat()
            relative = path.relative_to(root).as_posix()
            if not stat.S_ISREG(metadata.st_mode):
                raise VerificationError(f"native build input is not an ordinary file: {relative}")
            files.append((relative, path))
    return files


def inputs_digest(root: Path, package: str) -> str:
    """Return the SHA-256 digest of one package's native build inputs under ``root``."""
    inputs = PACKAGES[package]["inputs"]
    assert isinstance(inputs, tuple)
    entries: dict[str, Path] = {}
    for entry in inputs:
        for relative, path in _input_files(root, entry):
            entries[relative] = path
    digest = hashlib.sha256()
    for relative in sorted(entries):
        content = hashlib.sha256(_normalised_bytes(entries[relative])).hexdigest()
        digest.update(f"{relative}\0{content}\n".encode())
    return digest.hexdigest()


def _file_sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def _distribution_prefix(package: str) -> str:
    return package.replace("-", "_") + "-"


def write_manifest(source_root: Path, wheel_directory: Path, platform: str) -> dict[str, object]:
    """Describe the wheels in ``wheel_directory`` and write its manifest."""
    entries = []
    for package, details in PACKAGES.items():
        prefix = _distribution_prefix(package)
        matches = sorted(
            path
            for path in wheel_directory.iterdir()
            if path.name.startswith(prefix) and path.name.endswith(".whl") and path.is_file()
        )
        if len(matches) != 1:
            raise VerificationError(f"expected exactly one {package} wheel in {wheel_directory}, found {len(matches)}")
        entries.append(
            {
                "name": package,
                "module": details["module"],
                "inputsDigest": inputs_digest(source_root, package),
                "file": matches[0].name,
                "sha256": _file_sha256(matches[0]),
            }
        )
    manifest = {"schemaVersion": SCHEMA_VERSION, "platform": platform, "packages": entries}
    (wheel_directory / MANIFEST_NAME).write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return manifest


def _load_manifest(path: Path) -> list[dict[str, str]]:
    try:
        metadata = path.lstat()
    except FileNotFoundError as error:
        raise VerificationError("the native wheel manifest is missing") from error
    if not stat.S_ISREG(metadata.st_mode):
        raise VerificationError("the native wheel manifest is not an ordinary file")
    try:
        manifest = json.loads(path.read_text(encoding="utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise VerificationError("the native wheel manifest is not valid JSON") from error
    if not isinstance(manifest, dict) or manifest.get("schemaVersion") != SCHEMA_VERSION:
        raise VerificationError("the native wheel manifest has an unsupported schema")
    packages = manifest.get("packages")
    if not isinstance(packages, list) or sorted(
        entry.get("name") for entry in packages if isinstance(entry, dict)
    ) != sorted(PACKAGES):
        raise VerificationError("the native wheel manifest does not list exactly the supported packages")
    checked: list[dict[str, str]] = []
    for entry in packages:
        name = entry["name"]
        module = entry.get("module")
        file_name = entry.get("file")
        if module != PACKAGES[name]["module"]:
            raise VerificationError(f"{name}: the manifest names the wrong module")
        if (
            not isinstance(file_name, str)
            or not file_name.startswith(_distribution_prefix(name))
            or not file_name.endswith(".whl")
            or "/" in file_name
            or "\\" in file_name
        ):
            raise VerificationError(f"{name}: the manifest names an unexpected file")
        for key in ("inputsDigest", "sha256"):
            value = entry.get(key)
            if not isinstance(value, str) or not _DIGEST.fullmatch(value):
                raise VerificationError(f"{name}: the manifest {key} is not a SHA-256 digest")
        checked.append({key: entry[key] for key in ("name", "module", "file", "inputsDigest", "sha256")})
    return checked


def select(manifest_path: Path, source_root: Path) -> list[tuple[dict[str, str], Path]]:
    """Return every verified wheel; each must be built from the checkout under ``source_root``."""
    selected: list[tuple[dict[str, str], Path]] = []
    mismatched: list[str] = []
    for entry in _load_manifest(manifest_path):
        wheel = manifest_path.parent / entry["file"]
        try:
            metadata = wheel.lstat()
        except FileNotFoundError as error:
            raise VerificationError(f"{entry['name']}: the bundled wheel is missing") from error
        if not stat.S_ISREG(metadata.st_mode):
            raise VerificationError(f"{entry['name']}: the bundled wheel is not an ordinary file")
        if _file_sha256(wheel) != entry["sha256"]:
            raise VerificationError(f"{entry['name']}: the bundled wheel does not match its recorded SHA-256")
        if inputs_digest(source_root, entry["name"]) != entry["inputsDigest"]:
            mismatched.append(entry["name"])
            continue
        selected.append((entry, wheel))
    if mismatched:
        raise SourceMismatchError(", ".join(mismatched))
    return selected


def _main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    manifest = commands.add_parser("manifest")
    manifest.add_argument("--source-root", type=Path, required=True)
    manifest.add_argument("--wheel-dir", type=Path, required=True)
    manifest.add_argument("--platform", required=True)
    for name in ("select", "check"):
        command = commands.add_parser(name)
        command.add_argument("--manifest", type=Path, required=True)
        command.add_argument("--source-root", type=Path, required=True)
    try:
        arguments = parser.parse_args(argv)
    except SystemExit as error:
        return 0 if error.code == 0 else 64

    try:
        if arguments.command == "manifest":
            write_manifest(arguments.source_root, arguments.wheel_dir, arguments.platform)
            return 0
        chosen = select(arguments.manifest, arguments.source_root)
    except VerificationError as error:
        print(f"native wheel verification failed: {error}", file=sys.stderr)
        return 2
    except SourceMismatchError as error:
        print(f"native wheel source mismatch ({error}): {SOURCE_MISMATCH_MESSAGE}", file=sys.stderr)
        return 3
    if arguments.command == "select":
        for _entry, wheel in chosen:
            print(wheel.resolve())
        return 0
    for entry, _wheel in chosen:
        try:
            importlib.import_module(entry["module"])
        except ImportError as error:
            print(f"{entry['name']}: the installed extension does not import: {error}", file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(_main(sys.argv[1:]))
