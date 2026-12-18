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

## CI (Windows, Android, iOS simulator)

- **Android:** NSH packaged an APK and an App Bundle (arm64-v8a and
  armeabi-v7a, debug-signed: `--keystore` for a store build). Tauri 2 built
  an unsigned APK and an App Bundle for arm64. NSH could not build its own
  `libnsh.so` for arm64-v8a and shipped its prebuilt runtime "with every
  native feature" instead; the app still packaged.
- **iOS simulator:** both built (`nsh package --target ios-simulator`;
  `tauri ios build --debug --target aarch64-sim`, Xcode 26.6). NSH again fell
  back to its prebuilt runner first.
- **Windows:** a packaged NSH app is a GUI program whose stderr goes nowhere,
  so `run-windows.ps1 -AppLog` reads the runner's own `app.log` in
  `%APPDATA%\<app id>\logs`.
- Not run anywhere: an Android emulator, the iOS simulator itself, a real
  phone, or a store upload (those need his Play and Apple accounts).

### Windows desk chains (CI run 50274036320, windows-latest, no GPU)

| Option chain | GPUI | NSH 0.10 (Win32 + Direct2D) |
|---|---|---|
| Window shown | 146 ms | 139 ms |
| Peak memory | 57.6 MB | 63.3 MB |
| Size | 21.6 MB exe | 26.4 MB exe (10.4 MB installer beside it) |
| Frame cost p50, warm / steady / burst / tail | 3.17 / 3.21 / 2.19 / 2.88 ms | 1.77 / 1.92 / 1.25 / 1.34 ms |
| Frame cost, worst p95 in the burst | 3.35 ms | 2.36 ms |
| Frames per second in the burst (50 updates/s) | 44 | 46 |
| Updates merged into one frame in the burst | 136 of 971 | 168 of 993 |
| Tick arrival to frame on screen, burst p50 / worst p95 | 11.8 / 31.7 ms | 13.6 / 34.5 ms |

On Windows the picture flips from Linux: NSH's native Direct2D backend draws a
frame faster than GPUI on the same tape, while on Linux (GTK4 on Xvfb, no GPU)
it was three to four times slower. Both stay far inside a 16.7 ms frame, and
the time from a tick arriving to it being on screen is the same within 2 ms.
GPUI's frame cost varies with the runner: the previous Windows run (50257423825)
measured 4.6 to 5.7 ms p50. CPU time wasn't measured on Windows. The NSH chain
quits itself 50 ms after the end-of-tape message (exit code 0), before the
script's next log check, so its JSON shows `finished: false`; all four phases
are in its log.

### Phone sizes

| Positions screen | NSH 0.10 | Tauri 2.13 + Dioxus 0.7 |
|---|---|---|
| Android APK | 40.2 MB (arm64-v8a + armeabi-v7a, prebuilt runtime, debug-signed) | 6.6 MB (arm64, unsigned) |
| Android App Bundle | 80.1 MB | 4.1 MB |
| iOS simulator .app | 51 MB (prebuilt runner) | 77 MB (debug build, not comparable) |

NSH's Android sizes carry its prebuilt runtime "with every native feature",
because its own library didn't build in CI; a trimmed build would be smaller.

## Recommendation

- **Desk: keep GPUI.** On Windows, where the desk runs, NSH drew frames faster
  (1.3 to 1.9 ms against 2.2 to 3.2 ms), but both are far inside a frame and
  ticks reach the screen equally fast, so there's no speed gain the trader
  would see. On Linux NSH was three to four times slower and used about 2.5
  times the CPU. Moving would mean rewriting the finished GPUI desk as TSX on a
  0.10 release, and NSH's own GPUI target can't be embedded in the desk: it pins
  its own GPUI copy (gpui-fast 0.1.23) where the desk is on Zed's, Longbridge
  marks it unverified, and `nsh package` refuses it.
- **Phone, if a store app is wanted after the installed web app: Tauri 2.**
  It wraps the same Dioxus web client, so the phone keeps one UI codebase in
  Rust, and its Android APK is 6.6 MB against NSH's 40 MB. NSH is lighter on
  memory and has store upload built in, but it would
  be a second UI in TSX on a 0.10 release whose own mobile build fell back to
  prebuilt parts in CI. Worth another look once NSH reaches 1.0.
