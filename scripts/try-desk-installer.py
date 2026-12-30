#!/usr/bin/env python3
"""Install each desk installer in a folder and start the engine it holds.

Each installer made for this system is unpacked or installed as a user would,
the engine (``flinttrade-host``) must be beside the desk, and it must start on
a new workspace, answer on this computer, and end when its standard input
closes, which is how it ends with the desk. The desk's window is not opened:
the machines that run this have no screen.

On Windows this installs FlintTrade Desk for the current user and removes it
again; it stops when one is already installed.

Usage::

    python3 scripts/try-desk-installer.py dist-desk
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import threading
import urllib.request
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from pathlib import Path

DESK = "flinttrade-desk"
ENGINE = "flinttrade-host"
TESTER = "flinttrade-script"
READY = "FLINTTRADE_HOST_READY listen="
WAIT_SECONDS = 60


@contextmanager
def _deb(installer: Path, scratch: Path) -> Iterator[Path]:
    subprocess.run(["dpkg-deb", "--extract", str(installer), str(scratch)], check=True)
    yield scratch


@contextmanager
def _appimage(installer: Path, scratch: Path) -> Iterator[Path]:
    installer.chmod(installer.stat().st_mode | 0o100)
    subprocess.run([str(installer), "--appimage-extract"], cwd=scratch, check=True, stdout=subprocess.DEVNULL)
    yield scratch


@contextmanager
def _dmg(installer: Path, scratch: Path) -> Iterator[Path]:
    mounted, app = scratch / "mounted", scratch / "FlintTrade Desk.app"
    mounted.mkdir()
    subprocess.run(
        ["hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", str(mounted), str(installer)], check=True
    )
    try:
        # As dragging it to Applications does.
        subprocess.run(["ditto", str(mounted / app.name), str(app)], check=True)
    finally:
        subprocess.run(["hdiutil", "detach", str(mounted)], check=True)
    yield app


@contextmanager
def _nsis(installer: Path, _scratch: Path) -> Iterator[Path]:
    installed = Path(os.environ["LOCALAPPDATA"]) / "FlintTrade Desk"
    if installed.exists():
        raise RuntimeError(f"{installed} is already there; uninstall it first")
    subprocess.run([str(installer), "/S"], check=True, timeout=300)
    try:
        yield installed
    finally:
        subprocess.run([str(installed / "uninstall.exe"), "/S"], check=True, timeout=300)


INSTALL: dict[str, dict[str, Callable]] = {
    "linux": {".deb": _deb, ".AppImage": _appimage},
    "darwin": {".dmg": _dmg},
    "win32": {".exe": _nsis},
}


def programs(root: Path, suffix: str = "") -> tuple[Path, Path]:
    """The desk and the engine under *root*, side by side with the tester."""
    engines = [path for path in root.rglob(f"{ENGINE}{suffix}") if path.is_file()]
    if len(engines) != 1:
        raise RuntimeError(f"expected one {ENGINE}{suffix}, found {len(engines)}")
    desk = engines[0].with_name(f"{DESK}{suffix}")
    if not desk.is_file():
        raise RuntimeError(f"{desk.name} is not beside {engines[0].name}")
    if not engines[0].with_name(f"{TESTER}{suffix}").is_file():
        raise RuntimeError(f"{TESTER}{suffix} is not beside {engines[0].name}")
    return desk, engines[0]


def try_engine(engine: Path, workspace: Path) -> None:
    """Start the engine as the desk does, ask it something, and let it end."""
    child = subprocess.Popen(
        [str(engine), "--listen", "127.0.0.1:0", "--stop-with-stdin"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        env={**os.environ, "FLINTTRADE_WORKSPACE_DIR": str(workspace)},
    )
    assert child.stdin is not None and child.stdout is not None
    # Ends the wait below when the engine neither answers nor stops.
    watchdog = threading.Timer(WAIT_SECONDS, child.kill)
    watchdog.start()
    try:
        address = next((line.strip().removeprefix(READY) for line in child.stdout if line.startswith(READY)), None)
        if address is None:
            raise RuntimeError("the engine ended or said nothing before it was ready")
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(f"http://{address}/v1/auth/status", timeout=10) as answer:
            if json.load(answer)["data"]["is_setup"] is not False:
                raise RuntimeError("a new workspace should have no account yet")
        child.stdin.close()
        code = child.wait(timeout=WAIT_SECONDS)
        if code != 0:
            raise RuntimeError(f"the engine ended with {code}")
    finally:
        watchdog.cancel()
        if child.poll() is None:
            child.kill()
            child.wait()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=Path, help="the folder with the installers")
    folder = parser.parse_args(argv).folder.resolve()
    kinds = INSTALL.get(sys.platform, {})
    found = [path for path in sorted(folder.iterdir()) if path.suffix in kinds]
    if not found:
        print(f"no installer for this system in {folder}", file=sys.stderr)
        return 1
    for installer in found:
        with tempfile.TemporaryDirectory(prefix="flinttrade-try-") as scratch:
            unpacked, home = Path(scratch) / "unpacked", Path(scratch) / "home"
            unpacked.mkdir()
            home.mkdir()
            with kinds[installer.suffix](installer, unpacked) as root:
                _desk, engine = programs(root, ".exe" if sys.platform == "win32" else "")
                try_engine(engine, home / "flinttrade")
        print(f"{installer.name}: installed, and its engine starts, answers and ends")
    return 0


if __name__ == "__main__":
    sys.exit(main())
