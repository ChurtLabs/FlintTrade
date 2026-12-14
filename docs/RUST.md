# Rust workspace

FlintTrade is moving from Python and React to one native Rust app. The Cargo workspace at the repository root is where that app grows, crate by crate. Today's code under `packages/` keeps running until each part has a Rust replacement.

## Layout

```text
Cargo.toml          the workspace
rust-toolchain.toml Rust 1.99.0, pinned
deny.toml           cargo-deny policy: licences, advisories, sources
crates/
  core/             flinttrade-core: the trading model and its rules, with no input or output
  backtest/         flinttrade-backtest: the tick engine (bar replay, fills, strategies, metrics, Monte Carlo)
  backtest-py/      flinttrade-backtest-py: PyO3 bindings, built by packages/core/ticks as tick_engine
  golden/           flinttrade-golden: records and replays golden contracts (temporary)
  py/               flinttrade-py: PyO3 bindings, built by packages/core/native as flinttrade_native
  store/            flinttrade-store: the workspace on disk, its SQLite databases, snapshots and restore
apps/               flinttrade-desk (the app) and flinttrade-cli, when they land
  desk-spike/       Phase 0 toolkit spike, outside the workspace with its own lock; see its README
xtask/              cargo xtask: build, release and check tasks
```

More crates join as the migration reaches them: flinttrade-brokers, flinttrade-models, flinttrade-automation, flinttrade-studio, flinttrade-runtime and flinttrade-ui. Every crate shares the one `Cargo.lock` and `rust-toolchain.toml` at the root.

### The tick engine

`flinttrade-backtest` is the tick engine as plain Rust: the bar-by-bar simulator, the pairs, options and multi-leg spread strategies, the metrics, the session tracker and Monte Carlo. It has no Python dependency, so `cargo test -p flinttrade-backtest` needs no interpreter. `flinttrade-backtest-py` wraps it for Python as the `tick_engine` module, with the same classes, signatures, reprs and errors as before the move; `packages/core/ticks` is the maturin package that builds it. The engine keeps its own copies of the NSE session clock, the Black-Scholes Greeks and the EMA, unchanged; moving them onto `flinttrade-core`'s sessions, option maths and indicators is a follow-up once those modules land, checked against the engine's tests and the tick_engine Python suite.

### Storage

`flinttrade-store` owns the workspace on disk. It resolves the workspace exactly as the backend does (`FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`, then the platform default), claims it with the same two kernel locks the backend holds, `<parent>/.<name>.backend-instance.lock` and `backend_instance.lock`, and opens SQLite databases with the backend's pragmas (WAL, `synchronous` NORMAL or FULL, foreign keys on). While the Python backend is running, the store's commands refuse to touch the workspace, and the backend will not start while one of them holds it.

Before every migration the store takes a snapshot: a copy of every file in the workspace under `snapshots/<tag>-<UTC time>/`, with SQLite databases copied through SQLite's online backup and a `manifest.json` of sizes and SHA-256s. Restoring checks the whole snapshot first and changes nothing if any file is missing or altered; it then puts each file back and moves whatever it replaces, including files the snapshot never had, into `snapshots/.replaced-<UTC time>/`, so a restore never deletes anything. Snapshots leave out `logs/`, lock files and SQLite's `-wal`, `-shm` and `-journal` files.

```bash
cargo run -p flinttrade-store -- snapshot --tag 0.9.0     # stop FlintTrade first
cargo run -p flinttrade-store -- list
cargo run -p flinttrade-store -- verify <name>
cargo run -p flinttrade-store -- restore <name>
```

The vault, every SQLite schema and the DuckDB store join the crate next, each reading and writing the files today's Python code writes, unchanged. The command moves into `flinttrade-cli` when that app lands.

## Rules

- `flinttrade-core` does no input or output. Brokers, feeds, storage, the clock and models reach it through traits or arguments. It builds for `wasm32-unknown-unknown`, so it has no threads, files or OS randomness, and "now" is always passed in.
- `flinttrade-core` holds codes, never display text. Sides, products and order types are stable codes; the UI turns them into words. A test fails if a core type gains a `Display` impl other than an error diagnostic.
- Prices and quantities inside `flinttrade-core` are `rust_decimal::Decimal`. Times carry IST (UTC+05:30) explicitly. en-IN number and date formatting lives in the UI, never in the core.
- No `unsafe` code. The workspace forbids it.
- Money and quantities are integer paise and integer lots at the broker and safety boundary, never `f64`.
- rustfmt, clippy warnings and cargo-deny findings fail CI.

## Checks

```bash
cargo xtask check    # what CI runs: fmt, clippy, tests, cargo-deny, cargo-audit
cargo xtask lint     # fmt --check and clippy only
cargo xtask test     # cargo-nextest
cargo xtask fmt      # format everything
cargo xtask wasm     # build flinttrade-core for WebAssembly (run `rustup target add wasm32-unknown-unknown` once first)
```

`cargo xtask check` needs `cargo-nextest`, `cargo-deny` and `cargo-audit` installed. CI runs the `rust-workspace` job in `test.yml` on any change under `crates/`, `apps/` or `xtask/`, and `supply-chain.yml` runs cargo-audit for the workspace with the reviewed allowlist in `supply-chain/cargo-audit-allowlist.yml`.

## Python extensions

Two PyO3 extensions are a required part of FlintTrade: `tick_engine` (`packages/core/ticks`, built from `crates/backtest-py`) and `flinttrade_native` (`packages/core/native`, built from `crates/py`). Both are `cp314-abi3` modules built by maturin from the root workspace.

- **Source checkouts.** `uv sync` compiles both, so it needs the pinned toolchain. Their tests import them directly and fail when one is missing. CI installs the toolchain before every Python sync.
- **Desktop app.** `.github/workflows/native-wheels.yml` builds wheels for macOS (universal2), Windows x64 and Linux x64 and ARM64, and the release workflow packs each set into its installer with a `manifest.json` of SHA-256s and source digests. The installer also records the exact commit those wheels were built from (`source-ref.json`), and the shell checks out only that commit, so the backend source and the extensions always come from the same release and change together when the app updates. The first-launch bootstrap installs a wheel offline only when its source digest matches the checkout, and treats any mismatch, or an installer with no wheels, as a broken install that needs a reinstall; [docs/DESKTOP.md](DESKTOP.md#rust-extensions) has the details. `flinttrade-native-wheels.py` in the bootstrap resources computes the digest.
- **Docker.** The `native-builder` stage of the `Dockerfile` builds both wheels with the pinned toolchain, and the runtime image installs them and checks they import. The runtime image has no Rust toolchain.

The wheels are never published to PyPI. The backtest engine's `auto` mode still falls back to its Python engine when `tick_engine` is missing; the Phase 1 callers import `flinttrade_native` unconditionally.

## Moving Python logic into flinttrade-core

Phase 1 moves FlintTrade's pure logic (sessions, instruments, option maths, order maths and charges, data-quality filters, indicators, broker mapping) into `flinttrade-core`, one module at a time. Each move follows the same steps:

1. Record golden vectors from today's Python: inputs and outputs as JSON under `crates/core/tests/vectors/`, written by a recorder script so they can be recorded again.
2. Write the Rust module. Its tests replay the vectors and add property tests, and the maths is checked against an independent reference where one exists.
3. Point the Python callers at Rust through `flinttrade-py` (the `flinttrade_native` Python module from `packages/core/native`), then delete the Python copy.

Where today's copies disagree with each other, or with an exchange's own rules, the Rust version follows the exchange and the difference goes in the register below. Phase 1 is finished only when the register is empty or each entry is signed off.

Golden vectors live in `crates/core/tests/vectors/<module>/`, written by `scripts/record_core_vectors/<module>.py` (run it with `uv run python`). Each vector holds today's Python answer under `python`; where Rust deliberately differs it also holds `rust` and the name of its register row. The Rust tests expect `rust` where present and `python` otherwise, and the parity tests in `packages/core/native/tests/` check both halves.

### Broker field mappings

`flinttrade_core::brokers` holds one module per broker FlintTrade serves (Dhan, Upstox, Kotak Neo, INDmoney, Delta Exchange, Groww). Each translates FlintTrade's codes to and from the broker's own field values: exchange and segment, side, product, order type, validity, option kind, order status, instrument tokens and keys, quantities and error kinds. Every `to_*` and `from_*` function is total and fails closed: an unknown broker value is a `BrokerMapError` with a stable code, never a guess. Instrument data such as lot size is an argument. Quantities go to every broker in units, and a derivative quantity must be a whole number of lots. `brokers::wire` is the string boundary that `flinttrade_native.broker_map` and the vector tests use. Vectors are recorded by `scripts/record_core_vectors/brokers.py` into `crates/core/tests/vectors/brokers/`. A case where Rust deliberately differs from today's adapter names its register row below.

Groww reads and writes only the values in its API annexure (NSE/BSE with CASH/FNO, CNC/MIS/NRML, LIMIT/MARKET/SL/SL_M, DAY); MCX and IOC are refused until Groww documents them. Open interest carries its unit per broker feed (`oi_unit`): contracts, units or unknown, and every feed is unknown until its broker documents it.

The gateway's broker mappings call `flinttrade_native.broker_map` through thin adapters in `brokers/_native_map.py`. An adapter keeps today's reading where Rust differs and the register row is not signed off: Dhan answers are upper-cased before the read; Kotak emergency segment reads stay exact-case; Upstox reads product `D` as CNC or NRML by exchange or segment; the Upstox and Kotak streams keep a segment they do not know; Delta keeps its own status, attempt-state, contract-size and option-expiry readings; Groww keeps its own exchange, product, order-type, validity and symbol tables until its open rows are settled. `test_native_vector_parity.py` expects the Rust answer only for rows marked signed off.

### Chart and link-bus contracts

`flinttrade_core::chart` holds the payloads charts read and write: bar series, indicator requests and answers (multi-line outputs by series role, gaps as `null`, at most 2000 bars), the OI overlay, stored drawings (a tagged enum, anchors as a time and a `Decimal` price, style as a colour, width and line-style code; the envelope is version 1) and the saved view and chart preferences. `flinttrade_core::link` holds the link bus: the four colour channel codes, the FDC3 instrument and position contexts and the intent codes. Chart times are whole Unix epoch seconds, read in IST through `flinttrade_core::ist`. Anything the contracts cannot read fails closed with a stable fault code (`contract::Fault`). `scripts/record_core_vectors/chart.py` records the vectors in `crates/core/tests/vectors/chart/` from the Python routes and, through Node, the terminal's TypeScript. The Python callers and the terminal still use their own copies.

### Market-data filters

**Market-data filters (`flinttrade_core::data`).** One bar check (`bar::check_bar`: positive prices, open and close inside `[low, high]`, volume and open interest not negative; `bar::check_ascending` for order), one staleness rule (`fresh::check_age`: an observation is stale when the reference time minus its exchange time exceeds the limit, and from the future when it is more than 5 seconds ahead; `check_tick` records ticks up to 5 minutes old, `check_live` counts data as live up to 2 minutes, `check_bar_ready` lets a bar be used from its end until two intervals and a minute after its open, four days and a minute for daily bars), and one time convention (`time`): instants are IST, text without a zone is the IST wall clock, epochs are read by size and must fall in 2000 to 2100; a bar is labelled by its open and covers `[open, end)` on a grid from the session open, never crosses IST midnight and ends early at the session close; a daily bar is labelled by IST midnight; a tick carries its exchange time and its receive time. Checks answer stable codes and take "now" as an argument. These rules were spread over the historical normaliser, the backtest loader, the data contracts, the tick recorder, order flow, the AI signal pipeline and the historical aggregation; the rows below list where they disagreed. Vectors: `scripts/record_core_vectors/data.py` writes `crates/core/tests/vectors/data/`.

`bar::check_bar` takes the instrument's `PriceSign`: positive prices, except commodity futures, which may price at or below zero.

Python callers read these rules through `flinttrade_core.market_data`, a thin adapter over `flinttrade_native`; the historical normaliser, the backtest loader, the data contracts, the tick recorder, order flow and the AI signal pipeline no longer keep their own copies. Bar aggregation takes interval codes.

### Technical indicators

**Technical indicators (`flinttrade_core::indicators`).** Every indicator FlintTrade uses today: the compute route's list, the screener's MACD, RSI, EMA and session VWAP bands, the backtest's EMA, DEMA, Supertrend and Laguerre RSI, the AI pipeline's streaming EMA, MACD and RSI, and the screener's pivot levels (standard, Fibonacci, Woodie, Camarilla, DeMark). Each is a batch function over a slice of `f64`; the averages, RSI, MACD, stochastic, ATR, Bollinger Bands, ADX/DMI, Supertrend, Parabolic SAR, OBV, VWAP and VWAP bands also have a state type that takes one bar at a time and gives the batch numbers bit for bit. `catalogue` names them by code with named parameters, for the route and the bindings. Warm-up, seeding and NaN handling follow `flinttrade_indicators`; sums follow NumPy's pairwise order so most results are bit-identical. Vectors: `scripts/record_core_vectors/indicators.py` writes `crates/core/tests/vectors/indicators/` from three fixed series (synthetic with gaps, flat bars and zero volume; five NIFTY-like sessions; a ramp), and records TA-Lib numbers as an independent check (`--talib`, run from a throwaway virtualenv; TA-Lib is never a dependency). Indicators in the package that nothing calls (NATR, CMO, BOP, DPO, Connors RSI and the like) are not ported.

The compute route, the screener (multi-timeframe MACD, RSI and EMA, session VWAP bands, pivot levels), the backtest indicator helpers and the AI pipeline's streaming EMA, MACD and RSI call `flinttrade_native.indicator`, `pivot_levels` and the `*State` types. The backtest helpers use the standard definitions (NaN warm-ups, EMA and MACD seeded with the SMA, Supertrend on Wilder's ATR). The ported Python modules, the Numba kernels and the indicator vector recorder are deleted; `flinttrade_indicators` keeps seasonality, signals, statistics and the Pine converter. Parabolic SAR now computes, and VWAP restarts at the session open.

### Instruments

**Instruments** (`flinttrade_core::instrument`). An instrument is identified by exchange segment and token. Expiry is a date, strike and tick are decimals, and the kind is a code (`EQ`, `INDEX`, `FUT`, `CE`, `PE`). Lot terms follow MCX's three quantities, which also cover NSE and BSE: lot size, price units per lot, and each broker's quantity convention (`LOTS` or `UNITS`), with dated revisions. Each instrument carries its settlement kind (`CASH` or `DELIVERY`). One index table (`instrument::index`) holds every index code and its exchange spellings. Contract symbols are read in one of two spellings the caller names: canonical (`NIFTY28MAR2420800CE`) or exchange (`NIFTY25APR24500CE` monthly, `NIFTY2541724500CE` weekly). On NSE and BSE cash every symbol is equity, even one ending in `CE` or `PE`. Lot sizes reconciled from instrument-master rows, and lookups over a table the caller loads, are here too; downloading and caching the masters stay in Python. Replaces `symbol_utils.py`, the pure parts of `instrument_lots.py`, and the symbol parts of `symbol_converter.py` and `order_rules.py` once callers move.

`PriceSign` says which side of zero a contract's price may lie: `ANY` for commodity futures, `POSITIVE` otherwise. `commodity_class` sorts commodity underlyings into non-agri and agri for the session hours.

`symbol_converter.py` is deleted and `instrument_lots.py` wraps `flinttrade_native` for the pure parts; downloading and caching the masters stay in Python. `symbol_utils.py` remains only for the order path's symbol reads, which follow today's readings until orders read symbols through the instrument module. The instrument vector recorder, which needed the Python copies, is deleted; the committed vectors stay.

### Option maths

`flinttrade_core::options` replaces six copies: `greeks.py`, `portfolio_greeks.py` (`_bs_rho`), `options_payoff.py` and `vol_surface.py` in the screener, the tick engine's `strategies/options.rs` and the terminal's `optionsMath.ts`. Black-76 on the forward is the model; Black-Scholes on spot is there only so today's callers can be checked. The caller passes the forward (for MCX, the option's own month's future) and the expiry cut-off; the maths never reads the clock. Conventions: Greeks per unit of underlying, vega per volatility point, theta per calendar day (365), rho per rate point. After the cut-off a contract is settled: price is intrinsic, delta 1 or 0, every other Greek 0. Implied volatility answers "no IV" with a reason code rather than a number. Payoffs at expiry are exact (piecewise linear), with unbounded profit or loss marked as such, and probability of profit is the lognormal integral at the forward and the IV. Open interest carries its unit, contracts, units or unknown.

The risk-free rate is one dated setting, the 91-day Treasury bill yield, passed in as `RiskFreeRate` (the rate and the date it applies from); nothing in core holds a figure or a default. `oi::gamma_exposure` and `oi::max_pain` answer nothing when an open-interest unit is unknown.

Vectors are recorded with `uv run python scripts/record_core_vectors/options.py`; the independent reference (py_vollib) is recorded from a throwaway environment outside the repository, as that script's docstring shows. The Rust tests also check against the `implied-vol` crate (Jäckel's "Let's be rational"), a dev-dependency only; the production solver is our own so the core's dependency list stays short and the reference stays independent of what it checks.

The screener's Greeks, portfolio Greeks, payoff and volatility surface call `flinttrade_native` through `flinttrade_native.options`. The rate comes from the `risk_free_rate` setting in `workspace.json` (`flinttrade_core.risk_free_rate`), seeded at 6.1449% applying from 9 Dec 2026 from the RBI's press release; it has no screen yet and needs refreshing weekly. A request that passes a bare `interest_rate` without its date is refused with `RATE_UNDATED`. GEX and max pain answer `available: false` with `OI_UNIT_UNKNOWN` until a broker documents its OI unit, and the OI overlay then carries a `null` max-pain strike. The synthetic future, the arbitrage scanner and the Sharpe ratio still use their own 7% figures; the tick engine's `strategies/options.rs` and the terminal's `optionsMath.ts` still hold copies.

### Order maths

**Order maths (`flinttrade_core::orders`).** Order rules (`rules`), tick rounding (`tick`), statutory charges (`charges`), freeze limits and whole-lot splitting (`freeze`), static lot sizes (`lots`), contract expiry weekdays (`expiry`) and the typed order status (`status`). `order_rules.json` and `indian_charges.json` stay where the Python and the terminal read them; the crate embeds them by relative path with `include_str!`, and `scripts/check_changes.py` runs the Rust checks when either changes. The freeze, lot and expiry tables, which were Python dictionaries, are JSON under `crates/core/data/orders/`, and a parity test checks they still equal the Python ones. Vectors: `scripts/record_core_vectors/orders.py` writes `crates/core/tests/vectors/orders/`. Rule results carry the message template and typed values; filling in words and rupee signs is the caller's job.

A price at or below zero is a real price only for commodity futures (`rules::order_price_sign`). `freeze::admit_quantity` refuses an unknown freeze except on stock F&O; `freeze::parse_nse_freeze_file` reads NSE's `qtyfreeze.csv` (`S.No.,SYMBOL,VOL_FRZ_QTY`) for a later daily loader.

`flinttrade_core.order_rules`, `flinttrade_core.indian_charges` and `flinttrade_engine.qty_freeze` call `flinttrade_native` through thin adapters. The adapters keep today's readings that no signed-off row changes: an order with no order type is read as MARKET and meets only the rows for every order type; an order with no exchange meets only the rows for every exchange; a side other than BUY or SELL is read as before; a bare index, commodity or currency name, or a spelt FUT contract, on a derivatives exchange reads as a future; a contract with no known lot size passes the quantity check, and an unknown freeze is not a refusal on cash, crypto or unnamed segments. Every order and every modify goes through the order rules as before.

### Sessions

`flinttrade_core::session` ports `flinttrade_engine.market_hours` and the pure part of the scheduler's calendar: standard and special-session hours, the NSE cash phases and closing auction, the dated NFO and BFO close by contract (15:30, 15:40 from 3 Aug 2026, 15:45 from 7 Dec 2026 with expiring index contracts at 15:30), order admission (`session_decision`, `admit_session`, `is_market_open`), the holiday calendar and the runner's window (`session_active`, square-off, `next_open`, `next_close`), the Muhurat notes and deploy freezes. Every function takes the IST instant. Reading a contract symbol stays with the instrument module: the rules take its underlying kind and expiry. `scripts/record_core_vectors/session.py` records the vectors; `packages/core/native/tests/test_native_session.py` checks the bindings against the Python live.

Phase and admission codes follow NSE's FAQs: pre-open 09:00–09:10 (market and limit orders to 09:05, limit only to 09:08), matching 09:10–09:12, buffer 09:12–09:15, from 7 Sep 2026, with the F&O pre-open only for eligible futures; closing auction reference 15:30–15:31, entry 15:31–15:40, limit only from 15:36. NSE NCO non-agri contracts close at 23:55 from 2 Nov 2026 to 12 Mar 2027. On weekday special sessions the runner follows admission.

`flinttrade_engine/market_hours.py` is deleted; callers go through `flinttrade_engine.sessions`, a thin adapter over `flinttrade_native`, and the session vector recorder is deleted. Callers pass `pre_open=False` until F&O pre-open eligibility is wired, and the market-timings route answers phase codes.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| brokers (`brokers-raw-passthrough`) | Delta Exchange and Groww (and other adapters' fallbacks; a Groww side such as `B`): a broker value the adapter does not know is passed through as if it were a FlintTrade code. Rust refuses it. | The broker's API documentation | signed off 13 Dec 2026 |
| brokers (`delta-order-type`) | Delta Exchange: any stop (take-profit included), or an unknown order type with a stop, reads as SL. Rust accepts only `stop_loss_order` on a limit or market order. | Delta Exchange API documentation | signed off 13 Dec 2026 |
| brokers (`delta-symbol-prefix`) | Delta Exchange: any `EXCHANGE:` prefix is stripped from a symbol. Rust accepts only `CRYPTO:`. | FlintTrade's own symbol format | signed off 13 Dec 2026 |
| brokers (`dhan-index-segment`) | Dhan: `IDX_I` is read back as NSE_INDEX, BSE indices too. Rust refuses `IDX_I` as ambiguous and reads indices from the scrip master's exchange and segment. | Dhan scrip master and API documentation | signed off 13 Dec 2026 |
| brokers (`dhan-option-kind-blank`) | Dhan: an unrecognised `drvOptionType` silently becomes blank (not an option). Rust refuses it. | Dhan scrip master | signed off 13 Dec 2026 |
| brokers (`dhan-statuses`) | Dhan: `PART_TRADED` and `CONFIRM` fall to UNKNOWN in the shared status normaliser. Rust maps them to PARTIALLY_FILLED and TRIGGER_PENDING. | Dhan API documentation | signed off 13 Dec 2026 |
| brokers (`groww-blank-symbol`) | Groww: a blank or padded trading symbol still makes a quote key (`NSE_`). Rust refuses it. | FlintTrade's own symbol format | open (new with the Groww port) |
| brokers (`groww-server-error`) | Groww: a 5xx answer that names no other class reads as a rejected order. Rust reads it as a broker failure (`broker_internal`), since the order may still stand. | Fail closed | open (new with the Groww port) |
| brokers (`groww-undocumented-values`) | Groww: the adapter also sends and reads MCX/`COMMODITY`, validity `IOC`, product `MARGIN` and the order types `SL-M`, `SLM`, `STOP_LOSS_LIMIT` and `STOP_LOSS_MARKET`. Groww's annexure documents only `NSE`/`BSE`, `CASH`/`FNO`, `CNC`/`MIS`/`NRML`, `LIMIT`/`MARKET`/`SL`/`SL_M` and `DAY`; Rust refuses the rest. | Groww trading API annexure | open (new with the Groww port) |
| brokers (`indmoney-scrip-prefix`) | INDmoney: an unknown scrip-code prefix is passed through as the exchange. Rust refuses it. | INDmoney API documentation | signed off 13 Dec 2026 |
| brokers (`indmoney-statuses`) | INDmoney: INITIATED, QUEUED, PROCESSING, MODIFIED and SL-PENDING fall to UNKNOWN. Rust maps them to OPEN and TRIGGER_PENDING, as the adapter's own attempt states do. | INDmoney API documentation | signed off 13 Dec 2026 |
| brokers (`mtf-read-as-nrml`) | Kotak Neo and Upstox: product MTF is read back as NRML. Rust reads MTF, which FlintTrade has. | The brokers' API documentation | signed off 13 Dec 2026 |
| brokers (`oms-open-pending`) | Kotak Neo and Upstox: `open pending` falls to UNKNOWN. Rust maps it to OPEN, as the Kotak Neo adapter's own active set does. | The brokers' API documentation | signed off 13 Dec 2026 |
| brokers (`shared-status-aliases`) | All brokers: the shared status normaliser accepts every broker's aliases for every broker (Kotak Neo `partial`, Upstox `traded`). Rust accepts only each broker's own documented statuses (Groww's `traded`, `complete`, `pending`, `partial`, `canceled`, `expired`, `closed` and `triggered` are refused too). | The brokers' API documentation | signed off 13 Dec 2026 |
| chart::drawing (times) | The terminal keeps a drawing anchor time given as text or a business-day object; Rust takes only whole Unix seconds and drops such a drawing when normalising. | Rust: Unix seconds, as the chart's own bars use | signed off 13 Dec 2026 |
| chart::drawing (version) | The terminal reads stored drawings whatever their `version`; Rust refuses any version but 1. | Rust: the envelope's version | signed off 13 Dec 2026 |
| chart::drawing (kinds) | The terminal drops unknown drawing kinds without a word; Rust strict reading fails with `unknown_drawing_kind`, and normalising drops and reports them. | Rust | signed off 13 Dec 2026 |
| chart::drawing (positions) | The terminal does not check a long or short position's target and stop are on the right sides of the entry; Rust answers `position_order`. | Rust | signed off 13 Dec 2026 |
| chart::layout (range) | The terminal drops a saved view's backward visible range without a word; Rust answers `range_order`. | Rust | signed off 13 Dec 2026 |
| chart::oi | The OI route leaves a strike's `ce_oi_change` and `pe_oi_change` absent or `null` and `pcr` `null` on the live branch; the terminal's types make them numbers. | Python route; Rust keeps them optional | signed off 13 Dec 2026 |
| chart::bar | History candles carry `timestamp` as text in Python and the terminal guesses milliseconds above 10^12; `volume` is optional in Python and a number in the terminal. | Rust: whole seconds, `volume` optional | signed off 13 Dec 2026 |
| chart::indicator | The indicator route answers errors as prose (`unknown indicator: ...`); Rust maps them to codes. | Rust codes; the route's text stays until it moves | signed off 13 Dec 2026 |
| link (channels) | The terminal treats an unknown channel value as no channel; Rust answers `unknown_channel`. | Rust | signed off 13 Dec 2026 |
| link (contexts) | The terminal accepts any `exchange` on an instrument context; Rust takes only a known exchange code. `fdc3.position` has no terminal shape yet, so Rust follows FDC3 2.2. | Rust; FDC3 2.2 | signed off 13 Dec 2026 |
| data::bar (`zero_price`) | Refuses a zero price. The historical normaliser accepts zero and skips its open checks when the open is zero; the backtest loader and the data contracts refuse it. Negative prices are refused everywhere, though MCX crude settled below zero on 20 April 2020: needs an owner decision for commodity futures. | Exchange prices are positive (an option's smallest tick is 0.05) | signed off 13 Dec 2026 |
| data::bar (`close_range`) | Refuses a close outside `[low, high]`. The historical normaliser checks only the open. | OHLC definition | signed off 13 Dec 2026 |
| data::bar (`price_cap`) | No upper price limit. The historical normaliser refuses any price above 10,00,000, which no exchange rule sets and a crypto pair in rupees can pass. | Exchange rules | signed off 13 Dec 2026 |
| data::bar (`nan_price`) | Refuses NaN and infinity (`not_finite`). The historical normaliser lets NaN through, because every comparison with it is false. | Data integrity | signed off 13 Dec 2026 |
| data::time (`epoch_units`) | Reads an epoch of at least 10^17 as nanoseconds, 10^14 as microseconds, 10^11 as milliseconds, else seconds, and refuses anything outside 2000 to 2100 (the tick recorder's rule). The historical normaliser reads anything above 10^10 as milliseconds with no range, so microseconds overflow and 2 x 10^10 seconds lands in 1970; the AI pipeline reads 10^11 and up as milliseconds with no range. | Tick recorder | signed off 13 Dec 2026 |
| data::time (`iso_forms`) | Reads ISO 8601 calendar dates with `T` or a space, `HH:MM[:SS[.fraction]]` and `Z` or `+HH[:MM]`. Python's `fromisoformat` (tick recorder, AI pipeline) also takes compact and week dates and any separator; the historical normaliser takes only five layouts, refusing fractions of a second, `HH:MM` and `Z`. | ISO 8601 as brokers send it | signed off 13 Dec 2026 |
| data::time | Text without a zone is the IST wall clock everywhere. The data contracts refuse it, and the AI pipeline reads a bar time without a zone as IST but a "now" without a zone as UTC. | Indian brokers publish the IST wall clock | signed off 13 Dec 2026 |
| data::time | Instants carry IST with an explicit offset. Tick storage keeps naive UTC and the historical tables keep naive IST strings, so the same column type means two clocks. | One time convention (plan, Phase 1) | signed off 13 Dec 2026 |
| data::time (`pre_open_grid`) | Bars open on a grid from the session open, before the open as well, and the first bar of the day starts at IST midnight. Order flow floors pre-open times on the UTC epoch grid, so 30-minute and hourly bins land on the half hour and a tick at IST midnight lands in a bin dated the day before. QuestDB aggregation aligns to the UTC calendar too, the swing detector labels a bar by its close, and `aggregate_bars` groups every n rows whatever the gaps. | One time convention | signed off 13 Dec 2026 |
| data::time (`daily_label`) | A daily bar is labelled by IST midnight of its date. `aggregate_bars` labels it with its first intraday bar's time (09:15), while broker daily bars and the normaliser use midnight. | One time convention | signed off 13 Dec 2026 |
| data::time | Interval codes are lower-case `<n>m` and `<n>h`, `D` or `1d`, up to one day. The AI pipeline also takes upper case (`5M`, where `M` can mean a month) and several days (`2d`). | Fail closed | signed off 13 Dec 2026 |
| data::fresh (`session_close_bar`) | A bar cut short by the session close (the 15:15 hourly bar) ends at the close and can be used from then. The AI pipeline never counts it as closed, so the last hour of each day never reaches a signal. | Exchange session close | signed off 13 Dec 2026 |
| data::fresh (`previous_session`) | Staleness is by age alone. Order flow also marks a tick from an earlier IST date stale whatever its age. Same answer for every Indian exchange session (all close by 23:55 and the live limit is 2 minutes); differs for 24-hour crypto at IST midnight. | Age rule | signed off 13 Dec 2026 |
| data::fresh | A tick without an exchange time is refused (`no_exchange_time`). The 20-level depth parser fills a missing exchange time with the time it was received; the tick recorder refuses it. | Tick recorder | signed off 13 Dec 2026 |
| indicators::volume | OBV leaves an unchanged close alone; the Python package adds the volume (`>=`). The terminal chart and TA-Lib leave it alone. | Granville's definition; TA-Lib | signed off 13 Dec 2026 |
| indicators::momentum | Stochastic RSI over a flat RSI window gives 0.5 on the 0..1 scale (%K 50); the Python gives 50 on that scale, so %K reads 5000. | The rest of the window's scale | signed off 13 Dec 2026 |
| indicators | A period below 1 is refused (`bad_period`) everywhere, and MACD with fast not below slow (`bad_parameter`). The Python computes RSI, ATR, VWMA, historical volatility and Supertrend with period 0, divides by zero in ADX and RMA, and computes MACD with fast >= slow (its streaming MACD refuses it). | Fail closed | signed off 13 Dec 2026 |
| indicators::average | TRIMA with an even period spans one bar fewer (two SMAs of ceil(period/2)); TA-Lib uses period/2 and period/2 + 1. Kept as the Python; the route's default is 20. | TA-Lib | kept as the Python, signed off 13 Dec 2026 |
| indicators::volume | A/D starts at 0 and leaves out the first bar's flow; TA-Lib counts it. Kept as the Python. | TA-Lib | kept as the Python, signed off 13 Dec 2026 |
| indicators::momentum | TRIX is the change in a triple EMA of the log close times 10,000; TA-Lib's is the percentage change of a triple EMA of the close. Kept as the Python. | TA-Lib | kept as the Python, signed off 13 Dec 2026 |
| indicators (backtest copies) | The backtest helpers (`strategies/_indicators.py`, `strategies.py`, `base_strategy.py` and per-strategy copies) seed EMA and MACD with the first value, fill warm-ups with 0 (SMA, Bollinger, ATR, Donchian) or 50 (RSI), take the first true range as 0, and build Supertrend on an SMA of true range. Rust follows the indicator package; `EmaSeed::FirstValue` is there for a caller that must keep the first-value seed. | The indicator package (Wilder, SMA seed) | signed off 13 Dec 2026 |
| indicators (AI copies) | The autonomous agent's RSI leaves out the latest bar and its ATR seeds from the second bar. The regime detector's and market scanner's Bollinger use the sample deviation; the scanner's RSI averages the last changes simply (Cutler) and its ATR is a simple mean. Rust: Wilder, population deviation. | Wilder; Bollinger | signed off 13 Dec 2026 |
| indicators (chart copies) | The terminal's chart maths: RSI with no losses reads 99.01, not 100; Williams %R over a flat window reads 0 (Python -50); Hull rounds the square-root period (Python floors); Supertrend always starts up; SAR moves the extreme point before checking a flip; VWAP restarts each UTC day and counts missing volume as 1; ATR starts from the second bar. Rust follows the indicator package. | The indicator package; IST sessions | signed off 13 Dec 2026 |
| indicators::trend | The Python streaming Supertrend reports direction with -1 for up and starts up when the close equals the lower band; the batch function and the Rust state use `true` for up and a strict comparison. | The batch function | signed off 13 Dec 2026 |
| indicators::trend | Ichimoku leading spans are not shifted forward (as in the Python package); the chart and the backtest copy shift them by the displacement. The caller plots them displaced. | The indicator package | signed off 13 Dec 2026 |
| indicators::pivots | Levels are not rounded; the screener rounds to two places with Python's half-to-even. Rounding to the paisa or the tick is the caller's. | Exchange tick size | signed off 13 Dec 2026 |
| indicators (route) | The compute route's `parabolic_sar` always answers "indicator calculation failed" (it passes the value-and-trend pair to a list converter), and its `vwap` never restarts at 09:15 (it passes no timestamps). Rust computes both; fix when the route moves. | The indicator package | signed off 13 Dec 2026 |
| instrument (`canonical-impossible-contracts`) | `symbol_utils.parse_option_symbol` and `parse_future_symbol` accept dates that do not exist (`31FEB25`, `99APR25`) and a zero strike. That is how exchange monthly symbols come out wrong: `NIFTY24APR22000CE` reads as a 2022 contract with strike 0, `SENSEX25APR80000CE` as 1980, `CRUDEOIL25APR5000CE` as 2050, and `NIFTY25APR24500CE` as strike 500. `symbol_converter` refuses the impossible dates. Rust refuses them in the canonical spelling and reads exchange symbols only in the exchange spelling. | Exchange contract calendars; NSE, BSE and MCX trading-symbol conventions | signed off 13 Dec 2026 |
| instrument (`canonical-month-in-name`) | `symbol_utils` splits a contract at the first month abbreviation in a stock's name, so it cannot read `INDIAMART` contracts. Rust tries the later splits. | NSE F&O list | signed off 13 Dec 2026 |
| instrument (`hyphenated-underlyings`) | `symbol_utils` cannot read contracts on hyphenated underlyings (`BAJAJ-AUTO24APR259000CE`); `symbol_converter.normalise_base` strips hyphens and spaces from every symbol (`BAJAJ-AUTO` becomes `BAJAJAUTO`), and its parser refuses underlyings with digits (`NIFTYNXT50`, `SENSEX50` contracts). Rust keeps the listed spelling. | NSE and BSE symbol lists | signed off 13 Dec 2026 |
| instrument (`index-names`) | `symbol_utils.normalize_symbol` leaves exchange index names (`NIFTY 50`, `NIFTY BANK`, `NIFTY_BANK`) as they are, so `detect_instrument_type` calls them equity. `symbol_converter.SYMBOL_ALIASES`, `order_rules.underlying_of` and the Dhan and Kotak Neo mappings each keep a different partial index list. Rust has one table: today's `INDEX_UNDERLYINGS` codes, with the exchange names as aliases. | NSE and BSE index names | signed off 13 Dec 2026 |
| instrument (`segments`) | `symbol_utils.exchange_segment` raises for `NCO`, `MCX_INDEX` and `GLOBAL_INDEX`. Rust gives `COM`, `IDX` and `IDX`. | Exchange segment definitions | signed off 13 Dec 2026 |
| instrument (weekly symbols) | `symbol_utils` cannot read exchange weekly option symbols (`NIFTY2541724500CE`) and `detect_instrument_type` calls them equity, while `order_rules.instrument_kind` calls them options. Rust reads them in the exchange spelling. | NSE and BSE weekly expiry convention | signed off 13 Dec 2026 |
| instrument (exchange-blind kinds) | `detect_instrument_type` ignores the exchange, and `order_rules.instrument_kind` calls every non-option symbol on a derivatives segment a future (`ACE` on NFO). Rust's `parse_symbol` reads NSE and BSE cash symbols as equity whatever they end in, and refuses a non-contract on a derivatives segment. | NSE and BSE cash segments list no options | signed off 13 Dec 2026 |
| instrument (monthly futures) | In `NIFTY25APRFUT`, `symbol_utils` reads `25APR` as day 25 with no year; `instrument_lots` reads it as April 2025. Rust's canonical spelling leaves it unresolved; the exchange spelling reads April 2025. | Exchange `YYMMM` convention | signed off 13 Dec 2026 |
| options | Greeks at or after expiry: `greeks.py`, the tick engine and the terminal return every Greek as 0, delta included | Exchange settlement: delta 1 in the money, 0 out of it; others 0 | signed off 13 Dec 2026 |
| options | Zero volatility with time left: the Python copies price undiscounted intrinsic and compare spot with strike | Black-76 limit: discounted forward-contract value, comparing the forward with the strike | signed off 13 Dec 2026 |
| options | `options_payoff._bs_price` takes ln(S/K + 1e-9), shifting prices by about 1e-9 of the strike | Black-76 without the epsilon | signed off 13 Dec 2026 |
| options | `OptionsPayoffEngine` reads maximum profit and loss off a grid of spot ±30%, never reports a side as unbounded, and finds breakevens by interpolation with a 5.0 tolerance | Exact piecewise-linear payoff: extremes over all prices, `UNBOUNDED` where the slope never turns, exact breakevens | signed off 13 Dec 2026 |
| options | `OptionsPayoffEngine` probability of profit is 10,000-path Monte Carlo (seed 42), and the share of grid points in profit when days to expiry is 0 or less | Exact lognormal probability at the forward and the IV | signed off 13 Dec 2026 |
| options | `vol_surface._black76_iv` returns 0 below intrinsic (comparing a discounted price with undiscounted intrinsic) and about 5.0 when it fails to converge; its bracket is 0.1% to 500% | No IV with a reason code; no upper cap | signed off 13 Dec 2026 |
| options | `vol_surface` takes forward = spot and turns puts into calls with undiscounted parity P + S − K; its docstring says r = 0 while it discounts at 6.5% | Forward from the future, put-call parity or carry (with its source code); puts solved as puts | signed off 13 Dec 2026 |
| options | Default risk-free rates differ: 0.07 (`PortfolioGreeks.local_greeks`, `EnhancedPortfolioGreeks`), 0.065 (`OptionsPayoffEngine`, `/payoff/analyse`, `vol_surface`, tick engine), 0 (`gamma_density`, terminal `bsGreeks`) | One dated rate passed in by the caller; the maths has no default. Owner to choose the source | signed off 13 Dec 2026: one dated 91-day T-bill rate, no default |
| options | The tick engine and the terminal use the Abramowitz and Stegun normal CDF (error about 7.5e-8); the terminal reports gamma per 1,000 units | Normal CDF to about 1e-15; gamma per unit | signed off 13 Dec 2026 |
| options | Greeks are spot Greeks in every copy (Black-Scholes delta, theta with the rate term); Python rounds them (delta 4, gamma 6, theta and vega 2 places) | Black-76 forward Greeks, unrounded; rounding belongs to display | signed off 13 Dec 2026 |
| options | GEX and max pain multiply open interest by lot size, assuming the feed gives contracts | Open interest carries its unit; unknown converts to nothing | signed off 13 Dec 2026: unknown unit gives nothing |
| orders::rules | Refuses an unknown exchange, an index segment (`NSE_INDEX` and the like), a blank or unknown order type (`BRACKET`), and a derivatives-exchange symbol that is neither an option nor a future (`RELIANCE` on NFO). The Python guesses future or equity and evaluates. | Fail closed (plan, Phase 1) | signed off 13 Dec 2026 |
| orders::charges | Refuses an unknown exchange and CDS (the Python charges NSE equity-futures rates; the table has no currency rates), `NSE_INDEX` (Python: NSE cash), a bare derivative symbol (`GOLD` on MCX, `NIFTY` on NFO; Python: futures), an unknown product (Python: delivery) and a missing rate row (Python: zero). | Fail closed; the exchange and SEBI rate tables | signed off 13 Dec 2026 |
| orders::charges | Each component is rounded per fill to the paisa, half up, as the Python does. Contract notes are understood to round STT to the whole rupee per note; kept as the Python until confirmed against the STT rules. | STT rules and a broker contract note | signed off 13 Dec 2026: per-fill rounding kept |
| orders::freeze | Refuses a quantity below one, and any quantity when the lot size or freeze limit is unknown (a stock F&O contract with no broker freeze quantity). The Python lets these through. Needs an owner decision: it blocks stock F&O orders until brokers send a freeze quantity. | Fail closed; NSE freeze circular | signed off 13 Dec 2026: unknown freeze refused except stock F&O; NSE freeze-file parser ready |
| orders::freeze | The index freeze limits apply by symbol prefix with no exchange or date: `NIFTY` also matches `NIFTYBEES`, and the table effective 2026-12-01 applies before that day. Kept as the Python. | NSE/FAOP/77683 and the BSE notices | kept as the Python, signed off 13 Dec 2026 |
| orders::rules | The Practice market-price cap is rounded to the paisa, not to the contract's tick, so a simulated fill can sit off the tick grid. Kept as the Python. | Exchange tick size | kept as the Python, signed off 13 Dec 2026 |
| orders::rules | A strike with a decimal point can be read as a date: `NIFTY26DEC24500.5CE` gives expiry 2024-12-26. Kept as the Python. | Exchange contract specification | kept as the Python, signed off 13 Dec 2026 |
| session | NSE commodity (NCO) internationally referenceable non-agri contracts trade 09:00–23:55 from 2 Nov 2026 to 12 Mar 2027. `market_hours.py`, `safety.py` and the scheduler close NCO at 17:00. The Rust port keeps 17:00 until the instrument module can say which commodities are non-agri. | NSE/COM/76446 (circular 58/2026, 21 Sep 2026) | signed off 13 Dec 2026: NCO non-agri closes 23:55 from 2 Nov 2026 to 12 Mar 2027 |
| session | MCX non-agri contracts close at 23:55 from 2 Nov 2026 (US winter time); most agri contracts close at 17:00, cotton, cotton oil and kapas at 21:00. `market_hours.py` closes MCX order entry at 23:30 all year, the scheduler runs to 23:55 with square-off at 23:30, and the tick engine closes at 23:30 with square-off at 23:25. Rust keeps `market_hours.py`. Unverified against MCX's own text: only brokers' copies of MCX circular 550/2026 were reachable. | MCX circular 550/2026 | open: MCX winter close waits for MCX's own circular |
| session | NCDEX's listed hours (`STANDARD_HOURS`) run 10:00–23:30 while its order gate and the scheduler close at 17:00. Rust keeps both tables as they are. Unverified against NCDEX's own timings. | NCDEX trading hours | kept as the Python, signed off 13 Dec 2026 |
| session | The ordinary pre-open is not modelled: NSE cash runs a call auction 09:00–09:15 and F&O a pre-open 09:00–09:10 with a random close in its last two minutes, but `nse_cash_phase` reports 09:00–09:15 as closed. The tick engine flags 09:00–09:15 as pre-market. Rust follows `market_hours.py`. | NSE FAQ on CAS 2.0 (6 Nov 2026), NSE/FAOP/77356 | signed off 13 Dec 2026: pre-open phases and admission modelled from 7 Sep 2026 |
| session | From 7 Dec 2026, market orders cannot be entered, changed or cancelled in the closing auction after 15:36 (limit orders only, 15:36–15:40), but admission reports `auction_entry` for any order 15:31–15:38. | NSE/CMTR/77355; NSE FAQ on CAS 2.0, Q12 | signed off 13 Dec 2026: limit only from 15:36 |
| session | On a weekday special session (20 Oct 2025; the 29 Oct 2027 projection) admission opens NSE, BSE, CDS and BCD 18:15–19:15, but the scheduler's `get_market_session` keeps 09:15–15:30 for them, so `session_active`, `time_to_square_off` and `should_square_off` disagree with admission during the session. NFO and BFO get 09:15–19:15. Rust follows Python. | `market_hours.py` special sessions | signed off 13 Dec 2026: the runner follows admission |
| session | The tick engine's `SessionTracker` (`packages/core/ticks/src/session.rs`) squares NSE off at 15:25 and MCX at 23:25 and closes NSE at a flat 15:30 on every date; the scheduler squares off NSE at 15:15, NFO and BFO 25 minutes before the dated close, and MCX at 23:30. Its cash phase matches. | `market_hours.py` and the scheduler | signed off 13 Dec 2026 |
| session | The terminal's `nseSession.ts`: `derivativeContractCloseMin` has no exit case (an index contract whose expiry the calendar does not list stays shut for exits too), checks for expired contracts only from 7 Dec 2026, and shuts a bare stock name from 7 Dec 2026 (Python: 15:45); `resolveNseCashSession` ignores holidays and Muhurat, so the cash chip reads closed through the 8 Nov 2026 session. | `market_hours.py` | signed off 13 Dec 2026 |

## Golden contracts

A Rust route replaces a Python one only when it answers the same way. `flinttrade-golden` checks that. It sits in front of a running backend as a reverse proxy, writes every HTTP request and WebSocket session it carries to a cassette (one JSON object per line), and later sends those requests to another backend and reports every response that differs.

```bash
cargo run -p flinttrade-golden -- record --out /tmp/session.jsonl   # proxy :5199 -> :5100
cargo run -p flinttrade-golden -- show /tmp/session.jsonl
cargo run -p flinttrade-golden -- replay crates/golden/cassettes/first-run.jsonl --target http://127.0.0.1:5100
```

- **Secrets stay out.** Passwords, PINs, API keys and similar request fields become `${secret:<name>}`. Replay reads them from `--secret name=value` or `FLINT_GOLDEN_SECRET_<NAME>`, and skips an exchange whose secret is missing.
- **Tokens are bound.** A token or cookie a response hands out becomes `${bind:<name>}`, and so does every later use of it. Replay learns the new value from the live response, so a fresh login carries through.
- **Recovery codes and authenticator seeds are redacted** as `${redacted:<name>}` and match any value on replay.
- **Values that move are masked** before comparing: dates and times, UUIDs, long hex ids, and numbers under keys like `*_at`, `*_ms`, `timestamp` and `duration*`. Anything else that moves goes in a `golden.toml` beside the cassette, which can `ignore` paths, compare paths by `shape` only, or `skip` a route.
- **WebSocket sessions** replay their client messages on the recorded timing and pass when the server sends every kind of message it sent when recorded.
- **Event streams** (`text/event-stream`) pass through the recorder live but are not replayed yet.

`replay` exits 1 when any exchange differs or was skipped; `--allow-skips` lets skips pass. Commit only cassettes recorded on a fresh workspace with made-up details, like `crates/golden/cassettes/first-run.jsonl` (made with `crates/golden/sessions/first-run.sh`). Recordings of a Practice or broker session hold account data: keep them on your own machine and never commit them. The `golden-contracts` job in `test.yml` replays the committed cassettes against today's backend whenever Python or Rust code changes. The tool retires once Python is gone.
