# A look at the new app

FlintTrade is being rebuilt as one native app, called the desk while it is being made. It will replace the app in [Your first day](first-day.md). It has not been released, and [running it from source](#try-it-from-source) is the only way to try it.

**The prices and the account in these pictures are made up.** We took them on 31 December 2026 from the running app, connected to a pretend broker and a pretend crypto exchange on our own computer.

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

In Practice, **Manage** beside a position closes some of its lots or all of them. It can also have FlintTrade close the position by itself at a stop-loss, at a target or at a time you choose. The Scalper can keep one stop-loss distance and add it to each new order. FlintTrade watches the prices only while it is running, and a price can jump past your stop, so the loss can be larger than you set.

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

The volatility table shows how much movement each strike and expiry is priced for. A stronger colour means dearer options. It works for an index or a share that has options.

The app also has a scanner for shares, a calendar of results and dividends, a journal, and a window that turns a script from another platform into a strategy you can test on past prices.

The Market widget shows how many shares rose and fell, every index with India VIX, what foreign funds (FII) and Indian funds (DII) bought and sold, and who holds the open futures and options. The News widget shows news on the shares you hold and watch, and each story opens in your browser. The Company widget has a page on who owns the company.

## The agent

In Practice, an AI agent can trade NSE shares with pretend money by itself. You choose the shares, the most it may hold, its stop-loss and target, and the day's loss that stops it. The app shows each trade with the model's reason, and you can stop the agent at any time, which closes what it holds.

It needs an AI model of your own, running in Unsloth Studio. We have tried it with a pretend model only. It can't place real orders.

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
