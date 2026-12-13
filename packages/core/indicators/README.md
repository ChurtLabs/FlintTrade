# Indicators

> Seasonality, signal and statistics helpers and Pine Script conversion. The technical indicators themselves are in the Rust core (flinttrade-native).

**Part of [FlintTrade](https://github.com/ChurtLabs/FlintTrade):** Open-source self-hosted trading software for manual, automated, algorithmic, and AI-assisted workflows.

**Language:** Python

## Public surface

- `src/flinttrade_indicators/seasonality.py`: monthly, weekday and day-of-month return statistics
- `src/flinttrade_indicators/signals.py`: crossover, crossunder, pivot high and low, exrem, flip, valuewhen
- `src/flinttrade_indicators/statistics.py`: regression slope, correlation, beta, variance, forecast, median, mode
- `src/flinttrade_indicators/pine_converter.py`: Pine Script to Python source

(See the source for the full surface.)

## Install

This package is part of the FlintTrade monorepo. Install via the workspace from the repo root:

```bash
uv pip install -e packages/core/indicators
```

If you only want to use the package in isolation, the package's `pyproject.toml`,
`Cargo.toml`, or `package.json` lists its dependencies. The supported path is the
root workspace.

## Tests

```bash
python -m pytest packages/core/indicators/tests/ -v --import-mode=importlib
```

For the full test matrix, see the contributor guide at [docs/DEVELOPER_GUIDE.md](../../../docs/DEVELOPER_GUIDE.md).

## How this fits in

This package's role in the wider FlintTrade architecture is documented in
[docs/ARCHITECTURE.md](../../../docs/ARCHITECTURE.md). For the end-user features it provides, see
[docs/USER_GUIDE.md](../../../docs/USER_GUIDE.md).

## Contributing

Contributions are welcome. Read [`CONTRIBUTING.md`](../../../CONTRIBUTING.md) at the repo root before opening a pull request.

## License

AGPL-3.0. Same as the parent repository. See [`LICENSE`](../../../LICENSE) for the full text.
