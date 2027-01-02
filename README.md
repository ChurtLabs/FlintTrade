<p align="center">
  <img src="docs/assets/logo.svg" alt="FlintTrade logo" width="56" height="56">
</p>

# FlintTrade

Open-source trading software for Indian markets that runs on your own computer, with your own broker account.

Learn, trade, automate, analyse and improve in one app, written in Rust. Practise with pretend money at real prices before you use your own.

<p align="center">
  <a href="https://github.com/churtlabs/FlintTrade/actions/workflows/test.yml"><img alt="Checks on main" src="https://github.com/churtlabs/FlintTrade/actions/workflows/test.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="Licence: AGPL-3.0" src="https://img.shields.io/github/license/churtlabs/FlintTrade?style=flat"></a>
</p>

<p align="center">
  <img alt="The FlintTrade desk in Practice: chart, option chain, orders and positions" src="docs/screenshots/desk-scalper.png" width="100%">
  <br>
  <sub>Practice, with made-up prices.</sub>
</p>

> [!WARNING]
> FlintTrade has not been released. Live trading is locked for everyone, and nobody has used it with a real broker account yet. Trading can lose you money, and nothing here is advice. Read the [disclaimer](DISCLAIMER.md).

## What it does

| Area | What is in it |
|---|---|
| **Learn** | Short lessons on trading in India, its charges and its risks |
| **Trade** | Charts, option chains, market depth, one-click trading, watchlists, positions and a market view, for shares, futures, options, commodities, currencies and crypto futures |
| **Automate** | Your own strategies in code or blocks, strategies from other platforms, schedules, alerts and an AI agent that trades in Practice |
| **Analyse** | Journal, charges, scanners, tests on past prices and replay of past days |
| **Evolve** | Overnight runs that try your strategies again and say what held up |

Your keys, journal and settings stay on your computer. There is no FlintTrade account and no server of ours. What works today and what is untried: [a look around](docs/guide/tour.md).

## Brokers

Delta Exchange, Dhan, Groww, INDmoney, Kotak Neo, TradeSmart, Upstox and Zerodha. What each one needs, costs and offers: [brokers](docs/guide/brokers/README.md).

## Run it

There is no installer yet. With Git and [Rust](https://rustup.rs) installed:

```bash
git clone https://github.com/churtlabs/FlintTrade.git
cd FlintTrade
cargo xtask run
```

Linux also needs a few window libraries. [Your first day](docs/guide/first-day.md) lists them and goes through the first set-up. The first build can take half an hour or more.

## Read more

- [User guide](docs/guide/README.md): set up, practise, connect a broker.
- [Lessons](docs/learn/README.md): trading from the beginning.
- [Developer guide](docs/DEVELOPER_GUIDE.md), [architecture](docs/ARCHITECTURE.md) and [API](docs/API.md).
- [How orders are kept safe](docs/ORDER_SAFETY.md).
- [Roadmap](ROADMAP.md) and [changelog](CHANGELOG.md).
- [All documents](docs/README.md).

## Project

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Code of conduct](CODE_OF_CONDUCT.md)

Licensed under [AGPL-3.0](LICENSE). If you run a changed FlintTrade as a service for others, you must offer them your source. Credit for code adapted from other projects: [NOTICE](NOTICE).
