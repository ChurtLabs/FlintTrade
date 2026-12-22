# FlintTrade roadmap

Open-source self-hosted trading software for manual, automated, algorithmic, and AI-assisted workflows. This page states what works today, what is in progress, and what comes next. No release is out yet. The first one is planned as 0.1.0. Shipped detail lives in [CHANGELOG.md](CHANGELOG.md).

Native adapter code exists for Dhan, Upstox, Kotak Neo, INDmoney, Groww, and Delta Exchange. The terminal broker list offers Dhan and Kotak Neo. It connects Dhan with an access token and Kotak Neo with TOTP and MPIN, for reading only. Upstox adapter code exists but is not offered in the UI. A saved account for a broker that is not offered keeps its row, without Reconnect, and shows `<Broker> can't be reconnected. Disconnect to remove it.` Example runs on sample data without a broker. Practice fills market orders on stocks and futures at the live price from a connected broker. Live order placement stays disabled unless it is explicitly unlocked and every safety layer passes.

## Done

- Server-enforced Practice and Live Modes, plus Example sample data.
- A five-layer safety check on every reachable live order, then the broker router. There is no separate ungated order path.
- Operator sign-in, mode-scoped sessions, and a PIN that re-authenticates an existing session.
- Encrypted broker credential storage, credential replay, and an OAuth connect flow.
- A trade journal, option-chain analytics, indicators, and the terminal workspace.
- Broker sessions for Dhan and Kotak Neo that an operator starts, renews and removes from the terminal.
- An overtrading guard on new entries in Live and Practice, and Practice MIS positions closed at the square-off time.
- An Electron desktop shell that builds the application from a managed local source checkout. Installers are published only as a complete set with a checksum manifest.
- When an LLM is configured, Chat may use Practice fills and native live-read feeds for analysis. Suggest stays labelled illustrative. Chat never shows green Connected without a real LLM. Measure later: profitable alphas are not a release criterion. Live order placement stays disabled unless it is explicitly unlocked and every safety layer passes.

## In progress

- One native Rust app in place of the Python backend, the React terminal and the Electron shell. The trading rules, option maths, indicators, journal, scan conditions, history store and backtest engine already run on Rust, behind today's app. See [Rust workspace](docs/RUST.md).
- The [native desk](apps/desk/README.md): built and run from source only, with Practice and Live as its only Modes, both behind a connected broker. Live is locked on it.
- The order-safety path in Rust. The rules, the order gate and Upstox order writes are written and tested. They place no order yet; a Rust copy of the safety check runs beside today's check and only records whether the two agree.
- Live order placement, which stays disabled until it is explicitly unlocked and every safety layer passes.
- A full Practice-day run of the automated signal, order, journal, and learning loop.

## Next

- The Rust safety path taking over Practice, and then Live after sign-off.
- One process: the desk calls the engine directly, and the React terminal, Electron shell and local HTTP API are removed. Example data goes with them.
- Remote access, a web client and phone apps. Phone apps install directly; there is no app store listing.
- AI in the Rust app: a local Unsloth Studio that you run, or ChatGPT sign-in. FlintTrade will run no MCP server for outside agents, and the Telegram bot goes.
- Installers with `SHA256SUMS.txt`. They will be unsigned at first.
- The Practice-day automation loop, with Live placement still blocked unless explicitly unlocked.

## Constraints

- Development and automated checks use test data and Practice. Live placement is an explicit operator action for that session.
- New order paths use the same safety gate and broker router as manual orders.
- FlintTrade ships order rate limits, broker sign-in, daily session refresh, and the AGPL-3.0 licence. It is not a compliance product.
