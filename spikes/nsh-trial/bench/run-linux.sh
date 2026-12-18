#!/usr/bin/env bash
# Runs one screen against the trial's tape under Xvfb and keeps its log.
#
#   bench/run-linux.sh <name> <command...>
#
# Starts the tape server (bench script: warm 5 s at 4/s, steady 20 s at
# 4/s, burst 20 s at 50/s, tail 5 s at 4/s), a virtual display, then the
# command, timestamping each stderr line with seconds since the command
# started. GNU time adds peak memory. Results land in bench/out/<name>.log.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="$1"; shift
out="$here/out"; mkdir -p "$out"
feed="$here/../feed/target/release/nsh-trial-feed"

display=":${DISPLAY_NO:-97}"
Xvfb "$display" -screen 0 1920x1200x24 -nolisten tcp >/dev/null 2>&1 &
xvfb=$!
"$feed" --port 7311 --script bench --seed 7 >"$out/$name.feed.log" 2>&1 &
feed_pid=$!
trap 'kill $feed_pid $xvfb 2>/dev/null || true' EXIT
sleep 1

: >"$out/$name.log"; : >"$out/$name.window"
[ -n "${APP_LOG:-}" ] && [ -f "$APP_LOG" ] && : >"$APP_LOG"
if [ -n "${WINDOW:-}" ]; then
  (
    t0=$(date +%s%N)
    until DISPLAY="$display" xdotool search --onlyvisible --name "$WINDOW" >/dev/null 2>&1; do sleep 0.005; done
    echo "window_shown $(( ($(date +%s%N) - t0) / 1000000 ))" >"$out/$name.window"
  ) &
fi
# Screens print `done` when the tape ends. NSH's process.exit does not end
# the release runner (0.10.0), so close whatever is still running 2 s later.
app="$(basename "${@: -1}")"; app="${app:0:15}"
(
  until grep -qE "(^| )done$" "$out/$name.log" 2>/dev/null; do sleep 0.5; done
  sleep 2
  pkill -TERM -x "$app" 2>/dev/null || true
) &
watch_pid=$!
DISPLAY="$display" /usr/bin/time -v "$@" 2>&1 | ts -s "%.s" >"$out/$name.log" || true
kill $watch_pid 2>/dev/null || true
[ -s "$out/$name.window" ] && cat "$out/$name.window" >>"$out/$name.log"
[ -n "${APP_LOG:-}" ] && cp "$APP_LOG" "$out/$name.app.log"
echo "wrote $out/$name.log"
