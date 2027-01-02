#!/usr/bin/env python3
"""Build the desk's unsigned installers for this computer and write SHA256SUMS.txt.

The release version comes from ``VERSION`` (``X.Y.Z``), the repository's one
version source; the desk's crates stay at 0.0.0 like every other crate. The
cargo-packager settings are in ``apps/desk/packaging/installers.toml``.

This builds the desk, the engine it starts (``flinttrade-host``) and the
program that tests Python strategies (``flinttrade-script``) once in
release mode (``--locked``). For each format it then runs ``cargo packager``
(pinned to 0.11.8, see ``PACKAGER_VERSION``) into a fresh folder, and copies the one installer it makes to the output folder
under its canonical name::

    FlintTrade-Desk-<version>-linux-x64.deb
    FlintTrade-Desk-<version>-linux-x64.AppImage
    FlintTrade-Desk-<version>-win-x64-setup.exe
    FlintTrade-Desk-<version>-mac-arm64.dmg
    FlintTrade-Desk-<version>-mac-x64.dmg

Then it writes ``SHA256SUMS.txt`` over every file in the output folder and
checks it (``scripts/check-sha256sums.py``). Nothing is signed: no identity,
certificate or key is read or passed.

Usage::

    python3 scripts/build-desk-installers.py                       # this computer's formats
    scripts/build-linux-installers.sh                              # Linux, for older systems too
    python3 scripts/build-desk-installers.py --formats deb,appimage --out dist-desk
    python3 scripts/build-desk-installers.py --target x86_64-apple-darwin --formats dmg

See docs/INSTALL.md. Stdlib only, but for
``tomli`` on a Python older than 3.11.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10, on Ubuntu 22.04
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[1]
DESK = ROOT / "apps" / "desk"
CONFIG = DESK / "packaging" / "installers.toml"
VERSION_FILE = ROOT / "VERSION"
BINARY = "flinttrade-desk"
# The engine, from the root workspace. The desk starts it from beside itself.
ENGINE = "flinttrade-host"
# What tests a Python strategy, from the root workspace too. The engine starts
# it from beside itself.
TESTER = "flinttrade-script"
ARTEFACT_PREFIX = "FlintTrade-Desk"
# cargo-packager, pinned exactly. The workflow installs this version.
PACKAGER_VERSION = "0.11.8"

# SemVer 2.0 without build metadata, checked piece by piece so no pattern can
# backtrack: X.Y.Z, then optional dot-separated pre-release identifiers.
_SEMVER_CORE = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
_SEMVER_NUMERIC_ID = re.compile(r"0|[1-9][0-9]*")
_SEMVER_ALNUM_ID = re.compile(r"[0-9A-Za-z-]+")


def _is_semver(text: str) -> bool:
    core, dash, prerelease = text.partition("-")
    if _SEMVER_CORE.fullmatch(core) is None:
        return False
    if not dash:
        return True
    for identifier in prerelease.split("."):
        if identifier.isdigit():
            if _SEMVER_NUMERIC_ID.fullmatch(identifier) is None:
                return False
        elif _SEMVER_ALNUM_ID.fullmatch(identifier) is None:
            return False
    return True

# cargo-packager format -> (file suffix it makes, canonical suffix).
FORMATS: dict[str, tuple[str, str]] = {
    "deb": (".deb", ".deb"),
    "appimage": (".AppImage", ".AppImage"),
    "nsis": ("-setup.exe", "-setup.exe"),
    "dmg": (".dmg", ".dmg"),
}
# Formats each operating system builds when --formats is not given.
DEFAULT_FORMATS = {"linux": ["deb", "appimage"], "windows": ["nsis"], "macos": ["dmg"]}


def release_version(version_file: Path = VERSION_FILE) -> str:
    """The release version, read from VERSION."""
    version = version_file.read_text(encoding="utf-8").strip()
    if not _is_semver(version):
        raise ValueError(f"VERSION holds {version!r}, not X.Y.Z")
    return version


def target_os(triple: str) -> str:
    """linux, windows or macos for a Rust target triple."""
    if "-linux-" in triple:
        return "linux"
    if "-windows-" in triple:
        return "windows"
    if "-apple-darwin" in triple:
        return "macos"
    raise ValueError(f"no installers for target {triple}")


def target_arch(triple: str) -> str:
    """x64 or arm64, the names the Electron installers already use."""
    arch = triple.split("-", 1)[0]
    if arch == "x86_64":
        return "x64"
    if arch == "aarch64":
        return "arm64"
    raise ValueError(f"no installers for architecture {arch}")


def canonical_name(version: str, triple: str, fmt: str) -> str:
    """The published file name of one installer."""
    if fmt not in FORMATS:
        raise ValueError(f"unknown format {fmt}")
    system = target_os(triple)
    if fmt not in DEFAULT_FORMATS[system]:
        raise ValueError(f"{fmt} is not built for {system}")
    short = {"linux": "linux", "windows": "win", "macos": "mac"}[system]
    return f"{ARTEFACT_PREFIX}-{version}-{short}-{target_arch(triple)}{FORMATS[fmt][1]}"


def packager_config(version: str, triple: str, binaries_dir: Path, out_dir: Path, licences: Path) -> dict:
    """installers.toml with the version, folders, licences and absolute paths filled in."""
    with CONFIG.open("rb") as handle:
        config = tomllib.load(handle)
    config["version"] = version
    config["target-triple"] = triple
    config["binaries-dir"] = str(binaries_dir)
    config["out-dir"] = str(out_dir)
    config["icons"] = [str(ROOT / icon) for icon in config.get("icons", [])]
    config["resources"] = [
        {"src": str(ROOT / item["src"]), "target": item["target"]} for item in config["resources"]
    ]
    config["resources"].append({"src": str(licences), "target": "licenses/THIRD-PARTY.txt"})
    nsis = config.get("nsis", {})
    if "installer-icon" in nsis:
        nsis["installer-icon"] = str(ROOT / nsis["installer-icon"])
    return config


def host_triple() -> str:
    output = subprocess.run(["rustc", "-vV"], cwd=DESK, check=True, capture_output=True, text=True).stdout
    for line in output.splitlines():
        if line.startswith("host: "):
            return line.removeprefix("host: ").strip()
    raise RuntimeError("rustc -vV printed no host triple")


def target_dir(workspace: Path) -> Path:
    output = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=workspace, check=True, capture_output=True, text=True,
    ).stdout
    return Path(json.loads(output)["target_directory"])


def build_binaries(triple: str, into: Path) -> None:
    """Build the desk and the programs beside it for *triple* and copy them to *into*."""
    suffix = ".exe" if target_os(triple) == "windows" else ""
    for name, workspace in ((BINARY, DESK), (ENGINE, ROOT), (TESTER, ROOT)):
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "-p", name, "--target", triple],
            cwd=workspace, check=True,
        )
        shutil.copy2(target_dir(workspace) / triple / "release" / f"{name}{suffix}", into)


def checked_packager() -> None:
    output = subprocess.run(["cargo", "packager", "--version"], check=True, capture_output=True, text=True).stdout
    if PACKAGER_VERSION not in output.split():
        raise RuntimeError(
            f"cargo-packager {PACKAGER_VERSION} is required, found {output.strip()!r}; "
            f"install it with: cargo install cargo-packager --version {PACKAGER_VERSION} --locked"
        )


def package(fmt: str, config: dict) -> Path:
    """Run cargo-packager for one format and return the installer it made."""
    out_dir = Path(config["out-dir"])
    subprocess.run(
        ["cargo", "packager", "--config", json.dumps(config), "--formats", fmt],
        cwd=ROOT, check=True,
    )
    suffix = FORMATS[fmt][0]
    made = [path for path in out_dir.iterdir() if path.is_file() and path.name.endswith(suffix)]
    if len(made) != 1:
        found = sorted(path.name for path in out_dir.iterdir())
        raise RuntimeError(f"expected one {suffix} from cargo-packager, found {found}")
    return made[0]


# cargo-packager copies its AppImage launcher (AppRun) into the AppDir with
# the mode it was saved with, 0764 after its own download. appimagetool now
# refuses an AppDir whose AppRun others cannot run, so the launcher is
# fetched here first, from the same address cargo-packager uses, and made
# 0755; cargo-packager then uses it as it finds it.
APPRUN_URL = "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-{arch}"


def packager_tools_dir() -> Path:
    """cargo-packager's own tools folder on Linux (its dirs::cache_dir())."""
    cache = os.environ.get("XDG_CACHE_HOME") or str(Path.home() / ".cache")
    return Path(cache) / ".cargo-packager"


def prepare_appimage_launcher(triple: str) -> Path:
    """Make sure cargo-packager's AppRun for *triple* exists with mode 0755."""
    arch = triple.split("-", 1)[0]
    tools = packager_tools_dir() / "AppImage"
    tools.mkdir(parents=True, exist_ok=True)
    launcher = tools / f"AppRun-{arch}"
    if not launcher.exists():
        partial = launcher.with_suffix(".part")
        with urllib.request.urlopen(APPRUN_URL.format(arch=arch), timeout=120) as response:
            partial.write_bytes(response.read())
        partial.replace(launcher)
    launcher.chmod(0o755)
    return launcher


def _sums_module():
    spec = importlib.util.spec_from_file_location("check_sha256sums", ROOT / "scripts" / "check-sha256sums.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--target", help="Rust target triple (default: this computer's)")
    parser.add_argument("--formats", help="comma-separated: deb, appimage, nsis, dmg (default: this system's)")
    parser.add_argument("--out", type=Path, default=ROOT / "dist-desk", help="output folder (default: dist-desk)")
    parser.add_argument(
        "--binaries-dir", type=Path,
        help="package the desk and engine binaries already built in this folder instead of building them",
    )
    args = parser.parse_args(argv)

    version = release_version()
    triple = args.target or host_triple()
    system = target_os(triple)
    formats = args.formats.split(",") if args.formats else DEFAULT_FORMATS[system]
    names = {fmt: canonical_name(version, triple, fmt) for fmt in formats}

    checked_packager()
    out: Path = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    stale = out / _sums_module().SUMS_NAME
    if stale.exists():
        stale.unlink()

    if "appimage" in formats:
        prepare_appimage_launcher(triple)
    with tempfile.TemporaryDirectory(prefix="desk-binaries-") as built, tempfile.TemporaryDirectory() as texts:
        licences = Path(texts) / "THIRD-PARTY.txt"
        subprocess.run([sys.executable, str(ROOT / "scripts" / "third_party_licences.py"), str(licences)], check=True)
        binaries_dir = args.binaries_dir.resolve() if args.binaries_dir else Path(built)
        if not args.binaries_dir:
            build_binaries(triple, binaries_dir)
        for fmt in formats:
            with tempfile.TemporaryDirectory(prefix=f"desk-{fmt}-") as scratch:
                config = packager_config(version, triple, binaries_dir, Path(scratch), licences)
                made = package(fmt, config)
                shutil.copyfile(made, out / names[fmt])
                if fmt == "appimage":
                    (out / names[fmt]).chmod(0o755)
                print(f"{names[fmt]} <- {made.name}")

    sums = _sums_module()
    sums.write_sums(out)
    problems = sums.check_sums(out)
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        return 1
    print((out / sums.SUMS_NAME).read_text(encoding="utf-8"), end="")
    return 0


if __name__ == "__main__":
    os.environ.setdefault("CARGO_TERM_COLOR", "always")
    raise SystemExit(main())
