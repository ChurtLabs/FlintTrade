# Tick Engine

> The tick engine, flinttrade-backtest, as the tick_engine Python extension module: tick-level backtests, strategies, metrics and Monte Carlo.

**Part of [FlintTrade](https://github.com/ChurtLabs/FlintTrade):** Open-source self-hosted trading software for manual, automated, algorithmic, and AI-assisted workflows.

**Language:** Rust + PyO3

## Public surface

- `python/tick_engine/__init__.py`: the Python module (tick_engine)
- `../../../crates/backtest-py/src/lib.rs`: PyO3 bindings over flinttrade-backtest
- `../../../crates/backtest/src/lib.rs`: flinttrade-backtest, the engine itself

(See the source for the full surface.)

## Install

This package is part of the FlintTrade monorepo. Install via the workspace from the repo root:

```bash
uv sync --frozen
```

If you only want to use the package in isolation, the package's `pyproject.toml`,
`Cargo.toml`, or `package.json` lists its dependencies. The supported path is the
root workspace.

## Tests

```bash
cargo test -p flinttrade-backtest
uv run pytest packages/core/ticks/tests -q
```

Run one command per line. They work unchanged in bash, zsh and Windows
PowerShell. Do not join them with `&&`, which Windows PowerShell 5.1 does not
support.

For the full test matrix, see the contributor guide at [docs/DEVELOPER_GUIDE.md](../../../docs/DEVELOPER_GUIDE.md).

## How this fits in

This package's role in the wider FlintTrade architecture is documented in
[docs/ARCHITECTURE.md](../../../docs/ARCHITECTURE.md). For the end-user features it provides, see
[docs/USER_GUIDE.md](../../../docs/USER_GUIDE.md).

## Contributing

Contributions are welcome. Read [`CONTRIBUTING.md`](../../../CONTRIBUTING.md) at the repo root before opening a pull request.

## License

AGPL-3.0. Same as the parent repository. See [`LICENSE`](../../../LICENSE) for the full text.
