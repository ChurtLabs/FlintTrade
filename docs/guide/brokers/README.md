# Brokers

FlintTrade works with a broker account you already have. This list is in alphabetical order and is not a recommendation.

Checked on 29 December 2026. Prices and rules change, so look at the broker's own page before you pay for anything.

| Broker | In the app today | API for orders | Live prices by API | Sign-in lasts until | Commodity orders by API |
|---|---|---|---|---|---|
| [Delta Exchange India](delta-exchange.md) (crypto) | Not yet | Not found | Not found | You delete the key | Not offered |
| [Dhan](dhan.md) | Reads your account | Free | ₹499 a month plus tax | 24 hours | Listed |
| [Groww](groww.md) | Not yet | ₹499 a month plus tax | Included | 06:00 next day | No |
| [INDmoney](indmoney.md) | Not yet | Free | Included | 07:00 next day | Listed |
| [Kotak Neo](kotak-neo.md) | Reads your account | Free | Included | Not stated | Off since 1 April 2026 |
| [TradeSmart](tradesmart.md) | Not yet | Free at present | Included | 06:00 next day | Listed |
| [Upstox](upstox.md) | Not yet | Free | Included | 03:30 next day | Off since 1 April 2026 |
| [Zerodha](zerodha.md) | Not yet | Free | ₹500 a month | 06:00 next day | Listed |

"Listed" means the broker's page says so. We haven't tried it. Brokerage on each order is separate, and your broker's own price page has it.

**No connection has been tried with real money.** FlintTrade can't send Live orders at any broker today.

The table is about the app you can use today. The [new app](../new-desk.md), which isn't released, has a sign-in for all eight. None of them has been tried with a real account.

## True at every broker

- Orders from an app need a [registered internet address](../static-ip.md).
- You sign in again for each trading day. Nobody can switch that off for you.
- Up to 10 orders a second without registering an algo. FlintTrade stays at 10 or below.
- You can't pledge shares through an app. Do that in your broker's app.
- Your broker may ask you to sign a paper before you send orders by API. See [before you go Live](../going-live.md).

## Keep your keys safe

An API key and its secret can trade in your account. Type them only into FlintTrade on your own computer, where they are stored encrypted. Never send them to anyone, not even in a problem report. No FlintTrade maintainer will ask for them. If one leaks, delete it at your broker and make a new one.
