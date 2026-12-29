---
title: The Greeks in plain words
for: option-buyer, option-seller, scalper, holder
minutes: 5
checked: 2026-12-28
---

The Greeks answer one question each about an option's price.

| Name | Question | Example |
|---|---|---|
| Delta | How much does it move when the index moves 1 point? | 0.50 means about ₹0.50 |
| Gamma | How fast does delta change? | 0.001 means 100 points add 0.10 to delta |
| Theta | How much does it lose in a day? | -12 means about ₹12 less tomorrow |
| Vega | How much does it move when IV changes by 1? | 8 means about ₹8 |

Suppose a call costs ₹100 with those figures. NIFTY rises 40 points today. Delta adds about ₹20 and gamma a little more. If NIFTY then does nothing for a day, theta takes away about ₹12.

A buyer has theta against them and gamma with them. A seller has the reverse: a little money each quiet day, and a loss that speeds up when the index runs.

Near expiry, options close to the price have high gamma. Delta can go from 0.30 to 0.80 in minutes. A position that looked small at 14:00 can be large at 14:30.

Add the Greeks of all your positions to see the whole picture. Two positions that seem different may be the same bet.

The Greeks come from a model that assumes calm, continuous prices. They are estimates for the next small move. They don't describe a gap.

## Try it

Look at an option chain. Find the strike whose delta is closest to 0.50 and compare its theta with a strike two steps further out. Which loses the larger part of its own price each day?
