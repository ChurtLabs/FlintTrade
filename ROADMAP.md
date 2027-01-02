# Roadmap

FlintTrade has not been released. The first release is planned as 0.1.0. The [changelog](CHANGELOG.md) has the details of what was built.

## Built, not yet used for real

These work in our own tests, against stand-ins for a broker. Nobody has used them with a real account.

- Sign-in, account reads and live prices for eight [brokers](docs/guide/brokers/README.md).
- Practice for shares, futures, options, commodities, currencies and crypto.
- Order safety: limits, price checks, a kill switch and a record of every order.
- Charts, option tools, scanners, journal, replay and market view.
- Strategies in code and blocks, imports from other platforms, tests on past prices and overnight runs.
- AI through Unsloth Studio on your own computer, or a provider with your own key.
- Backups, updates and installers for Windows, macOS and Linux.

## Before the first release

- Try every part with real broker accounts, in Practice first.
- Open Live. It stays locked until the list in [Order safety](docs/ORDER_SAFETY.md#before-live-can-open) is done.
- Publish installers with checksums and proofs of where they were built. They will not be signed at first, so Windows and macOS will warn you.
- Have a lawyer read the terms, the risk notice and the privacy notice.

## Later

- Phone apps and a web client that reach your own FlintTrade. The [gateway](docs/REMOTE.md) for them is built.
- A server without a screen.
- Models that learn from your own trades, trained on your computer.

## What stays true

- Orders by hand, by a strategy and by an AI all pass the same safety path.
- FlintTrade runs on your computer and sends your data nowhere unless you choose to.
- A closing order is never blocked by a limit, a model or a failed update.
