# Native

> FlintTrade's Rust core, with the SQLite stores and automation rules, as a Python extension module so the Python backend can call it during the migration to Rust.

**Part of [FlintTrade](https://github.com/ChurtLabs/FlintTrade):** Open-source self-hosted trading software for manual, automated, algorithmic, and AI-assisted workflows.

**Language:** Rust + PyO3

## Public surface

- `python/flinttrade_native/__init__.py`: the Python module (flinttrade_native)
- `../../../crates/py/src/lib.rs`: PyO3 bindings over flinttrade-core, flinttrade-store and flinttrade-automation
- `../../../crates/core/src/lib.rs`: flinttrade-core itself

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
cargo test -p flinttrade-core
uv run pytest packages/core/native/tests -q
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
