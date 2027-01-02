"""Measure how fast the installed app starts, and what it uses while it runs.

    python scripts/measure-desk.py <folder with flinttrade-desk and flinttrade-host>
        [--installer <file>]... [--backtest <program>] [--timed <results.json>]... [--last <results.json>] [--out <results.json>]

Linux only, on an X display (`xvfb-run` gives one). Each run has an empty
home folder and workspace of its own. It fails when a figure is more than 20%
worse than the last good one, and also says how each compares with its target.
Runners differ in speed: where the backtest, which only computes, took longer
than last time, the other times may be longer by as much.

A hosted runner has no graphics card, so the processor draws the window
there. Its figures are for comparing one night with the next. They say
nothing about how smooth the charts are, or what a real computer uses.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from pathlib import Path

WORSE = 1.20
STARTS = 5
SETTLE_S = 15.0
IDLE_S = 20.0
START_LIMIT_S = 60.0
MB = 1_000_000

# name: (words, unit, target or None, the smallest change that counts: below
# it two runs of the same build differ anyway)
FIGURES: dict[str, tuple[str, str, float | None, float]] = {
    "engine_start_ms": ("Engine answers", "ms", None, 50),
    # The target, 2 s, is for a chart with saved prices, which this does not see.
    "window_ms": ("Window opens", "ms", None, 200),
    "memory_mb": ("Memory after opening, desk and engine", "MB", 500, 20),
    "idle_cpu_percent": ("Processor when idle, of one core", "%", 5, 3),
    "order_p95_ms": ("Practice order in the engine, 95 of 100", "ms", 20, 5),
    "order_p99_ms": ("Practice order in the engine, 99 of 100", "ms", 50, 10),
    "stop_ms": ("Stop button to first refused order, slowest of 50", "ms", 50, 10),
    "price_engine_ms": ("Price through the engine, 95 of 100", "ms", None, 2),
    "chain_open_ms": ("Option chain opens, before drawing, 95 of 100", "ms", None, 5),
    "chain_change_ms": ("New prices in the option chain, before drawing, 95 of 100", "ms", None, 3),
    "backtest_ms": ("Backtest of a year of one-minute candles", "ms", 2000, 100),
    "installer_mb": ("Largest installer", "MB", 150, 2),
}


def worse_than_last(now: dict[str, float], last: dict[str, float]) -> list[str]:
    """The figures that are more than 20% worse than `last`, on a runner as fast."""
    gauge = "backtest_ms"
    slower = max(1.0, now[gauge] / last[gauge]) if gauge in now and last.get(gauge) else 1.0

    def worse(name: str, value: float) -> bool:
        before = last[name] * (slower if name.endswith("_ms") and name != gauge else 1.0)
        return value > before * WORSE and value - before >= FIGURES[name][3]

    return [name for name, value in now.items() if name in last and worse(name, value)]


def table(now: dict[str, float], last: dict[str, float], worse: list[str]) -> str:
    """The results as a Markdown table."""
    rows = ["| What | Now | Last good | Target |", "|---|---|---|---|"]
    for name, value in now.items():
        words, unit, target, _ = FIGURES[name]
        before = f"{last[name]:.{0 if last[name] >= 10 else 1}f} {unit}" if name in last else "none"
        goal = "none" if target is None else f"under {target:.0f} {unit}, {'met' if value < target else 'missed'}"
        flag = " (worse)" if name in worse else ""
        rows.append(f"| {words} | {value:.{0 if value >= 10 else 1}f} {unit}{flag} | {before} | {goal} |")
    return "\n".join(rows)


class Display:
    """The X display, asked only which windows are open."""

    def __init__(self) -> None:
        x11 = ctypes.CDLL("libX11.so.6")
        x11.XOpenDisplay.restype = ctypes.c_void_p
        x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
        x11.XDefaultRootWindow.restype = ctypes.c_ulong
        self._x11 = x11
        self._display = ctypes.c_void_p(x11.XOpenDisplay(None))
        if not self._display:
            raise SystemExit("No X display: run this under xvfb-run.")
        self._root = x11.XDefaultRootWindow(self._display)

    def has_window(self) -> bool:
        """Whether a window the size of the app's is shown."""
        root, parent = ctypes.c_ulong(), ctypes.c_ulong()
        children, count = ctypes.POINTER(ctypes.c_ulong)(), ctypes.c_uint()
        self._x11.XQueryTree(
            self._display,
            ctypes.c_ulong(self._root),
            ctypes.byref(root),
            ctypes.byref(parent),
            ctypes.byref(children),
            ctypes.byref(count),
        )
        try:
            return any(self._is_shown(children[i]) for i in range(count.value))
        finally:
            if children:
                self._x11.XFree(children)

    def _is_shown(self, window: int) -> bool:
        root = ctypes.c_ulong()
        x, y = ctypes.c_int(), ctypes.c_int()
        width, height, border, depth = (ctypes.c_uint() for _ in range(4))
        self._x11.XGetGeometry(
            self._display,
            ctypes.c_ulong(window),
            *(ctypes.byref(out) for out in (root, x, y, width, height, border, depth)),
        )
        # XWindowAttributes is 136 bytes; map_state is the int at 92.
        attributes = (ctypes.c_char * 256)()
        self._x11.XGetWindowAttributes(self._display, ctypes.c_ulong(window), attributes)
        shown = int.from_bytes(attributes[92:96], sys.byteorder) == 2
        return shown and width.value >= 400 and height.value >= 300


def family(pid: int) -> list[int]:
    """`pid` and every process it started."""
    found, pending = [], [pid]
    while pending:
        one = pending.pop()
        found.append(one)
        for task in Path(f"/proc/{one}/task").glob("*/children"):
            pending.extend(int(child) for child in task.read_text().split())
    return found


def memory(pids: list[int]) -> float:
    """The memory they use together in MB, shared pages counted once."""
    total = 0
    for pid in pids:
        for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            if line.startswith("Pss:"):
                total += int(line.split()[1]) * 1024
    return total / MB


def processor(pids: list[int]) -> float:
    """The processor seconds they have used."""
    ticks = 0
    for pid in pids:
        # The program's name, in brackets, may hold spaces.
        fields = Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()
        ticks += int(fields[11]) + int(fields[12])
    return ticks / os.sysconf("SC_CLK_TCK")


@contextmanager
def running(command: list[str], home: Path) -> Iterator[subprocess.Popen[bytes]]:
    """`command` in an empty home folder, stopped at the end."""
    kept = {"PATH", "DISPLAY", "XAUTHORITY", "LANG", "VK_ICD_FILENAMES", "VK_DRIVER_FILES", "LD_LIBRARY_PATH"}
    env = {name: value for name, value in os.environ.items() if name in kept}
    env |= {"HOME": str(home), "XDG_RUNTIME_DIR": str(home), "FLINTTRADE_WORKSPACE_DIR": str(home / "workspace")}
    with (home / "output.txt").open("wb") as output:
        process = subprocess.Popen(  # noqa: S603 - the build being measured
            command, env=env, stdin=subprocess.PIPE, stdout=output, stderr=output, start_new_session=True
        )
        try:
            yield process
        finally:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()


def until(process: subprocess.Popen[bytes], home: Path, ready: Callable[[], bool]) -> float:
    """Milliseconds until `ready`, from now."""
    begun = time.monotonic()
    while not ready():
        if process.poll() is not None or time.monotonic() - begun > START_LIMIT_S:
            output = (home / "output.txt").read_text(errors="replace")
            raise SystemExit(f"{process.args} did not start:\n{output[-2000:]}")
        time.sleep(0.005)
    return (time.monotonic() - begun) * 1000


def measure(folder: Path) -> dict[str, float]:
    """Every figure of the programs in `folder`."""
    display = Display()
    if display.has_window():
        raise SystemExit("Another window is open on this display.")
    engine_starts, window_starts = [], []
    figures: dict[str, float] = {}
    for _ in range(STARTS):
        with tempfile.TemporaryDirectory() as name:
            home = Path(name)
            command = [str(folder / "flinttrade-host"), "--listen", "127.0.0.1:0", "--stop-with-stdin"]
            with running(command, home) as engine:
                said = home / "output.txt"
                engine_starts.append(
                    until(engine, home, lambda said=said: b"FLINTTRADE_HOST_READY" in said.read_bytes())
                )
    for turn in range(STARTS):
        with tempfile.TemporaryDirectory() as name:
            home = Path(name)
            with running([str(folder / "flinttrade-desk"), "--no-tray", "--reset-layout"], home) as desk:
                window_starts.append(until(desk, home, display.has_window))
                if turn == STARTS - 1:
                    time.sleep(SETTLE_S)
                    pids = family(desk.pid)
                    if len(pids) < 2:
                        raise SystemExit("The desk did not start the engine beside it.")
                    figures["memory_mb"] = memory(pids)
                    before, begun = processor(pids), time.monotonic()
                    time.sleep(IDLE_S)
                    used = processor(pids) - before
                    figures["idle_cpu_percent"] = 100 * used / (time.monotonic() - begun)
            gone = time.monotonic()
            while display.has_window() and time.monotonic() - gone < 10:
                time.sleep(0.05)
    return {
        "engine_start_ms": statistics.median(engine_starts),
        "window_ms": statistics.median(window_starts),
        **figures,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--installer", type=Path, action="append", default=[])
    parser.add_argument("--backtest", type=Path, help="flinttrade-backtest's example year_of_minutes, built")
    parser.add_argument(
        "--timed", type=Path, action="append", default=[], help="what a timed test wrote to FLINTTRADE_SPEED_OUT"
    )
    parser.add_argument("--last", type=Path, help="the last good results, if there are any")
    parser.add_argument("--out", type=Path, help="where to write these results")
    args = parser.parse_args()

    now = measure(args.folder.resolve())
    if args.backtest:
        now["backtest_ms"] = min(
            float(subprocess.run([args.backtest.resolve()], check=True, capture_output=True, text=True).stdout)  # noqa: S603
            for _ in range(3 * STARTS)
        )
    for file in args.timed:
        now |= json.loads(file.read_text())
    if args.installer:
        now["installer_mb"] = max(file.stat().st_size for file in args.installer) / MB
    last = json.loads(args.last.read_text()) if args.last and args.last.is_file() else {}
    worse = worse_than_last(now, last)
    print(table(now, last, worse))
    if args.out:
        args.out.write_text(json.dumps({name: round(value, 1) for name, value in now.items()}, indent=2) + "\n")
    if worse:
        words = ", ".join(FIGURES[name][0].lower() for name in worse)
        print(f"More than 20% worse than the last good run: {words}.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
