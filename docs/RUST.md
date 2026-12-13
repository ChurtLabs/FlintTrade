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

### Option maths

`flinttrade_core::options` replaces six copies: `greeks.py`, `portfolio_greeks.py` (`_bs_rho`), `options_payoff.py` and `vol_surface.py` in the screener, the tick engine's `strategies/options.rs` and the terminal's `optionsMath.ts`. Black-76 on the forward is the model; Black-Scholes on spot is there only so today's callers can be checked. The caller passes the forward (for MCX, the option's own month's future) and the expiry cut-off; the maths never reads the clock. Conventions: Greeks per unit of underlying, vega per volatility point, theta per calendar day (365), rho per rate point. After the cut-off a contract is settled: price is intrinsic, delta 1 or 0, every other Greek 0. Implied volatility answers "no IV" with a reason code rather than a number. Payoffs at expiry are exact (piecewise linear), with unbounded profit or loss marked as such, and probability of profit is the lognormal integral at the forward and the IV. Open interest carries its unit, contracts, units or unknown.

Vectors are recorded with `uv run python scripts/record_core_vectors/options.py`; the independent reference (py_vollib) is recorded from a throwaway environment outside the repository, as that script's docstring shows. The Rust tests also check against the `implied-vol` crate (Jäckel's "Let's be rational"), a dev-dependency only; the production solver is our own so the core's dependency list stays short and the reference stays independent of what it checks.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| options | Greeks at or after expiry: `greeks.py`, the tick engine and the terminal return every Greek as 0, delta included | Exchange settlement: delta 1 in the money, 0 out of it; others 0 | open |
| options | Zero volatility with time left: the Python copies price undiscounted intrinsic and compare spot with strike | Black-76 limit: discounted forward-contract value, comparing the forward with the strike | open |
| options | `options_payoff._bs_price` takes ln(S/K + 1e-9), shifting prices by about 1e-9 of the strike | Black-76 without the epsilon | open |
| options | `OptionsPayoffEngine` reads maximum profit and loss off a grid of spot ±30%, never reports a side as unbounded, and finds breakevens by interpolation with a 5.0 tolerance | Exact piecewise-linear payoff: extremes over all prices, `UNBOUNDED` where the slope never turns, exact breakevens | open |
| options | `OptionsPayoffEngine` probability of profit is 10,000-path Monte Carlo (seed 42), and the share of grid points in profit when days to expiry is 0 or less | Exact lognormal probability at the forward and the IV | open |
| options | `vol_surface._black76_iv` returns 0 below intrinsic (comparing a discounted price with undiscounted intrinsic) and about 5.0 when it fails to converge; its bracket is 0.1% to 500% | No IV with a reason code; no upper cap | open |
| options | `vol_surface` takes forward = spot and turns puts into calls with undiscounted parity P + S − K; its docstring says r = 0 while it discounts at 6.5% | Forward from the future, put-call parity or carry (with its source code); puts solved as puts | open |
| options | Default risk-free rates differ: 0.07 (`PortfolioGreeks.local_greeks`, `EnhancedPortfolioGreeks`), 0.065 (`OptionsPayoffEngine`, `/payoff/analyse`, `vol_surface`, tick engine), 0 (`gamma_density`, terminal `bsGreeks`) | One dated rate passed in by the caller; the maths has no default. Owner to choose the source | open |
| options | The tick engine and the terminal use the Abramowitz and Stegun normal CDF (error about 7.5e-8); the terminal reports gamma per 1,000 units | Normal CDF to about 1e-15; gamma per unit | open |
| options | Greeks are spot Greeks in every copy (Black-Scholes delta, theta with the rate term); Python rounds them (delta 4, gamma 6, theta and vega 2 places) | Black-76 forward Greeks, unrounded; rounding belongs to display | open |
| options | GEX and max pain multiply open interest by lot size, assuming the feed gives contracts | Open interest carries its unit; unknown converts to nothing | open |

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
