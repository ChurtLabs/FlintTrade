# A look at the new app

FlintTrade is being rebuilt as one native app, called the desk while it is being made. It will replace the app in [Your first day](first-day.md). It has not been released, and [running it from source](#try-it-from-source) is the only way to try it.

**The prices and the account in these pictures are made up.** We took them on 31 December 2026 and 1 January 2027 from the running app, connected to a pretend broker and a pretend crypto exchange on our own computer. The one exception is the table of ready strategies, whose results come from real past prices.

## Set up

![The setup step that asks how you trade, with ten answers](../screenshots/desk-setup.png)

The first start asks how you trade and builds your screen from the answers. It then helps you connect a broker and shows the limits that are already on, such as the daily loss that stops new trades.

## Trade

![The Scalper with a call, a future and a put on three charts, and Buy and Sell under them](../screenshots/desk-scalper.png)

This layout is for options scalping. A call, its future and a put sit side by side, with an order panel for each option. The one open position here is pretend, and it is losing money.

![A chart, the option chain and positions in the light colours](../screenshots/desk-classic-light.png)

A layout is yours to change. Add widgets, drag them where you want them, and keep up to five layouts. There are ready ones for scalping, volatility, watchlists and a plain chart. The colours can be dark or light.

If green and red are hard to tell apart, Settings has blue and orange for rises and falls. You can hide your amounts behind dots when someone is looking, and choose your own keys for the shortcuts. While you have a position in an open market, the app keeps the computer from falling asleep, and it warns you before you quit. Rest the pointer on a word such as "Max pain" or "PCR" to read what it means.

![The order ladder beside order flow](../screenshots/desk-ladder-flow.png)

The order ladder shows what is bid and offered at each price. Order flow estimates who was in the hurry, buyers or sellers. Your broker sends prices, not every trade, so it is an estimate and the app says so.

![A share's one-minute chart with its pivots, a second share drawn over it, and what four candle lengths say](../screenshots/desk-chart-tools.png)

A chart can carry pivots worked out five ways, candle patterns, and the gaps a day opened with. It can also show whether the 5-minute, 15-minute, hourly and daily candles agree. Compare draws a second instrument over the first, both as the change since the left edge. These describe past prices. None of them says what comes next.

![A past day playing minute by minute, with its own order boxes and its own profit and loss beside the chart](../screenshots/desk-replay.png)

Replay plays a past day again, one minute at a time or faster, and never shows what comes next. You can buy and sell in it with market, limit and stop orders. Its money is its own: it never touches your Practice account, nothing goes to a broker, and it is gone when you close it. Charges and margins are estimates, and one-minute candles don't say which price came first within a minute. When a minute could have hit both your stop and your target, Replay takes the stop.

![The menu that opens on a right click in the chart: buy, sell, or cancel a waiting order at that price](../screenshots/desk-chart-orders.png)

In Practice you can place an order from the chart. Right click at a price, choose the lots, then buy or sell. Below the last price a buy is a limit and a sell is a stop, and above it the other way round. Orders that wait and positions you hold are drawn as lines. These orders are for the same day only. In Live the chart places no orders.

In Practice, **Manage** beside a position closes some of its lots or all of them. It can also have FlintTrade close the position by itself at a stop-loss, at a target or at a time you choose. The Scalper can keep one stop-loss distance and add it to each new order. FlintTrade watches the prices only while it is running, and a price can jump past your stop, so the loss can be larger than you set.

The same window moves a future or option to a later expiry, at the market and as one order. Either both sides are done or neither is, so you are never left with half of it. This works in Practice only.

You can also set a price alert on an instrument. FlintTrade tells you once when the price gets there. Alerts work while FlintTrade is running, in the tray too, and stop when you quit it. They place no orders.

## Crypto

![A bitcoin put in Practice, with what one contract costs to buy, what selling it takes in, and the margin a sale blocks](../screenshots/desk-crypto-option.png)

In Practice you can buy and sell Delta Exchange India's crypto futures and options at any hour, at the market price or with a limit or stop order. The ticket shows what buying and what selling comes to before you press either. Waiting orders and liquidation are checked only while FlintTrade is running.

**The margin for selling an option is an estimate**, because the exchange doesn't publish its exact formula. The real exchange may block a different amount and close a position at a different price. We have tried all of this with a pretend exchange only, never with Delta's own server.

SEBI does not regulate crypto. Read the [crypto lesson](../learn/lessons/29-crypto-futures.md) first.

## Plan

![The strategy builder with a bull call spread, its payoff at each price, and the most it can make and lose](../screenshots/desk-strategy.png)

Choose an outlook, and the strategy builder shows option strategies that fit it, with the most each can make and lose at expiry. It describes them. It doesn't tell you which to take.

![Volatility by strike and expiry for NIFTY, as a table coloured more strongly where options cost more](../screenshots/desk-volatility.png)

The volatility table shows how much movement each strike and expiry is priced for. A stronger colour means dearer options. It works for an index or a share that has options, and the Crypto widget has the same table for a coin.

The app also has a scanner for shares, a calendar of results and dividends, a journal, and a window that turns a script from another platform into a strategy you can test on past prices. With an Upstox account, the journal can show what the broker charged beside what FlintTrade estimated, and Portfolio lists the shares Upstox lends money to buy (MTF).

The Market widget shows how many shares rose and fell, every index with India VIX, what foreign funds (FII) and Indian funds (DII) bought and sold by day and by month, and who holds the open futures and options. The News widget shows news on the shares you hold and watch, and each story opens in your browser. The Company widget has a page on who owns the company. The heatmap can show NSE's 100 largest companies, grouped by sector, with larger tiles for larger companies.

## Test a strategy

![The list of ready strategies, with the line that none of the 56 passed its checks](../screenshots/desk-ready-strategies.png)

The Strategies window has 56 well-known trading rules to read, copy and change. **None of them passed all its checks, and we don't recommend any.** We tested each on 15 large NSE shares from 2023 to 2025, after costs. 36 made money, but each made less than simply holding the shares, and 20 lost money. They are there to learn from.

You can also test fourteen option strategies, such as straddles and iron condors, and the wheel on a share. The test uses options that have already expired, for about the last six months. Six months may hold none of the days on which sold options lose most, so the worst loss can be far larger than the test shows. A saved strategy also keeps a record of what it did in Practice.

The Past prices widget charts expired options and futures, and crypto contracts.

Option tests and expired prices need an Upstox account with its Plus plan. We have tried them with a pretend Upstox only.

## Run by the clock

The Automation window does things at set times while FlintTrade is running, in the tray too:

- **Schedules** start one of your saved strategies in Practice and stop it again, on the days and at the times you choose. If FlintTrade was closed at the start time, or something stands in the way, it doesn't start late. It tells you why.
- **Scan alerts** run a scan through the trading day and tell you when a share starts to match.
- **The day report** comes at 3:45 pm, and again at 11:58 pm if you traded in the evening. It shows what Practice and each broker made or lost, before and after charges. Charges are estimates.

None of these can place a real order. We have tried them with a pretend broker only.

## The agent

In Practice, an AI agent can trade shares, or buy NIFTY and SENSEX options, with pretend money by itself. You choose what it may trade, the most it may hold, its stop-loss and target, and the day's loss that stops it. The app shows each trade with the model's reason, and you can stop the agent at any time, which closes what it holds.

You choose the AI that picks the trades: one on your own computer, or a cloud provider with your own key. If the AI doesn't answer, the agent makes no new trade, and its stop-loss and target still work while FlintTrade is running. Every trade is also checked by a second model, which runs in Unsloth Studio on your computer.

The same settings can give you an AI that looks at your journal when you ask. You see the whole question before it is sent.

We have tried all of this with a pretend AI only. The agent can't place real orders.

## Learn

![The Learn window with a lesson open](../screenshots/desk-learn.png)

All [29 lessons](../learn/README.md) are inside the app, with the word list. They work without a broker and without internet.

## What works, and what doesn't

| What | In the new app today |
|---|---|
| Practice with pretend money | Works. Tried with a pretend broker, not a real one |
| Crypto futures and options | In Practice only. Tried with a pretend exchange, not Delta's own server |
| The AI agent | In Practice only. Tried with a pretend model, not a real one |
| Live, with real money | Locked for everyone |
| Sign in to a broker | Built for all eight [brokers](brokers/README.md). None has been tried with a real account |
| Live prices | Indian markets from an account at Upstox, Zerodha, TradeSmart, Dhan, Groww, INDmoney or Kotak Neo, so Practice needs one of them for now. Each has been tried against a pretend server only. Dhan gives twenty levels of depth for NSE, the others five. Crypto from Delta Exchange, with no account there |
| Sample data to look around with | None. Without a broker you can open Learn and the settings, and prices stay empty |
| Windows, macOS and Linux | Built for all three. Nobody has used it on Windows or a Mac yet |
| Phones | Not built |

## Try it from source

This is for people used to developer tools. Install [Git](https://git-scm.com) and [Rust](https://rustup.rs), then run:

```
git clone https://github.com/churtlabs/FlintTrade.git
cd FlintTrade/apps/desk
cargo run --release
```

The first build downloads its own Rust version and takes a long time. Linux also needs the window libraries listed in [the desk's build file](../../.github/workflows/desk.yml).

The [desk's own page](../../apps/desk/README.md) has the details, and [Install, update and roll back](../INSTALL-DESK.md) says how the installers will work once there is a release.
