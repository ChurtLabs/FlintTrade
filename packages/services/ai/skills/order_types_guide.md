---
name: order_types_guide
category: execution
description: When to use each order type — MARKET, LIMIT, SL, SL-M, IOC, GTC, AMO, bracket, cover
---
# Order Types Guide

## MARKET vs LIMIT

| Order Type | Use When | Risk |
|------------|----------|------|
| MARKET | The instrument and the broker take one, and an immediate fill is critical | Slippage: you get the best available price, not a specific one |
| LIMIT | Everything else, and every option | May not fill if the price never reaches your level |

- **Options:** always LIMIT. FlintTrade sends no market order on an option, on any exchange.
- **Futures, shares and MCX contracts:** the exchanges refuse market orders that come through most brokers' APIs. Some brokers turn one into a limit order with price protection, which may not fill in a fast market. Use LIMIT.
- To be filled at once with a limit, set a buy a little above the best ask, or a sell a little below the best bid.

## SL and SL-M (Stop Loss)

- **SL (Stop-Limit):** triggers at the trigger price, then places a LIMIT order. It can't fill at a worse price than the limit, and it may not fill at all when the price jumps past the limit.
- **SL-M (Stop-Market):** triggers at the trigger price, then places a MARKET order. It gives no say over the price.

Rule: **use SL with a limit price. Never use SL-M on options, index options included.** NSE has taken no SL-M orders on options since 27 September 2021, and FlintTrade sends none on any exchange. SL-M through an API is refused wherever a market order is.

Set the limit past the trigger, lower for a sell stop and higher for a buy stop. A wide gap fills more often at a worse price. A stop that may not fill is not a full protection, so size the position for a jump past it.

## Slippage Considerations

Slippage depends on the spread, the order's size against the quantity on offer, and the hour. Read the live market depth before quoting a figure. Never state a typical number of ticks as a fact.

- One tick on NIFTY and BANKNIFTY options is ₹0.05. Spreads on contracts far from the money or far from expiry are many ticks wide.
- Spreads are widest just after the open and around news.

Include estimated slippage in every P&L projection, on both the entry and the exit.

## Bracket Orders

A bracket order places a main order with a simultaneous target and stop-loss leg. When one leg fills, the other is cancelled automatically.

- Ideal for intraday scalping where you know your R:R before entry.
- Not all brokers support bracket orders via broker — check broker capabilities.

## Cover Orders

A cover order pairs a MARKET entry with a mandatory stop-loss. Lower margin requirement than a naked position. Available intraday only (MIS).

## AMO (After Market Orders)

AMO orders are placed after market hours (15:30–09:00 IST) and queued for the next session's opening.

- Placed as LIMIT orders at a price you are comfortable with at open.
- Useful for delivery (CNC) trades based on end-of-day analysis.
- Do **not** use AMO for F&O — premium values at open will differ from your analysis.

## IOC vs GTC (Day vs Good Till Cancelled)

- **IOC (Immediate or Cancel):** Fills what it can immediately; cancels the rest. Use for partial fills in large quantity orders.
- **Day order (default):** Expires at end of session if unfilled.
- **GTC:** Remains active until filled or manually cancelled. Useful for CNC target orders in delivery portfolios. Verify your broker supports GTC through its native adapter.
