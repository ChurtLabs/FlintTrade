# Rust workspace

FlintTrade is moving from Python and React to one native Rust app. The Cargo workspace at the repository root is where that app grows, crate by crate. Today's code under `packages/` keeps running until each part has a Rust replacement.

## Layout

```text
Cargo.toml          the workspace
rust-toolchain.toml Rust 1.99.0, pinned
deny.toml           cargo-deny policy: licences, advisories, sources
crates/
  core/             flinttrade-core: the trading model and its rules, with no input or output
  golden/           flinttrade-golden: records and replays golden contracts (temporary)
  py/               flinttrade-py: PyO3 bindings, built by packages/core/native as flinttrade_native
apps/               flinttrade-desk (the app) and flinttrade-cli, when they land
xtask/              cargo xtask: build, release and check tasks
```

More crates join as the migration reaches them: flinttrade-store, flinttrade-brokers, flinttrade-models, flinttrade-backtest, flinttrade-automation, flinttrade-studio, flinttrade-runtime and flinttrade-ui. The PyO3 tick engine in `packages/core/ticks` keeps its own lock until it moves into flinttrade-backtest.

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

## Moving Python logic into flinttrade-core

Phase 1 moves FlintTrade's pure logic (sessions, instruments, option maths, order maths and charges, data-quality filters, indicators, broker mapping) into `flinttrade-core`, one module at a time. Each move follows the same steps:

1. Record golden vectors from today's Python: inputs and outputs as JSON under `crates/core/tests/vectors/`, written by a recorder script so they can be recorded again.
2. Write the Rust module. Its tests replay the vectors and add property tests, and the maths is checked against an independent reference where one exists.
3. Point the Python callers at Rust through `flinttrade-py` (the `flinttrade_native` Python module from `packages/core/native`), then delete the Python copy.

Where today's copies disagree with each other, or with an exchange's own rules, the Rust version follows the exchange and the difference goes in the register below. Phase 1 is finished only when the register is empty or each entry is signed off.

### Moved so far

**Technical indicators (`flinttrade_core::indicators`).** Every indicator FlintTrade uses today: the compute route's list, the screener's MACD, RSI, EMA and session VWAP bands, the backtest's EMA, DEMA, Supertrend and Laguerre RSI, the AI pipeline's streaming EMA, MACD and RSI, and the screener's pivot levels (standard, Fibonacci, Woodie, Camarilla, DeMark). Each is a batch function over a slice of `f64`; the averages, RSI, MACD, stochastic, ATR, Bollinger Bands, ADX/DMI, Supertrend, Parabolic SAR, OBV, VWAP and VWAP bands also have a state type that takes one bar at a time and gives the batch numbers bit for bit. `catalogue` names them by code with named parameters, for the route and the bindings. Warm-up, seeding and NaN handling follow `flinttrade_indicators`; sums follow NumPy's pairwise order so most results are bit-identical. Vectors: `scripts/record_core_vectors/indicators.py` writes `crates/core/tests/vectors/indicators/` from three fixed series (synthetic with gaps, flat bars and zero volume; five NIFTY-like sessions; a ramp), and records TA-Lib numbers as an independent check (`--talib`, run from a throwaway virtualenv; TA-Lib is never a dependency). Indicators in the package that nothing calls (NATR, CMO, BOP, DPO, Connors RSI and the like) are not ported. The Python callers still use the Python copies until `flinttrade_native` ships in the Docker image and the desktop app.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| indicators::volume | OBV leaves an unchanged close alone; the Python package adds the volume (`>=`). The terminal chart and TA-Lib leave it alone. | Granville's definition; TA-Lib | open |
| indicators::momentum | Stochastic RSI over a flat RSI window gives 0.5 on the 0..1 scale (%K 50); the Python gives 50 on that scale, so %K reads 5000. | The rest of the window's scale | open |
| indicators | A period below 1 is refused (`bad_period`) everywhere, and MACD with fast not below slow (`bad_parameter`). The Python computes RSI, ATR, VWMA, historical volatility and Supertrend with period 0, divides by zero in ADX and RMA, and computes MACD with fast >= slow (its streaming MACD refuses it). | Fail closed | open |
| indicators::average | TRIMA with an even period spans one bar fewer (two SMAs of ceil(period/2)); TA-Lib uses period/2 and period/2 + 1. Kept as the Python; the route's default is 20. | TA-Lib | open |
| indicators::volume | A/D starts at 0 and leaves out the first bar's flow; TA-Lib counts it. Kept as the Python. | TA-Lib | open |
| indicators::momentum | TRIX is the change in a triple EMA of the log close times 10,000; TA-Lib's is the percentage change of a triple EMA of the close. Kept as the Python. | TA-Lib | open |
| indicators (backtest copies) | The backtest helpers (`strategies/_indicators.py`, `strategies.py`, `base_strategy.py` and per-strategy copies) seed EMA and MACD with the first value, fill warm-ups with 0 (SMA, Bollinger, ATR, Donchian) or 50 (RSI), take the first true range as 0, and build Supertrend on an SMA of true range. Rust follows the indicator package; `EmaSeed::FirstValue` is there for a caller that must keep the first-value seed. | The indicator package (Wilder, SMA seed) | open |
| indicators (AI copies) | The autonomous agent's RSI leaves out the latest bar and its ATR seeds from the second bar. The regime detector's and market scanner's Bollinger use the sample deviation; the scanner's RSI averages the last changes simply (Cutler) and its ATR is a simple mean. Rust: Wilder, population deviation. | Wilder; Bollinger | open |
| indicators (chart copies) | The terminal's chart maths: RSI with no losses reads 99.01, not 100; Williams %R over a flat window reads 0 (Python -50); Hull rounds the square-root period (Python floors); Supertrend always starts up; SAR moves the extreme point before checking a flip; VWAP restarts each UTC day and counts missing volume as 1; ATR starts from the second bar. Rust follows the indicator package. | The indicator package; IST sessions | open |
| indicators::trend | The Python streaming Supertrend reports direction with -1 for up and starts up when the close equals the lower band; the batch function and the Rust state use `true` for up and a strict comparison. | The batch function | open |
| indicators::trend | Ichimoku leading spans are not shifted forward (as in the Python package); the chart and the backtest copy shift them by the displacement. The caller plots them displaced. | The indicator package | open |
| indicators::pivots | Levels are not rounded; the screener rounds to two places with Python's half-to-even. Rounding to the paisa or the tick is the caller's. | Exchange tick size | open |
| indicators (route) | The compute route's `parabolic_sar` always answers "indicator calculation failed" (it passes the value-and-trend pair to a list converter), and its `vwap` never restarts at 09:15 (it passes no timestamps). Rust computes both; fix when the route moves. | The indicator package | open |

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
