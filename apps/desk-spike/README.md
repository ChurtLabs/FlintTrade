# Desk spike

Phase 0 toolkit test for the native desk. It answers one question: is GPUI
with GPUI Kit good enough to build FlintTrade's trading desk on, or should the
desk use egui instead?

One window holds the three hardest parts of the desk inside a dock layout:

- **Chart:** a candlestick chart painted on a canvas, with volume, a
  crosshair, pan (drag or sideways scroll), zoom (scroll), and trend-line and
  horizontal-line drawings.
- **Option chain:** 41 strikes in a data table, repriced on every tick from
  the forward with Black-76 and a fixed expiry cut-off.
- **Scalper's order panel:** quantity in lots, Buy, Sell and Close position,
  with net position and profit and loss.

The panels can be dragged, split and tabbed. The layout, the chart's zoom and
its drawings are saved to a file and restored on the next start.

## What it is not

- **No real data.** A seeded random walk stands in for a NIFTY future. One
  tick is one market second, so with the default 50 ms tick a one-minute
  candle closes every three seconds.
- **No orders.** The order panel is marked Demo. Its fills are simulated in
  memory at the synthetic price. It has no broker, no network and no link to
  FlintTrade's order path.
- **Not part of the main workspace.** The spike keeps its own `Cargo.lock`
  and its own toolchain file (GPUI Kit 0.13 needs Rust 1.100; the workspace
  stays on 1.99.0 until the toolkit is chosen).

## Run it

Either download a build or build it yourself.

**Download.** Run the **Desk spike** workflow from the Actions tab with
**Run workflow**. When it finishes, its summary page has
`flinttrade-desk-spike-macos-arm64`, `flinttrade-desk-spike-windows-x64` and
`flinttrade-desk-spike-linux-x64`. These builds are not signed:

- macOS: unzip, then in Terminal run `chmod +x flinttrade-desk-spike` and
  `xattr -d com.apple.quarantine flinttrade-desk-spike` before starting it.
- Windows: SmartScreen may warn about an unknown publisher. **More info**,
  then **Run anyway**, starts it.
- Linux: `chmod +x flinttrade-desk-spike`.

**Build.** With [rustup](https://rustup.rs) installed:

```sh
cd apps/desk-spike
cargo run --release
```

Rustup fetches Rust 1.100.1 the first time. On Linux the build also needs the
window-system libraries listed in `.github/workflows/desk-spike.yml`.

### Options

```text
--bench <seconds>   redraw every frame for this long, print frame timing, exit
--continuous        redraw every frame without exiting (shows the worst case)
--tick-ms <ms>      time between synthetic ticks (default 50)
--seed <n>          seed for the synthetic market (default 42)
--layout <file>     layout file (default: in your config folder)
--reset-layout      ignore the saved layout and start from the default
```

The layout file lives at
`~/Library/Application Support/FlintTrade/desk-spike-layout.json` on macOS,
`%APPDATA%\FlintTrade\desk-spike-layout.json` on Windows and
`~/.config/FlintTrade/desk-spike-layout.json` on Linux.

## What to measure

Run these on each target machine (the Mac, PC1 and PC2) with a release build.

1. **Frame timing.** `flinttrade-desk-spike --bench 60` redraws the chart every
   frame for a minute and prints the frame interval and the chart's paint
   cost at p50, p95 and p99, and how many frames ran late. Smooth means the
   p95 frame interval stays at the display's refresh period (16.7 ms at
   60 Hz) and late frames stay under 1%.
2. **A heavy feed.** `flinttrade-desk-spike --bench 60 --tick-ms 10` does the same
   at 100 ticks a second, which is more than a real index feed sends.
3. **A full session.** Leave `flinttrade-desk-spike --continuous` open for a whole
   market session (09:15 to 15:30) next to your usual tools. Note whether
   memory in Activity Monitor or Task Manager keeps growing, and whether
   panning, zooming and drawing stay smooth at the end.
4. **Feel.** Drag and zoom the chart, draw a few lines, rearrange the panels,
   close and reopen. Note anything that feels slow or wrong.
5. **Size.** The release binary's size is printed by `--bench`.

Paste the `--bench` output from each machine into the toolkit decision.

## Exit test

The plan's Phase 0 exit test for the desk: the spike runs smoothly through a
live market session on all three machines, and the toolkit is settled. GPUI
with GPUI Kit is chosen if the spike passes; otherwise the desk uses egui.

## Findings so far

- Builds and runs on Linux under Xvfb with software rendering. On a 2-core
  runner without a GPU the chart paint costs about 1 ms; frame rate there
  says nothing about real hardware.
- GPUI Kit 0.13 needs Rust 1.100, one release past the plan's pinned 1.99.0.
  Choosing GPUI means moving the workspace to 1.100.
- The lock has 810 crates. `cargo deny` passes (it needed the permissive
  0BSD licence allowed); `cargo audit` reports no vulnerabilities and seven
  unmaintained crates deep in GPUI's tree.
