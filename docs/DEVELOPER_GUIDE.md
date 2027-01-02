# Developer guide

How to build, run, test and change FlintTrade. [Contributing](../CONTRIBUTING.md) has the
rules for pull requests, and [Architecture](ARCHITECTURE.md) how the parts fit.

## Set up

You need Git, [rustup](https://rustup.rs) and a C and C++ compiler. On Linux also install
the packages in [Your first day](guide/first-day.md#1-install). Rustup fetches the right Rust
version from `rust-toolchain.toml`. The checks use two more tools:

```bash
cargo install cargo-nextest --version 0.9.152 --locked
cargo install cargo-deny --version 0.22.3 --locked
```

```bash
git clone https://github.com/churtlabs/FlintTrade.git
cd FlintTrade
cargo xtask run
```

The first build compiles DuckDB and takes long. Leave about 20 GB free. If you build in a small
container, these keep it smaller:

```bash
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
```

## What is where

| Folder | What is in it |
|---|---|
| `crates/` | The engine and everything it is made of. [The list](ARCHITECTURE.md#crates) |
| `apps/desk/` | The windows. [Its own page](../apps/desk/README.md) |
| `docs/` | These pages. The website is built from them |
| `scripts/` | Python scripts for releases, rule tables and checks. They use only the standard library |
| `xtask/` | `cargo xtask` |
| `supply-chain/` | Security advisories we looked at and why each is accepted |

## Check your change

| Command | What it does |
|---|---|
| `cargo xtask check` | All of the below except the desk |
| `cargo xtask fmt` | Formats |
| `cargo xtask lint` | Format check and Clippy |
| `cargo xtask test` | Tests, with cargo-nextest |
| `cargo xtask wasm` | Builds `core` and `view` for the web |
| `cargo xtask supply` | Licences, sources and advisories, with cargo-deny |
| `cargo nextest run -p flinttrade-engine` | One crate's tests |
| `python3 -m pytest scripts/tests` | The scripts' tests. Needs pytest and PyYAML |

The desk is checked [from its own folder](../apps/desk/README.md#check-it).

On a pull request, `test.yml` runs what the changed files need, and its `all-checks` job says
whether everything passed. `weekly.yml` runs the tests on Windows and macOS and tries an
update from one installer to the next. `speed.yml` measures the app every night.

Traps:

- `rusqlite` and DuckDB are compiled once. `cargo clean` costs you half an hour.
- Don't open a DuckDB file while the engine has it open. It reads old rows and can damage it.
- A test must not depend on today's date. Pass the time in.
- Features join when you build several programs together. Build `flinttrade-host` and
  `flinttrade-script` one at a time, as `cargo xtask run` does.

## Try it without a broker

The engine talks to a broker at an address that tests can replace, and the crates' tests use
pretend servers on this computer. Look at `crates/host/tests` and `crates/brokers/tests` for one
that answers as your broker does. Use made-up prices and say so in any picture.

Use a workspace of its own, so your real one stays as it is:

```bash
FLINTTRADE_WORKSPACE_DIR=/tmp/try cargo xtask run
```

Never test with real orders. Live is locked, and a change that opens it will not be merged.

## Run the engine alone

```bash
cargo run --release -p flinttrade-host
```

| Option | What it does |
|---|---|
| `--listen <address>` | Where it answers. `127.0.0.1:5100` if left out |
| `--remote-listen`, `--remote-name` | [Remote access](REMOTE.md) |
| `--system-keychain false` | Keep the vault's password in a file, not the keychain |
| `--stop-with-stdin` | Stop when the program that started it is gone |

`FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`, name the workspace. Its routes are in
[API](API.md).

## Rules for the code

- **Money** is `rust_decimal::Decimal` on the instrument's price step. Never a float, except to
  draw.
- **Time** is India's, as `core::ist` has it. Pass it in; only the programs read the clock.
- **Unknown is not zero.** A figure the broker left out is `None`, and the screen says why.
- **No input or output** in `core`, `view`, `strategy`, `automation` and `agent`.
- **Codes inside, words outside.** Crates answer with codes. Every word a person reads is in
  `crates/view/src/words.rs`.
- **Secrets** are wrapped so that they never print. No key or token in a log, an error or an
  answer.
- **No `unsafe`**, no `todo!`, no ignored results. The workspace's lints say so.
- **Everything from outside is checked**: sizes, lengths, numbers, and that an answer is about
  what was asked.
- **A comment says why.** The code says what.

## Common changes

### A broker

Read [Broker and exchange rules](BROKER_AND_EXCHANGE_RULES.md) and the broker's own documents
first. Prefer its official Rust SDK.

1. Add it to `core::brokers::Broker`.
2. In `crates/brokers/src/<broker>/`: `account.rs` for sign-in and reads, and the writes behind
   `gated.rs`. Nothing but the router may call a write.
3. In `crates/feed`: its live prices, turned into FlintTrade's form.
4. In `crates/host/src/brokers/catalogue.rs`: the ways to sign in and the fields each needs.
5. Record its real answers as test files, with every account detail replaced.
6. Write down what its documents leave open in [Order
   safety](ORDER_SAFETY.md#what-the-brokers-documents-leave-open), and add a
   [page for its users](guide/brokers/README.md).

Say that it is untried until someone has tried it with a real account.

### An order rule or a charge

The tables are in `crates/core/data/orders`. Each rule has the day it starts, its source and the
day it was checked. After a change run:

```bash
python3 scripts/order_rules_table.py --check docs/BROKER_AND_EXCHANGE_RULES.md
python3 scripts/rule_files.py --number
```

Give a rule that ended an end date. Don't delete it: tests on past days need it. The lessons
work out costs from the same tables, and their tests fail until the lesson is right too.

### The order path

These files need a second look and a test for each case: `crates/engine/src` (`orders`, `live`,
`practice`, `bracket`, `kept`, `kill` and the limits), `crates/core/src/safety`, and
`crates/brokers/src` (`gated`, `router`, `live`, `emergency`). Read [Order
safety](ORDER_SAFETY.md#when-you-change-this).

### A route

Add it in `crates/engine` if it is about orders, modes or Practice, else in `crates/host`. Check
the session first, limit the body, answer with a code, and add it to [API](API.md). A route for
this computer's screen only also goes into `LOCAL_FAMILIES` in `crates/remote/src/policy.rs`.

### A file in the workspace

Add it to the lists in `crates/store/src/backup/kinds.rs`, which refuse a file they don't know.
If it is outside the workspace, add it to `crates/host/src/erase.rs`, so that **Delete
everything** finds it.

### A lesson or a guide page

Write it in `docs/learn` or `docs/guide`. Merged pages go online by themselves. Lessons are also
built into the app.

## Releases

`release-please` keeps a pull request open with the next version and its changelog. Merging it is
the owner's decision. It tags the version, and `desk-installers.yml` builds, tries and uploads the
[installers](INSTALL.md).
