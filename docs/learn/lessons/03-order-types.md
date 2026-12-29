---
title: Order types, and which one to use
for: all
minutes: 5
checked: 2026-12-28
---

A limit order buys at your price or lower, or sells at your price or higher. You control the price, but the order may not fill.

A market order takes the best price available now. It fills quickly, but in a thin market the price can be poor.

A stop order waits. When the price reaches your trigger, the order goes to the exchange.

- A stop-loss limit (SL) then sends a limit order. If the price jumps past your limit, it does not fill and you are still in the trade.
- A stop-loss market (SL-M) then sends a market order. NSE does not accept it on options.

Leave a gap between the trigger and the limit. If you hold an option bought at ₹100, a trigger of ₹85 with a limit of ₹82 has room to fill. A trigger and limit both at ₹85 may not.

Orders that reach the exchange through a broker's API have extra rules. NSE does not allow market orders from algos, and it treats every API order as an algo order. An app has to send a limit order just past the best price instead.

A stop that lasts for days is usually called a GTT, for "good till triggered". Your broker holds it. It is an instruction to place an order later, so it can still fail to fill.

An OCO holds a stop and a target together. When one fills, the other is cancelled.

## Try it

In Practice or on paper, choose a share at any price. Write a limit buy 1% below it, a stop trigger 2% below that, and a stop limit a little lower again. Check at the end of the day which of them the price reached.

## Sources

- [NSE order price rules](https://www.nseindia.in/static/trade/limit-price-protection-faqs)
- [The order rules FlintTrade checks, with their dates](../../BROKER_AND_EXCHANGE_RULES.md)
