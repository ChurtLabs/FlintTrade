# A look at the new app

FlintTrade is being rebuilt as one native app, called the desk while it is being made. It will replace the app in [Your first day](first-day.md). It has not been released, and [running it from source](#try-it-from-source) is the only way to try it.

**The prices and the account in these pictures are made up.** We took them on 31 December 2026 from the running app, connected to a pretend broker on our own computer.

## Set up

![The setup step that asks how you trade, with ten answers](../screenshots/desk-setup.png)

The first start asks how you trade and builds your screen from the answers. It then helps you connect a broker and shows the limits that are already on, such as the daily loss that stops new trades.

## Trade

![The Scalper with a call, a future and a put on three charts, and Buy and Sell under them](../screenshots/desk-scalper.png)

This layout is for options scalping. A call, its future and a put sit side by side, with an order panel for each option. The one open position here is pretend, and it is losing money.

![A chart, the option chain and positions in the light colours](../screenshots/desk-classic-light.png)

A layout is yours to change. Add widgets, drag them where you want them, and keep up to five layouts. There are ready ones for scalping, volatility, watchlists and a plain chart. The colours can be dark or light.

![The order ladder beside order flow](../screenshots/desk-ladder-flow.png)

The order ladder shows what is bid and offered at each price. Order flow estimates who was in the hurry, buyers or sellers. Your broker sends prices, not every trade, so it is an estimate and the app says so.

## Plan

![The strategy builder with a bull call spread, its payoff at each price, and the most it can make and lose](../screenshots/desk-strategy.png)

Choose an outlook, and the strategy builder shows option strategies that fit it, with the most each can make and lose at expiry. It describes them. It doesn't tell you which to take.

The app also has a scanner for shares, a calendar of results and dividends, a journal, and a window that turns a script from another platform into a strategy you can test on past prices.

## Learn

![The Learn window with a lesson open](../screenshots/desk-learn.png)

All [29 lessons](../learn/README.md) are inside the app, with the word list. They work without a broker and without internet.

## What works, and what doesn't

| What | In the new app today |
|---|---|
| Practice with pretend money | Works. Tried with a pretend broker, not a real one |
| Live, with real money | Locked for everyone |
| Sign in to a broker | Built for all eight [brokers](brokers/README.md). None has been tried with a real account |
| Live prices | From Upstox only, so Practice needs an Upstox account for now |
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
