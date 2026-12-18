# NSH trial (spike, never merged)

A comparison for Phase 10 of the Rust plan: Longbridge's NSH 0.10.0
(github.com/longbridge/nsh, Apache-2.0, commit 22801a63) against what
FlintTrade uses or plans to use.

1. **Desk:** one busy screen, the option chain (41 strikes, calls and puts,
   LTP, IV, delta, OI, ATM and in-the-money shading), built twice: in GPUI
   with GPUI Kit 0.13 as the desk is today (`gpui-chain`), and in NSH
   (`nsh-chain`). Both read the same tape and draw the desk's Matte theme with
   its Barlow and Geist Mono fonts.
2. **Phone:** one small screen, open positions with LTP and P&L, built in NSH
   (`nsh-phone`) and in Tauri 2 with a Dioxus web view (`tauri-phone`).

Nothing here touches the shipped apps or the order path. No screen can place
an order. Prices and P&L travel as decimal strings and are only regrouped for
display; no screen turns a price into a float.

## How it runs

`feed` is a WebSocket tape server. `/chain` sends whole option-chain
snapshots; `/positions` sends the positions book. The `bench` script plays
warm (5 s at 4 updates a second), steady (20 s at 4/s), a burst (20 s at
50/s) and tail (5 s at 4/s), then `done`. Every screen logs, each second,
frames drawn, frame cost, the gap between frames, how many updates it merged
before drawing, and the time from an update's arrival to the frame that
showed it.

- `bench/run-linux.sh <name> <command…>`: Xvfb, the tape, the screen, GNU
  time for peak memory and the time until the window shows.
- `bench/run-windows.ps1 -Name <name> -Exe <exe>`: the same on Windows (CI).
- `bench/run-phone.sh <name> <command…>`: a phone screen in a phone-sized
  window, its memory after 8 s and a screenshot.
- `bench/summarize.py`: one table per run (in `bench/out/*.md`).

CI: the `Desk spike` workflow, dispatched on this branch, runs the desk pair
on Windows and builds both phone screens for Android and the iOS simulator.

## Results so far (Linux, this sandbox)

The sandbox has 4 cores and no GPU: GPUI draws through Mesa's software Vulkan
and GTK through software GL, both under Xvfb. Frame cost (CPU time to lay out
and paint a frame) carries over to real machines; frame rate here does not.

| Desk option chain | GPUI (GPUI Kit 0.13) | NSH 0.10 (GTK 4) |
|---|---|---|
| Window shown | 222 ms | 189 ms |
| Peak memory | 175 MB | 226 MB |
| Shipped size | 39.7 MB, one binary | 22.8 MB runner + 7 KB bytecode (11 MB tar.gz) |
| Frame cost, steady (p50) | 3.3 ms | 11.8 ms |
| Frame cost, burst (p50 / worst p95) | 3.9 / 7.8 ms | 14.2 / 19.6 ms |
| Frames in the burst (50 updates/s) | 21/s: software Vulkan presents every 48 ms here | 52/s |
| Updates merged in the burst | 562 of 970 | 22 of 966 |
| Arrival to frame, burst (p50) | 31 ms | 6.6 ms |
| CPU over the 50 s run | 12 s (includes software Vulkan) | 32 s |
| Code | 418 lines of Rust | 243 lines of TSX + 9 lines of nsh.json, no Rust |
| Packaging one app | cargo build | about 7 min: NSH compiles each app's own runner |

Both match the desk's look closely (`bench/out/shots/chains.png`, GPUI left).

| Phone positions | NSH 0.10 | Tauri 2.13 + Dioxus 0.7 |
|---|---|---|
| Window shown (Linux) | 278 ms | 187 ms (web content follows) |
| Memory after 8 s, with web processes | 198 MB | 523 MB |
| Linux size | 22.8 MB runner, 11 MB tar.gz | 4.5 MB binary + 0.43 MB wasm, 1.6 MB .deb |
| Code | 97 lines of TSX + 10 lines of nsh.json | 110 lines of Rust UI + 15 lines of Rust shell + 16-line build script + 27 lines of config |
| Reaching the gateway | global `WebSocket`, host allowed in nsh.json | the web view's `WebSocket`, allowed by the CSP |
| Store tooling | `nsh package --format aab`, `nsh publish android`, `nsh publish ios` built in | `tauri android build --aab`, `tauri ios build`; uploads by other tools |

Screenshots: `bench/out/shots/phones.png` (NSH left).
