#!/usr/bin/env python3
"""Sums up one run's log per phase of the tape.

Reads a log written by run-linux.sh or run-windows.ps1: the GPUI harness's
`gpui::fps` lines, or NSH's `fps …` lines with the screen's own
`nsh-trial::lat` lines, each phase opened by a `phase <name>` line. Prints
one Markdown table row per phase: frames a second, frame cost and frame gap
(median of the per-second p50s and worst p95), share of late frames,
updates merged before a frame showed them, arrival to next frame, memory.

    summarize.py <name> <log> [--startup-ms N] [--peak-mb N] [--size-mb N]
"""

import re
import statistics
import sys

SPREAD = r"([\d.]+)/([\d.]+)/([\d.]+)/([\d.]+)"


def spread(text):
    m = re.match(SPREAD, text or "")
    return tuple(float(x) for x in m.groups()) if m else None


def main():
    name, path = sys.argv[1], sys.argv[2]
    extra = dict(zip(sys.argv[3::2], sys.argv[4::2]))
    phases = {}
    phase = "warm"
    startup = None
    for raw in open(path, encoding="utf-8", errors="replace"):
        line = raw.strip()
        m = re.search(r"\bphase[= ](\w+)$", line)
        if m and "fps" not in line and "lat" not in line:
            phase = m.group(1)
            continue
        m = re.search(r"first_frame (\d+)", line)
        if m and startup is None:
            startup = int(m.group(1))
        m = re.search(r"window_shown (\d+)", line)
        if m:
            extra["--startup-ms"] = m.group(1)
        m = re.search(r"Maximum resident set size \(kbytes\): (\d+)", line)
        if m:
            extra["--peak-mb"] = f"{int(m.group(1)) / 1024:.0f}"
        p = phases.setdefault(phase, {"fps": [], "frame": [], "gap": [], "over": [], "merged": 0,
                                      "updates": 0, "lat": [], "rss": [], "cpu": []})
        if "gpui::fps" in line:
            kv = dict(re.findall(r"(\w+)=(\S+)", line))
            p["fps"].append(float(kv["frames"]))
            for key in ("frame", "gap"):
                s = spread("0/" + kv[key]) if kv[key].count("/") == 2 else spread(kv[key])
                if s:
                    p[key].append(s)
            p["over"].append(float(kv["over"].rstrip("%")))
            p["updates"] += int(kv["updates"])
            p["merged"] += int(kv["merged"])
            s = spread(kv["latency"])
            if s:
                p["lat"].append(s)
            if kv["rss"].endswith("MB"):
                p["rss"].append(float(kv["rss"][:-2]))
        elif re.search(r"\bfps [\d.]+/[\d.]+ frame ", line):
            m = re.search(r"fps ([\d.]+)/[\d.]+ frame (\S+) gap (\S+)", line)
            p["fps"].append(float(m.group(1)))
            for key, text in (("frame", m.group(2)), ("gap", m.group(3))):
                s = spread(text)
                if s:
                    p[key].append(s)
            m = re.search(r"\bover ([\d.]+)%", line)
            if m:
                p["over"].append(float(m.group(1)))
            m = re.search(r"\b(?:rss|mem) ([\d.]+) MB", line)
            if m:
                p["rss"].append(float(m.group(1)))
            m = re.search(r"\bcpu ([\d.]+)%", line)
            if m:
                p["cpu"].append(float(m.group(1)))
        elif "nsh-trial::lat" in line:
            kv = dict(re.findall(r"(\w+)=(\S+)", line))
            p["updates"] += int(kv["updates"])
            p["merged"] += int(kv["merged"])
            s = spread(kv["latency"])
            if s:
                p["lat"].append(s)

    def med(xs, i):
        return statistics.median(x[i] for x in xs) if xs else float("nan")

    def worst(xs, i):
        return max(x[i] for x in xs) if xs else float("nan")

    print(f"### {name}")
    print()
    if startup is not None:
        print(f"- First frame: {startup} ms after the process started")
    for k, label in (("--startup-ms", "Window shown (ms)"), ("--peak-mb", "Peak memory (MB)"),
                     ("--size-mb", "Size (MB)")):
        if k in extra:
            print(f"- {label}: {extra[k]}")
    print()
    print("| Phase | Frames/s | Frame cost p50 / worst p95 (ms) | Frame gap p50 / worst p95 (ms) "
          "| Late frames | Updates | Merged | Arrival to frame p50 / worst p95 (ms) | Memory (MB) |")
    print("|---|---|---|---|---|---|---|---|---|")
    for phase in ("warm", "steady", "burst", "tail"):
        p = phases.get(phase)
        if not p or not p["fps"]:
            continue
        print(
            f"| {phase} | {statistics.median(p['fps']):.0f} "
            f"| {med(p['frame'], 1):.2f} / {worst(p['frame'], 2):.2f} "
            f"| {med(p['gap'], 1):.2f} / {worst(p['gap'], 2):.2f} "
            f"| {statistics.mean(p['over']) if p['over'] else float('nan'):.0f}% | {p['updates']} | {p['merged']} "
            f"| {med(p['lat'], 1):.2f} / {worst(p['lat'], 2):.2f} "
            f"| {max(p['rss']) if p['rss'] else float('nan'):.0f} |"
        )
    print()


if __name__ == "__main__":
    main()
