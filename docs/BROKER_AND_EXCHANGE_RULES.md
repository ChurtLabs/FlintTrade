# Broker and Exchange Order Rules

FlintTrade checks every order against a dated table of exchange, broker, and
product rules before it is sent. The same table drives the order ticket, the
Scalper preset, the option chain, the server order routes, the Practice
sandbox, and backtests.

- **Block** rules stop the order. The ticket shows the message on its reserved
  line and Place stays disabled. The server refuses the same order with HTTP 400
  (`order_rule_blocked`), or HTTP 429 when an order-rate window is full.
- **Warn** rules keep Place enabled and show the message on the same line.
- **Info** is shown, never blocks.
- A rule applies from its effective date. A rule with an end date stops applying
  after it.
- FlintTrade never changes a price the user entered. Option orders opened as a
  market or stop-market order move to a limit or stop-limit order once, when the
  contract is chosen.
- A stop-loss or target is placed as a separate order. Practice does not place
  a stop-loss or target.

The table below is generated from
`crates/core/data/orders/order_rules.json`. Regenerate it
after editing that file:

```bash
python scripts/order_rules_table.py            # print the table
python scripts/order_rules_table.py --check docs/BROKER_AND_EXCHANGE_RULES.md
```

`{name}` in a message is filled in from the order (for example the price band
or the wait before the next order).

| Rule id | Level | Scope | Effective from | Description | Message |
|---|---|---|---|---|---|
| `nse-options-stop-market-discontinued` | Blocks | NSE · all brokers · options · SL-M | 2021-09-27 | NSE stopped taking stop-loss market orders on options. A stop-loss on an option needs a limit price. | Stop-market orders aren't accepted on options. Use stop-limit. |
| `options-stop-market-not-sent` | Blocks | all exchanges · all brokers · options · SL-M | 2025-08-04 | FlintTrade never sends a stop-loss market order on an option, on any exchange. NSE has its own rule. | Stop-market orders aren't accepted on options. Use stop-limit. |
| `options-market-order-not-sent` | Blocks | all exchanges · all brokers · options · MARKET | 2025-08-04 | FlintTrade never sends a plain market order on an option. Every option order carries a limit price. | Market orders aren't accepted on options. Use a limit price. |
| `algo-market-orders-fo-rejected` | Blocks | NSE · all brokers · futures · MARKET, SL-M · not Dhan, Kotak Neo, Practice | 2025-08-04 | NSE takes no market orders from a broker's API in F&O, except from 09:00 to 09:05 in the pre-open session. Some brokers convert them to limit orders with price protection, which may not fill in a fast market. | Market orders in F&O aren't accepted. Use a limit price. |
| `algo-market-orders-nse-shares` | Blocks | NSE · all brokers · shares · MARKET, SL-M · not Dhan, indmoney, Kotak Neo, Practice, Upstox | 2026-04-01 | NSE takes no market orders from a broker's API on shares, except while an auction takes them: 09:00 to 09:05 in the pre-open and 15:31 to 15:36 in the closing auction. | Market orders on shares aren't accepted outside the auctions. Use a limit price. |
| `algo-market-orders-bse-shares` | Blocks | BSE · all brokers · shares · MARKET, SL-M · not Dhan, indmoney, Kotak Neo, Practice, Upstox | 2026-04-01 | BSE takes no market orders from a broker's API on shares. | Market orders on shares aren't accepted. Use a limit price. |
| `algo-market-orders-bse-futures` | Blocks | BSE · all brokers · futures · MARKET, SL-M · not Dhan, Kotak Neo, Practice | 2026-04-01 | BSE takes no market orders from a broker's API in F&O. | Market orders in F&O aren't accepted. Use a limit price. |
| `algo-market-orders-mcx-futures` | Blocks | MCX · all brokers · futures · MARKET, SL-M · not Dhan, Kotak Neo, Practice | 2026-04-01 | MCX takes no market orders from a broker's API. | Market orders on MCX aren't accepted. Use a limit price. |
| `market-order-needs-trade-today` | Blocks | NSE · all brokers · futures and options · MARKET, SL-M | 2022-09-05 | Market orders are allowed only on contracts that have traded during the day. | This contract hasn't traded today. Use a limit price. |
| `nse-stop-limit-gap-options` | Blocks | NSE · all brokers · options · SL | 2023-04-03 | NSE rejects a stop-loss limit on an option more than 20% from its trigger price, or ₹10 for a trigger up to ₹50. | Stop-loss limit must be within ₹{max_gap} of trigger. |
| `nse-stop-limit-gap-futures` | Blocks | NSE · all brokers · futures · SL | 2023-04-03 | NSE rejects a stop-loss limit on a future more than 3% from its trigger price, or ₹1.50 for a trigger up to ₹50. | Stop-loss limit must be within ₹{max_gap} of trigger. |
| `bse-stop-limit-gap` | Blocks | BSE · all brokers · options · SL | 2026-02-09 | On BSE the stop-loss limit price must be within a set gap of the trigger price. | Stop-loss limit must be within ₹{max_gap} of trigger. |
| `bse-stop-limit-gap-index-futures` | Blocks | BSE · all brokers · futures · SL · SENSEX, SENSEX50, BANKEX, FOCIT | 2026-02-09 | BSE rejects a stop-loss limit on an index future more than 2% from its trigger price, or ₹200 for a trigger up to ₹10,000. | Stop-loss limit must be within ₹{max_gap} of trigger. |
| `nse-options-operating-range` | Warns | NSE · all brokers · options · LIMIT, SL | 2026-04-28 | NSE options trade within a daily operating range taken from the contract's exchange circuit limits. Prices outside it are rejected. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `nse-futures-operating-range` | Warns | NSE · all brokers · futures · LIMIT, SL | 2025-09-23 | NSE futures trade within a daily operating range, 10% either side of the last settlement price unless NSE widens it in the day. It is taken from the contract's exchange circuit limits. Prices outside it are rejected. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `nse-futures-closing-band` | Warns | NSE · all brokers · futures · LIMIT, SL | 2026-12-07 | From 15:30 to 15:45 NSE rejects any order on a future more than 3% above or below its closing reference price, the average price from 15:15 to 15:30. The last price stands in for it here, so this warns. | Until 15:45, price may be outside the exchange band (₹{low}–₹{high}). |
| `bse-lpp-sensex-expiry-day` | Warns | BSE · all brokers · options · LIMIT, SL · SENSEX · expiry day | 2026-03-12 | On SENSEX expiry day the price protection range for low-priced options narrows to ₹10. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `bse-lpp-focused-it` | Warns | BSE · all brokers · options · LIMIT, SL · FOCIT | 2026-05-11 | BSE's price protection range on Focused IT options is wider: 80% of the reference price, and at least ₹80. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `bse-limit-price-protection` | Warns | BSE · all brokers · options · LIMIT, SL | 2025-12-01 | BSE rejects limit orders outside its price protection range. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `bse-lpp-index-futures` | Warns | BSE · all brokers · futures · LIMIT, SL · SENSEX, SENSEX50, BANKEX, FOCIT | 2025-12-01 | BSE rejects limit orders on an index future outside its price protection range: 2% of the reference price, and at least ₹200. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `bse-lpp-stock-futures` | Warns | BSE · all brokers · futures · LIMIT, SL | 2025-12-01 | BSE rejects limit orders on a stock future outside its price protection range: 3% of the reference price, and at least ₹1.50. | Price may be outside the exchange band (₹{low}–₹{high}). |
| `nse-limit-price-protection-options` | Blocks | NSE · all brokers · options · LIMIT, SL | 2023-03-31 | NSE refuses an option buy priced above its range, or a sell below it: 40% of the reference price, or ₹20 up to ₹50. The range is worked out from the last price, and for a stop-loss from its trigger. An exit is warned, not blocked. | Exchange range is ₹{low} to ₹{high}. A buy above it or a sell below it is refused. |
| `nse-limit-price-protection-index-futures` | Blocks | NSE · all brokers · futures · LIMIT, SL · NIFTY, BANKNIFTY, FINNIFTY, MIDCPNIFTY, NIFTYNXT50 | 2025-04-30 | NSE refuses an index future buy priced above its range, or a sell below it: 2% of the reference price, or 200 points up to 10,000. An exit is warned, not blocked. | Exchange range is ₹{low} to ₹{high}. A buy above it or a sell below it is refused. |
| `nse-limit-price-protection-futures` | Blocks | NSE · all brokers · futures · LIMIT, SL | 2023-02-06 | NSE refuses a future buy priced above its range, or a sell below it: 3% of the reference price, or ₹1.50 up to ₹50. An exit is warned, not blocked. | Exchange range is ₹{low} to ₹{high}. A buy above it or a sell below it is refused. |
| `order-rate-threshold` | Blocks | all exchanges · all brokers · all instruments | 2026-04-01 | Up to 10 orders per second per exchange. Higher rates need exchange registration. | Not placed. Limit is 10 orders per second per exchange. Retry in 1 second. |
| `self-built-algo-undertaking` | Warns | all exchanges · all brokers · all instruments | 2026-11-20 | Brokers take a written undertaking from every client who trades through an API. It says the client develops their own algos using programming knowledge, and gives up the exchange's grievance process for losses from an algo's logic. A broker can refuse API access without it. | Orders will be sent from this computer through your broker account. The exchange requires your broker to have this undertaking from you: “As a 'Tech Savvy Client' since we are developing our own algos using programming knowledge, we shall have no recourse to the Investor Grievance mechanism of the Exchange in the event of losses incurred on account of the logic of Algo used.” |
| `kotak-market-order-no-ltp` | Blocks | all exchanges · Kotak Neo · options · MARKET | 2026-04-01 | Kotak rejects market orders on contracts with no traded price for the day. | This contract hasn't traded today. Use a limit price. |
| `dhan-order-rate-limits` | Blocks | all exchanges · Dhan · all instruments | 2026-04-01 | Dhan limits orders to 10 per second, 250 per minute, 1,000 per hour and 7,000 per day, with 25 modifications per order. | Not placed. Limit is {limit} orders per {window}. Retry in {wait}. |
| `dhan-modifications-per-order` | Blocks | all exchanges · Dhan · all instruments | 2026-04-01 | Dhan accepts at most 25 changes to one order. | This order has been modified {limit} times. Place a new order. |
| `upstox-order-rate-limits` | Blocks | all exchanges · Upstox · all instruments | 2026-04-01 | Upstox limits orders to 10 per second, 500 per minute and 2,000 per 30 minutes, with new orders, changes and cancels counted together. | Not placed. Limit is {limit} orders per {window}. Retry in {wait}. |
| `modifications-per-order` | Blocks | all exchanges · all brokers · all instruments | 2026-04-01 | FlintTrade sends at most 25 changes to one order, with any broker. Exchanges watch accounts that keep changing orders. | This order has been modified {limit} times. Place a new order. |
| `modifications-build-up` | Warns | all exchanges · all brokers · all instruments | 2026-04-01 | FlintTrade warns from the 20th change to one order. | This order has been modified {count} times. The limit is 25. |
| `dhan-market-price-protection` | Info | all exchanges · Dhan · futures and options · MARKET | 2026-04-01 | Dhan sends API market orders as limit orders with market price protection. The band depends on the instrument and time of day. | Market orders are sent as limits near the last price and may not fill. |
| `kotak-market-price-protection` | Warns | all exchanges · Kotak Neo · all instruments · MARKET | 2026-04-01 | Kotak sends market orders as limit orders within a protection band of the last price. | Market orders are sent as limits within {band} of the last price and may not fill. |
| `dhan-mcx-square-off-winter` | Warns | MCX · Dhan · futures and options · MIS | 2026-11-02 to 2027-03-12 | Dhan squares off open intraday MCX positions from 23:40 while MCX closes at 23:55. | Intraday MCX positions are closed from 23:40. Exit before then. |
| `dhan-mcx-square-off` | Warns | MCX · Dhan · futures and options · MIS | 2026-04-01 | Dhan squares off open intraday MCX positions from 23:15 while MCX closes at 23:30. | Intraday MCX positions are closed from 23:15. Exit before then. |
| `dhan-intraday-square-off` | Warns | all exchanges · Dhan · futures and options · MIS | 2026-04-01 | Dhan squares off open intraday F&O positions from 15:25. | Intraday F&O positions are closed from 15:25. Exit before then. |
| `dhan-shares-square-off` | Warns | all exchanges · Dhan · shares · MIS | 2026-12-07 | Dhan squares off open intraday share positions from 15:20. | Intraday share positions are closed from 15:20. Exit before then. |
| `dhan-shares-square-off-before-december-2026` | Warns | all exchanges · Dhan · shares · MIS | 2026-08-03 to 2026-12-06 | Dhan squared off open intraday share positions from 15:10 until 6 December 2026. | Intraday share positions are closed from 15:10. Exit before then. |
| `practice-market-price-cap` | Info | all exchanges · Practice · all instruments · MARKET, SL-M | 2025-08-04 | Practice and backtests fill a market order only within 3% of the last price. A market order on an option in a backtest becomes a limit at that cap. | Market orders fill within 3% of the last price. |
| `practice-bracket-unsupported` | Blocks | all exchanges · Practice · all instruments | 2025-08-04 | Practice does not place a stop-loss or target. A Practice bracket is refused. | Not placed. Remove SL and Target for Practice orders. |
| `broker-separate-stop-loss-target` | Info | all exchanges · all brokers · all instruments | 2025-08-04 | A stop-loss and target are placed as separate orders. | Stop-loss and target are placed as separate orders with this broker. |
| `stop-loss-limit-at-trigger` | Warns | all exchanges · all brokers · all instruments · SL | 2025-08-04 | A stop-loss limit equal to its trigger leaves no room to fill once the trigger is hit. FlintTrade places its own stop-loss legs past the trigger, as far as the exchange gap and price band allow, or by the default buffer where no exchange limit applies. | Limit equals the trigger and may not fill. Set it past the trigger. |
| `exit-position-closed` | Blocks | all exchanges · all brokers · all instruments | 2025-08-04 | An exit ticket only reduces an open position. The position is read again just before sending, and when it is already flat the exit is not sent. | Position is closed. Order not sent. |
| `exit-quantity-capped` | Warns | all exchanges · all brokers · all instruments | 2025-08-04 | An exit ticket never opens a new position. A quantity above the open position is reduced to the open quantity before sending. | Quantity reduced to {qty}, the open position. |

## Order-rate refusals

Place, modify and cancel share one count per exchange. The eleventh request in
one second is refused with HTTP 429 `order_rule_blocked`, and the first words
name the action:

| Action | Message |
|---|---|
| Place | Not placed. Limit is 10 orders per second per exchange. Retry in 1 second. |
| Modify | Not modified. Limit is 10 orders per second per exchange. Retry in 1 second. |
| Cancel | Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second. |

In Live on Dhan and Upstox, a place or modify over the broker's own budget
(`dhan-order-rate-limits`, `upstox-order-rate-limits`) is refused with HTTP 429
and the row's message, which starts `Not modified.` for a modify. A cancel counts
toward that budget but is never refused by it. A 26th change to one order is
refused with every broker (`modifications-per-order`, and
`dhan-modifications-per-order` on Dhan).

## Where these rules come from

Checked on 29 December 2026. A "copy" is another firm's copy of the notice,
used where the exchange's own page could not be opened.

| Rules | Source |
|---|---|
| `algo-market-orders-*` | NSE counts every order a client sends through an API as an algo order ([NSE questions and answers, 3 November 2025](https://nsearchives.nseindia.com/web/sites/default/files/inline-files/FAQ_Retail_Algo_03112025_NSE.pdf), questions 8 and 11) and takes no algo market orders (NSE/MSD/67753, 29 April 2025, points 8.1.1.12 and 8.1.2.1). The auction exceptions are in NSE/CMTR/73362 (18 March 2026), point 4.4.2. BSE's rule is notice 20240212-41 of 12 February 2024 ([copy](https://teamleaseregtech.com/updates/article/29790/bse-notified-regarding-market-orders-emanating-from-the-algo/)), which names no exceptions, so FlintTrade allows none. Market orders on shares are left to the brokers that protect the price themselves: [Upstox](https://upstox.com/developer/api-documentation/announcements/market-protection) does so by default from 11 March 2026, and [INDmoney](https://api-docs.indstocks.com/normal_orders/) sends a limit order at the live price. MCX's site could not be read: its rows follow the common commodity standards NSE and NCDEX publish. |
| `bse-stop-limit-gap*` | BSE notice 20260114-28 (copy). |
| `bse-lpp-*`, `bse-limit-price-protection` | BSE notice 20251128-56 of 28 November 2025, and BSE's Focused IT notice of 8 May 2026 (copies). The stock futures range is from two brokers' pages. |
| `nse-futures-closing-band` | [NSE questions and answers, 6 November 2026](https://nsearchives.nseindia.com/web/mediaattachment/2026-11/FAQs_for_CM_and_FO_FOR_CAS_2.0_20261109152618.pdf), questions 6, 20, 28, 35 and 36: stock and index futures only, from 7 December 2026. NSE measures it from the average price between 15:15 and 15:30, which FlintTrade does not have yet, so it uses the last price and warns. |
| `nse-futures-operating-range` | [NSE's NIFTY 50 contract page](https://www.nseindia.in/static/products-services/equity-derivatives-nifty50), updated 23 September 2025, which is the date used. NSE can widen the range during the day, so FlintTrade uses the limits the broker reports and never works out 10% itself. |
| `self-built-algo-undertaking` | [NSE/INSP/77559 of 20 November 2026](https://nsearchives.nseindia.com/content/circulars/INSP77559.pdf), paragraphs 3 and 4. |
| `dhan-intraday-square-off`, `dhan-shares-square-off*` | [Dhan, 3 December 2026](https://madefortrade.in/t/important-announcement-intraday-auto-square-off-timings-on-dhan-are-changing-from-7-december/97099): F&O stays at 15:25 after F&O trading moved to 15:45, and shares move to 15:20. |
| `dhan-mcx-square-off*` | [Dhan, 6 November 2026](https://dhan.co/blog/stock-market/what-are-the-latest-auto-square-off-timings/). |

MCX also refuses an algo order that is Immediate or Cancel. FlintTrade does
not check an order's validity against this table yet. It sends no commodity
order in Live, so the check is needed before it does. Kotak Neo has taken no
MCX orders from its API since 1 April 2026
([notice](https://www.kotakneo.com/bulletins/api-orders-disabled-mcx-1-april-2026/)).

Once a week, a GitHub job looks for these figures on the pages listed in
`scripts/rule_sources.json`. It opens an issue when a figure is gone or nobody
has read a page for 120 days. It does not change a rule: a person reads the page
and corrects it. Notices never change, so they are not listed there.

## When a broker refuses an order

FlintTrade does not show the broker's own words, which can name the account. It
explains these refusals itself, from pages read on 30 December 2026:

| Broker | Refusal | Source |
|---|---|---|
| Kotak Neo | Code 100008: the order came from an address not registered with it. Code 1037: the address changed after signing in. | [Kotak Neo](https://www.kotakneo.com/platform/kotak-neo-trade-api/static-ip-details/), from 1 April 2026 |
| Dhan | The strike is out of range, or open interest is below 10 lots. | [Dhan's help page](https://dhan.co/support/orders-and-positions/order-rejections/why-was-my-order-rejected-with-the-reason-strike-price-is-not-within-range-or-oi-is-below-specified-value/) and [risk policy](https://dhan.co/risk-management-policy/) |
| Dhan | The contract expires more than 18 months from now. Dhan's refusal text for this is not published, so FlintTrade adds it when Dhan refuses such a contract without a reason FlintTrade knows. | [Dhan's risk policy](https://dhan.co/risk-management-policy/) |

None of these is checked before sending, as the broker decides.

## Checked by the broker

These rules apply to Live orders but are enforced by the broker, not by
FlintTrade. They are not in `order_rules.json`.

| Rule | Level | Scope | Effective from | Description |
|---|---|---|---|---|
| Static IP for API orders | Broker rejects | all exchanges · all brokers · Live | 2026-04-01 | Brokers must not permit open APIs and allow access only through a unique client-specific API key and a static IP whitelisted by the broker (SEBI circular of 4 February 2025). The framework applies to all brokers from 1 April 2026 (SEBI circular SEBI/HO/MIRSD/MIRSD-PoD/P/CIR/2025/132 of 30 September 2025). Under the exchange implementation standards (NSE circular 471/2025, items A.2 and A.6), a client registers one primary static IP and an optional secondary one, and can change the mapped IP at most once a calendar week. A further change in the same week goes through the broker, in extraordinary cases only. Static IP access is for clients who build their own algos. Your broker may ask for a written undertaking. Orders from an IP the broker has not registered are rejected by the broker. See [Static IP Setup](setup/static-ip-setup.md). |

## What brokers charge

`crates/core/data/orders/broker_charges.json` holds each broker's published
price for an order: Zerodha, Upstox, Dhan, Groww, INDmoney, Kotak Neo and
TradeSmart, plan by plan, with the page it is from and the day it was read. It
also holds what each charges to sell from the demat account and to close an
intraday position itself, and Delta Exchange's fees.

- A price a broker does not publish is unknown, and is never counted as zero.
- Where a broker's own pages disagree, the higher price is used.
- An order FlintTrade sends goes through the broker's API, which INDmoney and
  Kotak Neo price apart.
- These are the prices on the day read. A backtest of an earlier year uses them
  too, because brokers do not publish their old prices.

The engine works out an order's charges, and the price at which it breaks even,
before it is sent. It asks no broker and holds no order back:

- `POST /v1/charges/estimate` takes an `account` (`practice` or
  `upstox:main`) and up to 50 `legs`. Practice takes no brokerage, as its fills
  do not. What is not known is named in `left_out`, and the total of several
  orders is empty when one of them can't be estimated. An order on `CRYPTO`
  takes Delta Exchange's fee and the GST on it, in Practice and at a Delta
  account alike, as an order that fills at once; its price is in rupees a
  contract, and an option also needs `coins_worth`, what the coins in one
  contract are worth in rupees.
- `GET /v1/charges/account/upstox:main` gives the brokerage in use for each kind
  of trade: the broker's published one or the user's own.
- `POST /v1/charges/rate` sets the user's own, and `POST /v1/charges/rate/back`
  goes back to the broker's.

An estimate takes the order as one that fills whole at its price. It leaves out
interest on MTF, and it charges a fund as a share.

The state's and the exchanges' charges are in `indian_charges.json`, each with
the dates it applies from and to. Checked on 29 December 2026:

- Futures and options on USDINR, EURINR, GBPINR and JPYINR pay no transaction
  tax. The [exchange charge](https://zerodha.com/charges/) is ₹0.35 a lakh on
  NSE futures and ₹31.10 a lakh of premium on NSE options, plus NSE's investor
  protection contribution of ₹0.05 and ₹2; BSE charges ₹0.45 and ₹1. Pairs
  quoted in dollars and interest rate contracts have no rates here, so no
  estimate is shown for them.
- The buyer of a commodity option that is exercised pays
  [0.0001% of the strike price](https://www.nccl.co.in/clearing-settlement/commodity-transaction-tax/)
  as transaction tax.
- An exchange-traded fund that mostly holds shares listed in India pays
  [0.001% on the sale](https://www.nseindia.in/static/invest/first-time-investor-sebi-turnover-fees-stt-other-levies)
  when held overnight and nothing on the purchase, since
  [1 June 2013](https://nsearchives.nseindia.com/content/circulars/FATAX23500.pdf);
  sold the same day, it pays 0.025% as shares do. The tax does not cover other
  funds: Zerodha and Geojit name
  [gold, liquid, gilt and international funds](https://support.zerodha.com/category/account-opening/charges-at-zerodha/articles/stt-etfs),
  and silver, which they do not name, is counted with them. A trade not marked
  as a fund is charged as a share, which is never less.

## Expiry days and settlement by date

`crates/core/data/orders/expiry_history.json` holds the weekday each index and
stock contract expired on and how its final price was set, with the dates each
applied and the notice it was read from, for backtests of past dates. Weekly
Bank Nifty, Midcap Select, Financial Services, Bankex and Sensex 50 contracts
end there in November 2024. Most rows start in 2023, where the notices read
begin. An earlier date is unknown, and is never given today's weekday.

Contracts settle on the 15:00 to 15:30 average of the cash market, except from
3 August to 6 December 2026, when they settled on the closing auction price.
The exchanges publish the level of each expiry as `SttlmPric` in their daily
F&O files, and that is the one to use. Without it, an index expiry up to
6 December 2026 settled at the index's daily close, and
`settlement_estimate` works out the others from one-minute candles, to about
0.01% for a share. It is an estimate and must be shown as one.

## Newer tables without a new version

The tables in `crates/core/data/orders` are built into the app.
`orders::rule_files` can use a newer set in their place, from the program's
start. It refuses a set that is not whole, that holds something this version
does not know, or that has lost a rule, a charge, a broker or a message this
version relies on; the built-in tables then stay. So a rule that ends is given
an end date and is never deleted.

After changing a table, run `python scripts/rule_files.py --number` and commit
`set.json` with it. When the change is merged, `rule-files.yml` packs the
tables into one file with that number, GitHub signs where it was made, and both
go on the `rule-files` branch. An installed FlintTrade looks there once a day,
unless the user turned looking off. It keeps a set only if the signature says
it was made by that workflow on main and its number is higher than the one in
use, and uses it from its next start. `GET /v1/updates` says which set is in
use, which one waits for the next start, and whether newer rules need a newer
FlintTrade. A FlintTrade that runs beside the Python backend keeps the built-in
tables.
