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

### Broker field mappings

`flinttrade_core::brokers` holds one module per broker FlintTrade serves (Dhan, Upstox, Kotak Neo, INDmoney, Delta Exchange). Each translates FlintTrade's codes to and from the broker's own field values: exchange and segment, side, product, order type, validity, option kind, order status, instrument tokens and keys, quantities and error kinds. Every `to_*` and `from_*` function is total and fails closed: an unknown broker value is a `BrokerMapError` with a stable code, never a guess. Instrument data such as lot size is an argument. Quantities go to every broker in units, and a derivative quantity must be a whole number of lots. `brokers::wire` is the string boundary that `flinttrade_native.broker_map` and the vector tests use. Vectors are recorded by `scripts/record_core_vectors/brokers.py` into `crates/core/tests/vectors/brokers/`. A case where Rust deliberately differs from today's adapter names its register row below.

### Known-failures register

| Module | What differs | Source of truth | Status |
| --- | --- | --- | --- |
| brokers (`brokers-raw-passthrough`) | Delta Exchange (and other adapters' fallbacks): a broker value the adapter does not know is passed through as if it were a FlintTrade code. Rust refuses it. | The broker's API documentation | open |
| brokers (`delta-order-type`) | Delta Exchange: any stop (take-profit included), or an unknown order type with a stop, reads as SL. Rust accepts only `stop_loss_order` on a limit or market order. | Delta Exchange API documentation | open |
| brokers (`delta-symbol-prefix`) | Delta Exchange: any `EXCHANGE:` prefix is stripped from a symbol. Rust accepts only `CRYPTO:`. | FlintTrade's own symbol format | open |
| brokers (`dhan-index-segment`) | Dhan: `IDX_I` is read back as NSE_INDEX, BSE indices too. Rust refuses `IDX_I` as ambiguous and reads indices from the scrip master's exchange and segment. | Dhan scrip master and API documentation | open |
| brokers (`dhan-option-kind-blank`) | Dhan: an unrecognised `drvOptionType` silently becomes blank (not an option). Rust refuses it. | Dhan scrip master | open |
| brokers (`dhan-statuses`) | Dhan: `PART_TRADED` and `CONFIRM` fall to UNKNOWN in the shared status normaliser. Rust maps them to PARTIALLY_FILLED and TRIGGER_PENDING. | Dhan API documentation | open |
| brokers (`indmoney-scrip-prefix`) | INDmoney: an unknown scrip-code prefix is passed through as the exchange. Rust refuses it. | INDmoney API documentation | open |
| brokers (`indmoney-statuses`) | INDmoney: INITIATED, QUEUED, PROCESSING, MODIFIED and SL-PENDING fall to UNKNOWN. Rust maps them to OPEN and TRIGGER_PENDING, as the adapter's own attempt states do. | INDmoney API documentation | open |
| brokers (`mtf-read-as-nrml`) | Kotak Neo and Upstox: product MTF is read back as NRML. Rust reads MTF, which FlintTrade has. | The brokers' API documentation | open |
| brokers (`oms-open-pending`) | Kotak Neo and Upstox: `open pending` falls to UNKNOWN. Rust maps it to OPEN, as the Kotak Neo adapter's own active set does. | The brokers' API documentation | open |
| brokers (`shared-status-aliases`) | All brokers: the shared status normaliser accepts every broker's aliases for every broker (Kotak Neo `partial`, Upstox `traded`). Rust accepts only each broker's own documented statuses. | The brokers' API documentation | open |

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
