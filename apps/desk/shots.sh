#!/usr/bin/env bash
# Screenshot harness, throwaway branch only. Runs the desk under Xvfb once
# per shot and saves the screen and each window it opens.
set -u
BIN="$PWD/target/release/flinttrade-desk"
OUT="${OUT:-$RUNNER_TEMP/shots}"
mkdir -p "$OUT"
export DISPLAY=:99
Xvfb :99 -screen 0 1440x900x24 -nolisten tcp >/dev/null 2>&1 &
sleep 2

# shot NAME THEME [VAR=value ...]
shot() {
  local name=$1 theme=$2; shift 2
  local dir; dir=$(mktemp -d)
  mkdir -p "$dir/cfg" "$dir/home"
  printf '{"theme":"%s"}\n' "$theme" > "$dir/cfg/desk-look.json"
  env HOME="$dir/home" XDG_CONFIG_HOME="$dir/home/.config" XDG_DATA_HOME="$dir/home/.local/share" "$@" \
    "$BIN" --no-tray --layout "$dir/cfg/desk-layout.json" --log "$dir/desk.log" --workspace "$dir/ws" \
    >"$dir/out.txt" 2>&1 &
  local pid=$!
  sleep "${WAIT:-9}"
  import -window root "$OUT/$name.png"
  local i=0
  for wid in $(xwininfo -root -children | awk '/^ +0x/{print $1}'); do
    [ "$(xwininfo -id "$wid" | awk '/Map State/{print $3}')" = IsViewable ] || continue
    local title; title=$(xprop -id "$wid" WM_NAME 2>/dev/null | cut -d= -f2-)
    local geo; geo=$(xwininfo -id "$wid" | awk '/Width:/{w=$2}/Height:/{h=$2}END{print w"x"h}')
    echo "$name window $wid [$title] $geo" >> "$OUT/windows.txt"
    if [ "$geo" != "1440x900" ]; then
      i=$((i+1)); import -window "$wid" "$OUT/$name-window$i.png"
    fi
  done
  kill "$pid" 2>/dev/null; sleep 1; kill -9 "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
  { echo "== $name"; tail -n 20 "$dir/desk.log" 2>/dev/null; tail -n 5 "$dir/out.txt"; } >> "$OUT/logs.txt"
  rm -rf "$dir"
}

WAIT=15 shot warmup matte FLINT_SHOT_TEMPLATE=scalper
rm -f "$OUT/warmup"*.png

for t in scalper volatility classic watchlist market; do
  shot "layout-$t-sample" matte FLINT_SHOT_TEMPLATE=$t FLINT_SHOT_SAMPLE=1
  shot "layout-$t-empty" matte FLINT_SHOT_TEMPLATE=$t
  shot "layout-$t-light-sample" light FLINT_SHOT_TEMPLATE=$t FLINT_SHOT_SAMPLE=1
done
for th in matte glass dark pnl light; do
  shot "theme-$th-classic-sample" "$th" FLINT_SHOT_TEMPLATE=classic FLINT_SHOT_SAMPLE=1
done
for w in chart option_chain scalper open_interest straddle depth positions orders watchlists news heatmap assistant pomodoro calculator video safety automation basket payoff strategy_builder pnl_dashboard; do
  shot "widget-$w-sample" matte FLINT_SHOT_WIDGET=$w FLINT_SHOT_SAMPLE=1
done
for th in light glass; do
  shot "widget-option_chain-$th-sample" "$th" FLINT_SHOT_WIDGET=option_chain FLINT_SHOT_SAMPLE=1
done
shot "widget-option_chain-empty" matte FLINT_SHOT_WIDGET=option_chain
for n in $(seq 0 13); do
  shot "window-settings-$(printf %02d "$n")" matte FLINT_SHOT_TEMPLATE=classic FLINT_SHOT_WINDOW=settings FLINT_SHOT_SECTION=$n
done
for w in journal automation evaluation studio notices; do
  shot "window-$w" matte FLINT_SHOT_TEMPLATE=classic FLINT_SHOT_WINDOW=$w
done
shot "window-settings-00-light" light FLINT_SHOT_TEMPLATE=classic FLINT_SHOT_WINDOW=settings FLINT_SHOT_SECTION=0
ls -la "$OUT" | head -200
