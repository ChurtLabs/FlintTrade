#!/usr/bin/env bash
# Opens one phone screen against the trial's tape (watch script) under Xvfb,
# records how long its window takes to show, its memory after 8 s and a
# screenshot in bench/out/shots/<name>.png.
#
#   bench/run-phone.sh <name> <command...>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="$1"; shift
mkdir -p "$here/out/shots"
display=":${DISPLAY_NO:-95}"
Xvfb "$display" -screen 0 600x1000x24 -nolisten tcp >/dev/null 2>&1 &
xvfb=$!
"$here/../feed/target/release/nsh-trial-feed" --port 7311 --script watch --seed 7 >/dev/null 2>&1 &
feed=$!
sleep 1
t0=$(date +%s%N)
DISPLAY="$display" "$@" >"$here/out/$name.log" 2>&1 &
app=$!
trap 'kill $app $feed $xvfb 2>/dev/null || true' EXIT
for _ in $(seq 1 2000); do
  DISPLAY="$display" xdotool search --onlyvisible --name "^Positions$" >/dev/null 2>&1 && break
  sleep 0.005
done
echo "$name window_shown $(( ($(date +%s%N) - t0) / 1000000 )) ms"
sleep 8
DISPLAY="$display" import -window root "$here/out/shots/$name.png"
total=0
for p in $app $(pgrep -P $app || true) $(pgrep -f WebKitWebProcess || true) $(pgrep -f WebKitNetworkProcess || true); do
  r=$(ps -o rss= -p "$p" 2>/dev/null || echo 0); total=$((total + r))
done
echo "$name memory $((total / 1024)) MB (app and its web processes)"
