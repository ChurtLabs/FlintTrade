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

**Market-data filters (`flinttrade_core::data`).** One bar check (`bar::check_bar`: positive prices, open and close inside `[low, high]`, volume and open interest not negative; `bar::check_ascending` for order), one staleness rule (`fresh::check_age`: an observation is stale when the reference time minus its exchange time exceeds the limit, and from the future when it is more than 5 seconds ahead; `check_tick` records ticks up to 5 minutes old, `check_live` counts data as live up to 2 minutes, `check_bar_ready` lets a bar be used from its end until two intervals and a minute after its open, four days and a minute for daily bars), and one time convention (`time`): instants are IST, text without a zone is the IST wall clock, epochs are read by size and must fall in 2000 to 2100; a bar is labelled by its open and covers `[open, end)` on a grid from the session open, never crosses IST midnight and ends early at the session close; a daily bar is labelled by IST midnight; a tick carries its exchange time and its receive time. Checks answer stable codes and take "now" as an argument. These rules were spread over the historical normaliser, the backtest loader, the data contracts, the tick recorder, order flow, the AI signal pipeline and the historical aggregation; the rows below list where they disagreed. Vectors: `scripts/record_core_vectors/data.py` writes `crates/core/tests/vectors/data/`. The Python callers still use the Python copies until `flinttrade_native` ships in the Docker image and the desktop app.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| data::bar (`zero_price`) | Refuses a zero price. The historical normaliser accepts zero and skips its open checks when the open is zero; the backtest loader and the data contracts refuse it. Negative prices are refused everywhere, though MCX crude settled below zero on 20 April 2020: needs an owner decision for commodity futures. | Exchange prices are positive (an option's smallest tick is 0.05) | open |
| data::bar (`close_range`) | Refuses a close outside `[low, high]`. The historical normaliser checks only the open. | OHLC definition | open |
| data::bar (`price_cap`) | No upper price limit. The historical normaliser refuses any price above 10,00,000, which no exchange rule sets and a crypto pair in rupees can pass. | Exchange rules | open |
| data::bar (`nan_price`) | Refuses NaN and infinity (`not_finite`). The historical normaliser lets NaN through, because every comparison with it is false. | Data integrity | open |
| data::time (`epoch_units`) | Reads an epoch of at least 10^17 as nanoseconds, 10^14 as microseconds, 10^11 as milliseconds, else seconds, and refuses anything outside 2000 to 2100 (the tick recorder's rule). The historical normaliser reads anything above 10^10 as milliseconds with no range, so microseconds overflow and 2 x 10^10 seconds lands in 1970; the AI pipeline reads 10^11 and up as milliseconds with no range. | Tick recorder | open |
| data::time (`iso_forms`) | Reads ISO 8601 calendar dates with `T` or a space, `HH:MM[:SS[.fraction]]` and `Z` or `+HH[:MM]`. Python's `fromisoformat` (tick recorder, AI pipeline) also takes compact and week dates and any separator; the historical normaliser takes only five layouts, refusing fractions of a second, `HH:MM` and `Z`. | ISO 8601 as brokers send it | open |
| data::time | Text without a zone is the IST wall clock everywhere. The data contracts refuse it, and the AI pipeline reads a bar time without a zone as IST but a "now" without a zone as UTC. | Indian brokers publish the IST wall clock | open |
| data::time | Instants carry IST with an explicit offset. Tick storage keeps naive UTC and the historical tables keep naive IST strings, so the same column type means two clocks. | One time convention (plan, Phase 1) | open |
| data::time (`pre_open_grid`) | Bars open on a grid from the session open, before the open as well, and the first bar of the day starts at IST midnight. Order flow floors pre-open times on the UTC epoch grid, so 30-minute and hourly bins land on the half hour and a tick at IST midnight lands in a bin dated the day before. QuestDB aggregation aligns to the UTC calendar too, the swing detector labels a bar by its close, and `aggregate_bars` groups every n rows whatever the gaps. | One time convention | open |
| data::time (`daily_label`) | A daily bar is labelled by IST midnight of its date. `aggregate_bars` labels it with its first intraday bar's time (09:15), while broker daily bars and the normaliser use midnight. | One time convention | open |
| data::time | Interval codes are lower-case `<n>m` and `<n>h`, `D` or `1d`, up to one day. The AI pipeline also takes upper case (`5M`, where `M` can mean a month) and several days (`2d`). | Fail closed | open |
| data::fresh (`session_close_bar`) | A bar cut short by the session close (the 15:15 hourly bar) ends at the close and can be used from then. The AI pipeline never counts it as closed, so the last hour of each day never reaches a signal. | Exchange session close | open |
| data::fresh (`previous_session`) | Staleness is by age alone. Order flow also marks a tick from an earlier IST date stale whatever its age. Same answer for every Indian exchange session (all close by 23:55 and the live limit is 2 minutes); differs for 24-hour crypto at IST midnight. | Age rule | open |
| data::fresh | A tick without an exchange time is refused (`no_exchange_time`). The 20-level depth parser fills a missing exchange time with the time it was received; the tick recorder refuses it. | Tick recorder | open |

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
