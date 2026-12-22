# Web spike

**Status: finished.** This is a record of a comparison made in December 2026,
and nothing in FlintTrade uses it. It no longer builds: both apps show the Demo
mode, which `flinttrade-core` dropped in #611, and CI does not build it. Its
recommendation is not today's plan either: the desk's screens are now written
on NSH (`apps/desk/screens`), to be shared with a web client later. The rest of
this page describes the spike as it was.

Phase 6 web-client spike. It answers one question: should the remote web
client be built with **Dioxus 0.7** or **Leptos 0.8**?

The plan says Dioxus 0.7 and asks for a short spike against Leptos 0.8 before
the choice is final. Both apps here show the same Demo screen, compiled to
WebAssembly and rendered in the browser (client-side rendering, no server).

## What was built

```text
apps/web-spike/
  Cargo.toml        own workspace and own Cargo.lock (excluded from the root workspace)
  demo/             web-spike-demo: the screen as plain data, no UI code
  dioxus/           the screen in Dioxus 0.7.10 (dx)
  leptos/           the screen in Leptos 0.8.23 (Trunk)
  shared/spike.css  one stylesheet, embedded in both apps with include_str!
  tools/            size measurement and a jsdom check that runs both apps
```

`web-spike-demo` holds everything that is not UI, so each app holds only its
UI code. It uses flinttrade-core for the maths and flinttrade-view for every
word and number on screen:

- **Top bar:** `TopBar` from flinttrade-view: Mode chip (Demo), Live locked,
  Simulated prices, and the IST clock (`09:27:55 IST`) read from the
  browser's clock.
- **Ticking price:** a seeded random walk on a made-up NIFTY future moves
  every 500 ms. The future's row, the ticker (`Quote`) and the two option rows
  update; the option prices are repriced from the future with Black-76 on
  every tick. The BANKNIFTY row does not move.
- **Positions:** four made-up positions with P&L in Decimal rupees and en-IN
  grouping (`+₹13,575.00`, `-130`).
- **Order ticket:** Buy or Sell, CE or PE, strike, quantity and price. It
  previews, all in the browser with flinttrade-core:
  - lot check (`2 lots × 65`, or "Not a whole number of lots"),
  - premium to pay for a buy; for a sell it says that margin needs the
    broker's SPAN figure, because flinttrade-core has no margin model yet,
  - charges without brokerage (NSE options rates from the core's table),
  - model price (Black-76),
  - position Greeks (delta, gamma, vega, theta),
  - payoff at expiry: max profit, max loss, breakevens and P&L at five prices,
  - the Demo order confirmation (`OrderConfirmation`) for whole lots.
- **Send is disabled**, with the note "Demo only. This screen cannot send or
  prepare an order." Nothing in either app sends, prepares or places an
  order; there is no network, no broker and Live stays locked.
- **Responsive layout:** one column on a phone; from 768 px wide, two
  columns and the slot where a tablet would show the chart and option chain.

Everything is synthetic Demo data.

## Run it

Rust 1.100.1 from the repository's toolchain file, with the WebAssembly
target, and the tools at the versions measured here:

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli@0.2.130   # must match wasm-bindgen in Cargo.lock
cargo install --locked trunk@0.22.2
cargo install --locked dioxus-cli@0.7.10 --features disable-telemetry,no-downloads
```

`wasm-opt` from Binaryen must be on your PATH too (version 132 was used; the
`binaryen@132.0.0` npm package works). Without the `no-downloads` feature, dx
fetches wasm-bindgen and Binaryen itself; Trunk does the same when they are
missing.

```sh
# Dioxus: http://127.0.0.1:8080
cd apps/web-spike/dioxus
dx serve --platform web
dx build --release --platform web --debug-symbols false   # see the findings

# Leptos: http://127.0.0.1:8080
cd apps/web-spike/leptos
trunk serve
trunk build --release                                      # output in leptos/dist
```

Checks and measurements (Node with `jsdom` and `esbuild` from npm):

```sh
cd apps/web-spike
cargo test -p web-spike-demo
tools/check.sh          # runs both apps in jsdom: ticks, rupees, lot check, Send disabled
tools/measure-size.sh   # same wasm-bindgen and wasm-opt -Oz for both apps
```

## Measurements

Measured on 15 Dec 2026 on a shared 4-core Linux VM with another Rust build
running beside it, so times are rough; compare the two columns rather than
reading the numbers on their own. Release profile for both: `opt-level =
"z"`, fat LTO, one codegen unit, `panic = "abort"`. KiB is 1,024 bytes.

| | Dioxus 0.7.10 | Leptos 0.8.23 |
| --- | --- | --- |
| **wasm as shipped** (dx / Trunk release), raw | 611.9 KiB | 372.7 KiB |
| gzip -9 | 256.1 KiB | 160.5 KiB |
| brotli 11 | 205.1 KiB | 134.3 KiB |
| **JS glue as shipped** (both minified), raw / brotli | 38.5 / 9.3 KiB | 17.5 / 4.0 KiB |
| **Download for a first visit**, brotli, wasm + JS | **214.4 KiB** | **138.3 KiB** |
| Same pipeline for both (cargo, wasm-bindgen, `wasm-opt -Oz`), raw / gzip / brotli | 594.3 / 254.5 / 207.4 KiB | 372.7 / 160.5 / 134.3 KiB |
| dx release with its default debug symbols, raw / brotli | 987.5 / 295.0 KiB | n/a |
| **Clean release build** (all crates, one app) | 40.1 s | 44.9 s |
| Incremental release build (one-line edit in `main.rs`) | 12.8 s | 11.0 s |
| First dev build (after the release build) | 29.5 s | 38.0 s |
| **Incremental dev build** (one-line edit in `main.rs`) | 4.8 s | 1.3 s |
| Dev wasm size | 45.0 MiB (debug symbols) | 5.5 MiB |
| Markup edit while the dev server runs | hot-reloaded, no rebuild | rebuild (about 1.3 s) and page reload (not timed) |
| **Lines of UI code for the screen** (non-blank, non-comment) | 186 (`main.rs`) + 6 (`Dioxus.toml`) | 212 (`main.rs`) + 10 (`index.html`) + 8 (`Trunk.toml`) |
| DOM changes per tick (jsdom) | about 14 text nodes, no structural change | about 14 text nodes, no structural change |
| Build tool | dx (dioxus-cli) 0.7.10 | Trunk 0.22.2 (cargo-leptos 0.3.13 for SSR) |
| Building the tool from source | 408 s, about 1.8 GB scratch | 423 s (beside other builds) |
| Rust needed (MSRV) | 1.83 | 1.88 |

Notes on the numbers:

- Both apps share the same 487 lines of `web-spike-demo` and the same
  flinttrade-core and flinttrade-view, so the size gap through the same
  pipeline (about 222 KiB raw, 73 KiB brotli) is the framework.
- Build times include `wasm-opt`, which here is Binaryen compiled to
  WebAssembly (the npm package) and takes about 5 to 6 s a run; a native
  `wasm-opt` is faster and would shorten both release columns equally.
- Clean builds used a fresh target folder in memory (`/dev/shm`) for each
  app, because the disk was nearly full.
- "DOM changes per tick" counts MutationObserver records over five ticks.

## Findings

**flinttrade-core in the browser.** flinttrade-core and flinttrade-view build
for `wasm32-unknown-unknown` with no changes, and they run there: Black-76,
payoff, position Greeks, the lot check and charges all ran inside both apps.
No blockers. Two gaps showed up, neither about WebAssembly:

- The core has no margin model. A buy can show its premium; a sell needs the
  broker's SPAN figure, which the order ticket cannot compute in the browser
  today.
- `fallback_lot_size("NIFTY")` is `None` by design (index lot sizes come
  only from the instrument master), so the web client will need the master's
  lot sizes from the gateway. The spike hard-codes 65 for its made-up
  contract.

The core reads no clock, as intended: the app reads the browser's clock and
passes an `IstDateTime` in.

**Size.** Leptos ships about 39% less wasm (373 KiB against 612 KiB raw) and
about 35% less on the wire with brotli (138 KiB against 214 KiB for wasm and
JS together). Both are well under what a phone on 4G loads in a second, and a
PWA's service worker caches them after the first visit, but every release
downloads the whole wasm again.

**dx keeps debug symbols in release by default.** `dx build --release`
without `--debug-symbols false` ships 988 KiB of wasm instead of 612 KiB
(the flag defaults to true in 0.7.10 and 0.7.12). Easy to miss; a size check
in CI would catch it.

**dx is version-locked to the library.** dx 0.7.12 printed "dx and dioxus
versions are incompatible" against dioxus 0.7.10 (the newest 0.7 library;
the CLI has had two releases since). The spike uses dx 0.7.10 to match. A
Dioxus project has to pin dx with the library.

**Rendering model.** This is the clearest difference in day-to-day code:

- Dioxus re-renders a component from plain data and diffs it. The view
  models from flinttrade-view (structs of strings) drop straight into `rsx!`,
  and a changed price shows without any extra work.
- Leptos updates only what a signal touches. A keyed `<For>` does not
  re-render a row whose key stays the same, so the natural version, keyed by
  symbol, would show **stale prices** with no error. The spike's first try
  keyed by row content and rebuilt every changed row (about 5 structural DOM
  changes per tick); the final version keys by position and gives each cell its own
  closure. The Leptos book lists the fixes (nested signals or
  `reactive_stores`). It works well once learnt, but it is easy to get wrong,
  and on a trading screen a stale price is a safety problem.

Both ended up patching the same text nodes on each tick, and neither
rebuilt any DOM.

**Edit loop.** For a Rust change, Leptos with Trunk rebuilt in 1.3 s against
4.8 s for dx (whose dev wasm carries 45 MiB of debug symbols). For a markup
change inside `rsx!`, `dx serve` hot-reloads without rebuilding at all.

**Toolchain.** Both apps also build with plain cargo and wasm-bindgen (that
is how `tools/check.sh` builds them), so neither tool is a lock-in for a CSR
app. dx does more (asset hashing, hot reload, bundling for desktop and
mobile) and is the heavier install; Trunk is smaller and only bundles.

**PWA.** Neither framework makes a manifest or a service worker. Both need a
hand-written `manifest.webmanifest`, icons and a small service worker:
cache-first for the hashed wasm and JS, network-first for `index.html`. dx
copies a `public/` folder into its output; Trunk copies files marked
`data-trunk rel="copy-file"`. Both hash the wasm and JS file names. The
gateway serves the result as static files either way.

**SSR and hydration.** Both have it, both on axum: Dioxus 0.7 "fullstack"
(SSR with hydration, server functions, static generation, experimental wasm
bundle splitting), built by dx; Leptos 0.8 `ssr` and `hydrate` features with
`leptos_axum` and an islands mode for partial hydration, built by
cargo-leptos. The web client sits behind the gateway's login and shows live
data, so plain client-side rendering is enough, and the gateway (hyper, not
axum) only needs to serve static files. SSR does not decide this.

**Hosting a JS chart.** Neither spike app has a chart. Both would host
TradingView Lightweight Charts 5.4 (keeping its required attribution
visible) or KLineChart the same way: a small JS module imported with
`#[wasm_bindgen(module = "/js/chart.js")] extern "C" { fn mount_chart(el:
&web_sys::Element) -> JsValue; fn set_bars(chart: &JsValue, bars: &str); }`,
fed with the core's chart JSON contract. The element comes from:

- Dioxus: `div { onmounted: move |e| chart.set(Some(mount_chart(&e.as_web_event()))) }`
  (`dioxus::web::WebEventExt` gives the element), updates from `use_effect`; or
  `document::eval` with `dioxus.send` / `dioxus.recv` for a JS-only bridge.
- Leptos: `let el = NodeRef::<Div>::new();` with `<div node_ref=el/>` and
  `Effect::new(move |_| if let Some(div) = el.get() { mount_chart(&div); })`.

Same effort in both.

**Maturity.** Both are active, both have a major version coming, so either
choice means one migration in 2027.

- Dioxus: 0.7.0 on 31 Oct 2025, 0.7.10 on 30 Jul 2026, no library release
  since; dx 0.7.12 on 10 Dec 2026. 0.8 in alpha since May 2026 (alpha.4 on
  27 Nov 2026). 4.4 million downloads, 1.7 million in the last 90 days.
  Versioned guide at dioxuslabs.com/learn/0.7.
- Leptos: 0.8.0 on 1 May 2025, 0.8.23 on 31 Oct 2026, more than one patch
  release a month. 0.9 at rc2 (4 Dec 2026). 7.1 million downloads, 2.4
  million in the last 90 days. The Leptos book and docs.rs.

## Recommendation

**Keep Dioxus 0.7**, with three conditions: pin dx to the Dioxus version,
always build releases with `--debug-symbols false`, and add a wasm size
budget to CI.

The reason is the rendering model. The web client is mostly flinttrade-view
view models put on screen, and prices change many times a second. Dioxus
shows plain data correctly by default, with fewer lines; Leptos needs every
changing field wired to its own signal or store, and the easy mistake there
shows a stale price without any error. For a one-person project on a
trading screen, correct by default is worth more than the size and
rebuild-time gains. `dx serve`'s markup hot reload also suits the
UI-heavy work ahead.

Leptos is measurably better on size (76 KiB less brotli on a first visit)
and on Rust rebuilds (1.3 s against 4.8 s). Neither gap is large enough on
its own to change the plan.

**What would change the call:**

- A real-phone test (mid-range Android, 4G) where the larger wasm adds a
  noticeable delay before the positions show, or a first-load budget below
  about 200 KiB brotli. Then Leptos.
- Dioxus 0.8 still in alpha by the time the web client starts in earnest,
  or dx again lagging or clashing with the library version. Then Leptos 0.9.
- The order ticket or option chain growing heavy enough that Dioxus's
  re-render and diff shows up in profiles, where Leptos's fine-grained
  updates would avoid the work.
- A Dioxus release that drops the debug-symbols default or shrinks the
  runtime would only strengthen the call.

## Not verified

- **No real browser.** This sandbox has no Chromium and browser downloads
  are switched off, so there are no screenshots at 390×844 or 1024×1366, and
  the phone and tablet layouts (CSS media queries) were not seen. The apps
  ran in jsdom instead (`tools/check.sh`), which ran the real wasm, the timer
  and the event handlers, but does no layout. `tools/check.mjs` can save the
  rendered page as static HTML for a look in any browser.
- Start-up time and memory on a real phone.
- PWA install and offline use, SSR and hydration: described from the
  documentation, not built.
- A trimmed Dioxus feature set: dropping the default `devtools` and `logger`
  features did not compile (`dioxus-web` errors) and was not pursued.
