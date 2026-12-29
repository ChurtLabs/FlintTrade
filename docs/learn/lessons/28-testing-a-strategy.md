---
title: Testing a strategy without fooling yourself
for: algo, rebalancer, option-seller
minutes: 6
checked: 2026-12-28
---

A backtest runs your rules on past prices. It is good at showing that an idea is bad. It is much weaker at showing that an idea is good.

Why the past flatters you:

- You tried many versions and kept the best. Try 100 random rules and a few will look excellent by luck.
- The rule used something you couldn't have known then, such as the day's closing price at 11:00.
- The list of shares holds only companies that survived.
- Charges, the gap between buy and sell, and missed fills were left out.
- Lot sizes and expiry days changed over the years, and the test used today's.

A fairer way:

1. Write the rule before you test it, and say why it should work.
2. Keep the newest part of the data aside. Look at it once, at the end.
3. Count every version you tried and write the number beside the result.
4. Put real charges in, then double the slippage and see whether it still works.
5. Compare it with something simple, such as holding the index.
6. Run it on new days without money. Then use the smallest size.

Look at the worst fall and how long it lasted, as well as the profit. If the test had a year of losses, ask whether you would have kept going.

When it runs by itself, other things break: the internet, the daily sign-in, a restart that sends an order twice. Decide who watches it, and how you stop it.

A smooth line that only goes up usually means a mistake in the test.

## Try it

Take any rule you believe in. Write three ways the past could make it look better than it is.
