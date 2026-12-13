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
apps/               flinttrade-desk (the app) and flinttrade-cli, when they land
xtask/              cargo xtask: build, release and check tasks
```

More crates join as the migration reaches them: flinttrade-store, flinttrade-brokers, flinttrade-models, flinttrade-automation, flinttrade-studio, flinttrade-runtime and flinttrade-ui. Every crate shares the one `Cargo.lock` and `rust-toolchain.toml` at the root.

### The tick engine

`flinttrade-backtest` is the tick engine as plain Rust: the bar-by-bar simulator, the pairs, options and multi-leg spread strategies, the metrics, the session tracker and Monte Carlo. It has no Python dependency, so `cargo test -p flinttrade-backtest` needs no interpreter. `flinttrade-backtest-py` wraps it for Python as the `tick_engine` module, with the same classes, signatures, reprs and errors as before the move; `packages/core/ticks` is the maturin package that builds it. The engine keeps its own copies of the NSE session clock, the Black-Scholes Greeks and the EMA, unchanged; moving them onto `flinttrade-core`'s sessions, option maths and indicators is a follow-up once those modules land, checked against the engine's tests and the tick_engine Python suite.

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

The wheels are never published to PyPI. Callers that still run without an extension (the backtest engine's `auto` mode) fall back to Python until Phase 1 removes the Python copies.

## Moving Python logic into flinttrade-core

Phase 1 moves FlintTrade's pure logic (sessions, instruments, option maths, order maths and charges, data-quality filters, indicators, broker mapping) into `flinttrade-core`, one module at a time. Each move follows the same steps:

1. Record golden vectors from today's Python: inputs and outputs as JSON under `crates/core/tests/vectors/`, written by a recorder script so they can be recorded again.
2. Write the Rust module. Its tests replay the vectors and add property tests, and the maths is checked against an independent reference where one exists.
3. Point the Python callers at Rust through `flinttrade-py` (the `flinttrade_native` Python module from `packages/core/native`), then delete the Python copy.

Where today's copies disagree with each other, or with an exchange's own rules, the Rust version follows the exchange and the difference goes in the register below. Phase 1 is finished only when the register is empty or each entry is signed off.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| None yet | | | |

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
