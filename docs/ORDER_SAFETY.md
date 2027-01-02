# Order safety

What FlintTrade checks before an order goes, what stops one, and what is still
open. For people who use it and people who change it.

**Live orders are locked for everyone.** The code that sends them is written and
was tried only against stand-ins for each broker. [Before Live can
open](#before-live-can-open) lists what is left.

## The three rules

1. **One path.** An order typed by hand, started by a strategy or chosen by an AI
   goes through the same checks, in the engine. Nothing else can reach a broker.
2. **When in doubt, no new risk.** If a limit, a lot size, a price, an account or
   the decision model can't be read, a new position is refused.
3. **A way out stays open.** An order that the open position proves only closes it
   is never held by a limit, a loss step, a wrong clock or a model. A lower bound
   still applies: it can't close more than is open and not yet waiting to close.

## Practice and Live

There are two modes, set by the engine in your session and never by what an order
says about itself.

| | Practice | Live |
|---|---|---|
| Money | Pretend, ₹10,00,000 to start | Yours |
| Prices | Your broker's, live | Your broker's, live |
| Orders go to | The Practice book on this computer | Your broker |
| Needs | A connected broker | A PIN, an authenticator app, the risk notice, and Live open |

An API key can trade in Practice only. A remote device can't trade Live.

## What an order passes

| Step | What it checks | Where |
|---|---|---|
| Mode and session | Signed in, in the right mode, and the header agrees with it | `engine::session`, `engine::mode_switch` |
| The contract | It exists in today's contract file, in whole lots, within the exchange's freeze quantity and on its price step | `engine::contracts`, `core::orders::listing` |
| The day's lists | F&O ban, delivery-only series, shares the broker takes intraday | `engine::contracts` |
| Is it an exit | Same contract, other side, no more than is open less what waits to close | `core::safety` |
| The decision model | An AI's order needs its yes. For your own order it only warns | `engine::orders`, `engine::ai_permission` |
| The five layers | Kill switch, the day's loss, the order, the positions, the account | `core::safety` |
| Overtrading guard | The wait and the count between entries in one symbol, and a pause after losses | `core::safety::check_entry` |
| The gate | Seals the checked order for ten seconds and one use | `brokers::gated` |
| The router | The seal, the account's permission, the price band, the rate limit and the record of orders. Then it sends | `brokers::router` |

Practice stops after the guard and fills in its own book. The last two steps are
for Live.

### Limits

They are saved settings. Change them under **Settings**, **Risk and safety**, with
your PIN. Set one to 0 to switch it off for yourself; an AI then keeps the starting
value.

| Limit | At the start |
|---|---|
| Futures and options in one order | 5 lots for you, 1 lot for an AI, never above the freeze quantity |
| Shares in one order | No cap for you, 50,000 for an AI |
| Open positions | 10 |
| Margin in use, this order counted | 60% |
| First loss step: no new positions today | 3% of the day's starting money |
| Second loss step: close everything | 5% or ₹50,000, whichever comes first |
| A day's loss over all Live accounts together | Off |
| Wait between entries in one symbol | 60 seconds |
| Entries in one symbol in a day | 10 |
| After three losing trades in a row | 5 minutes' pause |
| Live price away from the market | 5% or ₹2, whichever is more |
| Orders a second at one broker | 10 |

You can also pause one Live account until you let it in again with your PIN.

### Warnings that don't stop you

After an order has gone, its answer can say that the price is outside the day's
circuit limits, that the share is under surveillance, that a stock's contract is near
the expiry at which it settles in shares, or that a 1% move could cost more than
your first loss step.

### Orders by an AI

- The decision model must say yes to each new position, through [Unsloth
  Studio](https://unsloth.ai) on your computer. If it is down, an AI opens nothing.
  If it allows less, nothing is sent, and the AI can ask again for less.
- For Live, a person must also name the AI, the account and the last day, with the
  PIN. The kill switch ends that permission at once.
- No AI can change a limit, turn off the kill switch, settle an unclear order or
  write to its own memory.

No AI is connected to Live orders.

## The kill switch

It has two buttons. **Stop** refuses every new order. **Close everything** also
cancels what waits and closes every position, in Practice from a Practice session,
and in both from a Live one. It is saved, so a restart doesn't turn it off, and
only a person at this computer can. An account counts as closed only when it was
read back empty.

The second loss step closes the same way, on its own account, and tries again until
nothing is left.

## Practice

Practice follows the real rules where it can, and is kinder where it can't.

- A market order fills at the live price, 0.1% worse, and only when that price is at
  most 30 seconds old. A waiting order fills when a live price reaches it while
  FlintTrade runs.
- Selling what you don't hold needs the margin that the broker's calculator asks.
- MIS positions close at 15:20 for shares, 15:25 for futures and options and 23:25
  for commodities. An option settles at its expiry, by the exchange's price.
- Commodity and currency futures block an estimated margin. Their options can be
  bought, and not sold first. Nothing opens after a contract's last day before
  delivery.
- Crypto futures and options are in Delta Exchange's contracts, valued at ₹85 to a
  dollar. A position ends when its loss reaches the maintenance margin, and funding is
  paid every eight hours while FlintTrade runs.
- A share with its future, and a roll to a later expiry, go as one order with two
  legs: both or neither. Live refuses these, because no broker takes two orders as
  one.
- An order sent in parts counts as one entry for the guard. Each part passes all
  the other checks.

## Live orders, once open

**No clear answer.** Each order is saved before it is sent. If the broker doesn't
answer clearly, or the computer stops, FlintTrade never sends it again. New orders on
that account wait until you say which of the broker's orders it was, or the next day
comes. Cancels still go.

**Stops and targets.** The exit of a bracket goes only as its entry fills, for what
has filled. A refused exit is tried again. An entry that fills while FlintTrade is
closed has no stop until the next start, unless the broker holds it. Dhan can hold
an entry, a stop and a target as one order.

**Exits for more than a day** stay with the broker: a stop, a target or both at
Zerodha, Dhan and TradeSmart, and one of the two at Upstox. Every 15 seconds while a
market is open FlintTrade compares them with the position and cancels what is too
much. Nobody does that while FlintTrade is closed.

**Dhan's own loss exit** can close intraday and derivative positions without your
computer. You switch it on for an account, and FlintTrade sets it a quarter beyond
your second loss step.

**Shares you hold** need the depository's approval to sell, unless you signed a DDPI
or a power of attorney. Dhan and Zerodha have a page for it that FlintTrade opens. At
the others you approve in the broker's app. Closing everything can't give that
approval.

**What changed while you were away** is listed at each start and sign-in. FlintTrade
compares what the account holds with what it last saw, and changes nothing.

New positions are also held when:

- the computer's clock is more than 5 seconds wrong;
- a signed [safety notice](INSTALL.md#update) says this version reads a broker wrongly;
- the day's profit or loss can't be worked out, for example while an exchange's file
  of closing prices is missing.

Commodity and currency orders (MCX, NCDEX, NCO, CDS and BCD) are refused at every
broker, exits too. Whether each one counts the quantity in lots or in units is not
proven, and a wrong guess is an order many times too large.

## The record

Every order, refusal, limit change and permission goes into a log on your computer,
where each entry carries the hash of the one before, so a changed entry shows. It
never holds a key or a token.

## Before Live can open

Two constants keep Live locked: `LIVE_ORDERS_OPEN` in `crates/host` and `LIVE_OPEN`
in `apps/desk/core`. Both may become true only after:

- each broker's orders were tried once with a real account and real money: place,
  change, cancel, exit, a stop that triggers, and everything in the next section;
- for commodities and currencies, one lot was placed and read back at each broker;
- a lawyer has read the risk notice;
- the owner of the project says yes.

One stop for a group of Live positions, and Live orders with an API key, are left
out of the first Live version.

## What the brokers' documents leave open

None of this has been tried with a real account. Until it is, FlintTrade takes the
careful reading given here.

| Broker | Open question | What FlintTrade does meanwhile |
|---|---|---|
| Dhan | How far a market order's price protection reaches, and what becomes of a part that doesn't fill | Reads the order again |
| | What the parts of a split order answer | Splits an exit itself |
| | What answers a sale that still needs approval | Shows the broker's words |
| | Whether an entry that filled can be cancelled by its own leg, whether the list shows where a trailing stop has moved to, how long a delivery pair lasts | Watches the exits like any kept one |
| | Whether the loss exit covers derivatives carried overnight | Calls it a second line, not the limit |
| Groww | The sign of a short position | Works it out from its parts |
| | Which month a trigger order's list starts from | Reads several months before it calls them gone |
| | Whether a change counts what has filled, and what becomes of an order over the freeze | Splits an exit itself |
| INDmoney | Margin in use | Works it out, rather too high than too low |
| | Whether the day's order book shows trigger orders from earlier days | Says that closing everything can't cancel what it doesn't see |
| | How the contract file writes an expiry | Refuses a file that reads two ways |
| | Whether exactly 75,000 shares is taken | Asks for 74,999 at most in an exit |
| Kotak Neo | What the day began with | Counts from what is free and in use now, less the day's profit |
| | What a tag may hold, which codes mean trouble inside Kotak | Reads its words too |
| TradeSmart | How a market order's price protection is counted | Sends none |
| | The cash at the start of the day | Takes the cash it gives. If that fell, the limit comes sooner |
| Delta Exchange | What it answers for a contract with no position, and for a halted contract's exit | Shows its words |
| | Whether its wallet history and margins read as documented | Refuses a new order when they don't add up |
| Upstox, Zerodha, Dhan, INDmoney, Kotak Neo | Whether their message that an order changed always comes | Treats it as a bell, and reads the books on a clock as well |
| Upstox, Zerodha, TradeSmart, Dhan, Kotak Neo | Any order for margin-funded shares | Sells them only to close at Upstox and Kotak Neo |

At Delta Exchange the account is in dollars, so your limits in rupees are left out
there and the ones in percent hold. An account whose only loss limit is in rupees has
none there.

## When you change this

- Read [Broker and exchange rules](BROKER_AND_EXCHANGE_RULES.md) first, and date
  what you add.
- Add a test that fails without your change, with a case at the limit and one past it.
- Keep a proven exit free of the new check, and test that too.
- Never give a broker write any other way in than `brokers::router::WriteRouter`.
- Never print a key, a token or an account number in an error or a log.
