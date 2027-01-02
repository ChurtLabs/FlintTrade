# Architecture

FlintTrade is two programs on the user's own computer, and a third that they start
when needed. All are written in Rust.

```mermaid
flowchart LR
    desk["Desk<br>windows, charts, order gate"]
    host["Engine: flinttrade-host<br>127.0.0.1:5100"]
    script["flinttrade-script<br>sealed box for Python strategies"]
    studio["Unsloth Studio<br>or an AI provider"]
    broker["Brokers"]
    public["NSE, BSE, MCX files<br>Delta's public prices"]
    files[("Workspace<br>accounts, journal, prices")]
    device["Phone or other computer<br>over Tailscale"]

    desk -->|HTTP and an event stream| host
    host --> broker
    host --> public
    host --> files
    host --> script
    host --> studio
    desk --> studio
    device -->|Practice only| host
```

- **The desk** (`apps/desk`) shows things and asks. It starts the engine when none is
  running, and stops the one it started.
- **The engine** (`crates/host`) holds the broker sign-ins, runs the price feeds, checks
  and sends orders, and keeps the records. It answers only this computer unless
  [remote access](REMOTE.md) is on. Its routes are in [API](API.md).
- **The script runner** (`crates/script`) runs someone's Python strategy on past prices
  inside WebAssembly, with no files, network or keys.

There is no FlintTrade server. The engine talks to the user's brokers, the exchanges'
public files, GitHub for updates and rules, and the AI the user chose.

## Crates

Arrows in the code go downwards: a crate may use those in the rows below it, and never
the other way.

| Layer | Crates | What they do |
|---|---|---|
| Programs | `host`, `script`, `remote` | The engine, the script runner, and the gateway for other devices |
| Engine rules | `engine` | Sign-in, modes, order routes, Practice, the kill switch, limits, timed exits |
| Brokers | `brokers`, `feed` | Sign-in, reads and writes at eight brokers, and their live prices in one form |
| Automation | `automation`, `agent`, `lab` | Schedules and alerts, the trading agent, and tests on kept prices |
| Strategies | `strategy`, `strategy-import`, `backtest`, `sandbox`, `pinewasm-*` | The strategy file and its runner, imports, tests, the sealed box, the Pine parser ([Strategies](STRATEGIES.md)) |
| Models | `models`, `datasets`, `providers`, `studio` | Signal models, training data, and asking an AI |
| Keeping | `store`, `recordings`, `report`, `update`, `learn` | Files and the vault, recorded prices, problem reports, updates, the lessons |
| Shared | `view` | Every word the app shows, and how numbers and times are written |
| Core | `core` | Market model, option maths, indicators, orders, charges, modes and safety rules |

`core`, `view`, `strategy`, `automation` and `agent` do no input or output: no clock, no
files, no network. What they need is passed in, which is what makes them testable and
lets `core` and `view` build for the web. `no-zip` stands in for a package with known
faults that is never reached.

The desk is a [workspace of its own](../apps/desk/README.md#folders).

## An order

```mermaid
sequenceDiagram
    participant P as Person, strategy or AI
    participant D as Desk order gate
    participant E as Engine
    participant M as Decision model
    participant B as Practice book or broker

    P->>D: wants an order
    D->>E: POST /api/v1/orders/place
    E->>E: session, mode, contract, the day's lists
    E->>M: an AI's order: may it go?
    E->>E: limits, positions, loss, overtrading
    E->>B: the checked order, sealed for one use
    B-->>E: filled, waiting or refused
    E-->>D: the answer, and the record
```

A strategy and an AI start inside the engine and enter at the same checks. [Order
safety](ORDER_SAFETY.md) has them all.

## Prices

The engine opens one connection to the broker's feed, turns each message into
FlintTrade's own form (exact decimals, India's time, FlintTrade's instrument names), and
streams it to whoever asks. The desk never holds a broker's token. Contract lists, price
steps, freeze quantities, bans and holidays come from the exchanges' files, read each day
and used for that day only.

Past prices come from Upstox and are kept in the workspace. Each kept price can say what
was known at one moment, so a test never sees the future.

## What is kept, and where

One folder, the workspace (`~/.flinttrade` on Linux). [Install](INSTALL.md#your-workspace-is-outside-the-install)
has the others.

| What | Kept as |
|---|---|
| Account, PIN and sessions | SQLite |
| Broker keys | An encrypted vault, whose password is in the system's keychain |
| Limits, Practice, Live orders in flight, strategies | SQLite |
| Journal and candles | DuckDB |
| Recorded live prices and training data | Parquet |
| The order record | A log in which each entry carries the hash of the one before |

Only one engine can use a workspace at a time; it holds a lease. A change of format takes a
snapshot first. A backup is one encrypted file.

## Modes and sign-in

Signing in gives a token that ends at the next 08:00. It carries the mode, Practice or Live,
and the engine reads the mode only from there. Live needs the PIN and an authenticator
code, and is [locked](ORDER_SAFETY.md#before-live-can-open).

## Why it is built this way

- **Two programs, not one.** The engine must go on closing positions and keeping records if a
  window hangs, and a phone must reach the same engine.
- **The same rules everywhere.** The desk, the engine, Practice and the tests on past prices
  all read charges, lot sizes and order rules from `crates/core/data`, which GitHub signs so
  that an installed app can take newer tables without a new version.
- **Exact money.** Money is `rust_decimal::Decimal` on the exchange's price step, never a float.
- **No server of ours.** Nothing to breach, nothing to shut down, and no one who can see your
  trades.
