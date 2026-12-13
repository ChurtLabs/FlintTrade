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

**Order maths (`flinttrade_core::orders`).** Order rules (`rules`), tick rounding (`tick`), statutory charges (`charges`), freeze limits and whole-lot splitting (`freeze`), static lot sizes (`lots`), contract expiry weekdays (`expiry`) and the typed order status (`status`). `order_rules.json` and `indian_charges.json` stay where the Python and the terminal read them; the crate embeds them by relative path with `include_str!`, and `scripts/check_changes.py` runs the Rust checks when either changes. The freeze, lot and expiry tables, which were Python dictionaries, are JSON under `crates/core/data/orders/`, and a parity test checks they still equal the Python ones. Vectors: `scripts/record_core_vectors/orders.py` writes `crates/core/tests/vectors/orders/`. Rule results carry the message template and typed values; filling in words and rupee signs is the caller's job. The Python callers still use the Python copies until `flinttrade_native` ships in the Docker image and the desktop app.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| orders::rules | Refuses an unknown exchange, an index segment (`NSE_INDEX` and the like), a blank or unknown order type (`BRACKET`), and a derivatives-exchange symbol that is neither an option nor a future (`RELIANCE` on NFO). The Python guesses future or equity and evaluates. | Fail closed (plan, Phase 1) | open |
| orders::charges | Refuses an unknown exchange and CDS (the Python charges NSE equity-futures rates; the table has no currency rates), `NSE_INDEX` (Python: NSE cash), a bare derivative symbol (`GOLD` on MCX, `NIFTY` on NFO; Python: futures), an unknown product (Python: delivery) and a missing rate row (Python: zero). | Fail closed; the exchange and SEBI rate tables | open |
| orders::charges | Each component is rounded per fill to the paisa, half up, as the Python does. Contract notes are understood to round STT to the whole rupee per note; kept as the Python until confirmed against the STT rules. | STT rules and a broker contract note | open |
| orders::freeze | Refuses a quantity below one, and any quantity when the lot size or freeze limit is unknown (a stock F&O contract with no broker freeze quantity). The Python lets these through. Needs an owner decision: it blocks stock F&O orders until brokers send a freeze quantity. | Fail closed; NSE freeze circular | open |
| orders::freeze | The index freeze limits apply by symbol prefix with no exchange or date: `NIFTY` also matches `NIFTYBEES`, and the table effective 2026-12-01 applies before that day. Kept as the Python. | NSE/FAOP/77683 and the BSE notices | open |
| orders::rules | The Practice market-price cap is rounded to the paisa, not to the contract's tick, so a simulated fill can sit off the tick grid. Kept as the Python. | Exchange tick size | open |
| orders::rules | A strike with a decimal point can be read as a date: `NIFTY26DEC24500.5CE` gives expiry 2024-12-26. Kept as the Python. | Exchange contract specification | open |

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
