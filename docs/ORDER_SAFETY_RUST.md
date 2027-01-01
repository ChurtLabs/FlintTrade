# Order safety: the Rust check

Phase 9 moves the order path to Rust. Before it exits, every rule in
[ORDER_SAFETY.md](ORDER_SAFETY.md) is checked here, line by line, against the
Rust code on `main`: the function that enforces it, the test that proves it,
and where they stand.

Status is one of:

- **matches**: the Rust enforces the rule and a test proves it.
- **deliberate difference**: the Rust decides on purpose otherwise, with its
  row in the known-failures register in [RUST.md](RUST.md#known-failures-register).
- **missing**: nothing in Rust enforces it yet. The Python still does, and
  Live stays locked until the Rust order path passes
  ([Rust Order Path](ORDER_SAFETY.md#rust-order-path)).

Paths are short: `core` is `crates/core`, `brokers` is `crates/brokers`,
`engine` is `crates/engine`,
`desk-core` is `apps/desk/core`, `desk` is `apps/desk/desk`. A test named
`*_vectors` replays golden vectors recorded from the Python. The tests in
`core/tests/order_safety_rules.rs` state one rule each on a plain order.

Checked on 22 Dec 2026 against `main` at `14b75ee`, with #648, the Phase 9 safety rules and the engine's order routes (#659) on top. The rows on AI orders, on the decision model's files (36, 37, 42), on exits (34, 38 to 41)
and 95 were checked again on 30 Dec 2026.

## Summary

| Status | Rules |
|---|---|
| matches | 67 |
| deliberate difference | 35 |
| missing | 0 |
| **Total** | **102** |

Rules this check added to the Rust, each stricter than before. Those the
engine's order routes use run only with `FLINTTRADE_RUST_ORDER_ROUTES` on, as it
is by default on Linux and macOS:

- **One order size limit, in lots.** On the engine's order routes an F&O order
  that adds risk is held to 5 lots from the user, unless they change that or
  switch it off, and 1 lot from AI (an API-key or in-process caller counts as
  AI, and so does the web terminal while it has an API key set; in Live a key
  is refused outright, `api_key_practice_only`), and never
  above the exchange's freeze quantity. It is refused with 400
  `order_lots_limit`. This replaces the unit caps of L1 for those contracts and
  the decision model's 100 units; AI's share orders keep L1's 50,000 and the
  user's have no cap. An exit the open position proves is not held to it.
- **The limits are saved settings behind the PIN.** The engine's order routes
  read them from `order_limits.sqlite` (`store::order_limits`,
  `core::safety::limits`), not from the environment, and refuse a new entry
  with 503 `order_limits_unavailable` while they cannot be read. They start at
  10 open positions, 60% margin with the order's own margin counted, a pause at
  3% of the day's loss and closing at 5% or ₹50,000, whichever is lower. The
  user can switch any of them off with 0, and AI is then held to its starting
  value (`OrderLimits::for_trader`). The Python's 5 positions, 15% hard stop
  and margin without the order still apply on its own routes, as rows 49 and 58
  say.
- **The second loss step closes the Practice account.** It cancels every
  resting order and closes every position at its live price, on each check
  until none is left, the next day too (`engine::order_limits`); a position it
  can't close yet keeps its own exit orders. Otherwise both steps last until the
  next day. Live orders get the same two steps; closing a Live account waits for the
  broker's order path. A proven exit is never stopped by the day's loss.
- **A 1% move is a warning in place of net delta and net vega.** On the
  engine's order routes the user is warned when a 1% move could lose more than
  the day's pause (`core::safety::shock`). An option whose delta is not known
  counts as moving in full with its underlying. Row 59's limits do not run
  there.
- **The engine reads the lot and the freeze itself.** They come from the
  broker's own contract file, downloaded each day and used for that day only
  (`engine::contracts`, `core::orders::listing`). A `lot_size` or `freeze_qty`
  in the request is ignored, and an entry whose lot is not in the file is
  refused.
- **An order's prices sit on the exchange's price step.** The step comes from
  the same contract file, on its own day only. A limit price or a stop's
  trigger between two steps is refused with 400 `price_step`, in Practice too,
  and the message names the prices on either side; nothing is rounded for the
  trader. A changed order is checked when a price changes. An order that only
  reduces a position goes on, and so does any order whose step is not known:
  the exchange still refuses it when its price is wrong.
- **Today's price range and surveillance are warned about, not refused.** Once
  an entry has gone, in Practice or Live, its answer carries `price_range`
  when a limit price or a trigger is outside the instrument's circuit limits
  (from Upstox's full quote, kept for a minute) and `surveillance` when an NSE
  share is under GSM, ASM, ESM or insolvency (NSE's daily list). The range is
  asked for after the order, so it never delays one. The exchange can widen a
  range in the day and has the last word. An exit is not warned, and nothing
  is said when no range or list is known (`engine::day_limits`).
- **A stock's future or option near its expiry is warned about.** On NSE and BSE
  it settles in shares, not cash. From four trading days before the expiry an
  entry carried overnight, in Practice or Live, carries `delivery` in its
  answer: whether the shares must be paid for or handed over, that brokers ask
  for more margin each day, and that they can refuse new orders or close it.
  Nothing is refused here; an exit and an intraday order are not warned
  (`engine::day_limits::delivery_warning`).
- **A share that settles by delivery takes no intraday entry.** Those are
  NSE's series BE, BZ, ST and SZ in the same list. The entry is refused with
  400 `delivery_only`, in Practice too; delivery orders and exits go on.
- **A stock in the F&O ban takes only orders that reduce a position.** The
  list is NSE's own, read each day and used for its trade date only
  (`engine::contracts::BanList`). Any other order on that stock's futures and
  options is refused with 400 `fno_ban`, in Practice too. With no list for the
  day nothing is refused here; the exchange still refuses the order.
- **Losing Live trades pause Live entries.** On each Live entry the account's
  losing streak is worked out afresh from the broker's own fills of the day
  and the positions it began with (`core::safety::closed`). A fill made outside
  FlintTrade counts, an order filled in parts is one trade, and a restart
  changes nothing. The broker reads themselves come with the broker stage.
- **Intraday orders only in the shares Upstox takes intraday.** Upstox
  publishes them each day for NSE and BSE (`NSE_MIS.json.gz`,
  `BSE_MIS.json.gz`), and the engine uses a list on its own day only
  (`engine::contracts::IntradayShares`). An MIS entry in a share the list
  leaves out is refused with 400 `intraday_blocked`, on an Upstox account and
  in Practice; delivery and exits go on. With no list for the day nothing is
  refused here; Upstox still refuses the order.
- **Commodity and currency orders are refused at every broker.** Whether each
  broker counts an MCX, NCDEX, NCO, CDS or BCD quantity in lots or in units is
  not proven: their documents and answers to developers leave it out or
  disagree, and a wrong guess is an order many times too large. So the router
  refuses to place or resize one (`quantity_unit_unproven`), a person's exit
  too. Closing everything sends no quantity for one either: Upstox closes the
  segment itself, and at the others the position is left open and said.
- **Practice trades commodities and currencies.** An MCX or CDS quantity there
  is a whole number of lots, counted in the units the price is for (gold,
  priced per 10 grams, has 100 a lot; the dollar has 1,000). A future blocks FlintTrade's estimate of a broker's margin
  (`Commodity::margin_pct`), an option can be bought but not sold first
  (`practice_commodity_option_sale`), and nothing is opened after a contract's
  last day before delivery (`commodity_ending`): the book closes what is still
  open that evening. A currency contract trades until 12:30 on its last day, so
  its positions close at 12:15. Neither exchange's freeze is looked up.
- **A share and its future go together in Practice only.** `orders/pair` passes
  each of the two through every check of an order of its own, the second with
  the first one's money already taken, and then places both or neither; the
  overtrading guard counts them as one entry. A pair that closes goes on as any
  exit does. No broker takes two orders as one, so in Live it is refused
  (`pair_practice_only`).
- **Rolling to a later expiry is one order, in Practice only.** `orders/roll`
  (`engine::roll`) closes some or all of a carried-forward future or option and
  opens as many units of a later expiry of the same contract, on the same side,
  or does neither. The closing side is a proven exit. The opening side passes
  every check of an entry, with the limits and the margin read as the closing
  one leaves the account, and counts as one entry for the overtrading guard.
  Where it is refused nothing moves, and closing the position on its own is not
  held up. Exits set on the old contract end with it. No broker takes two orders
  as one, so in Live it is refused (`roll_practice_only`).
- **An order sent in parts counts once in Practice.** The first part says how
  large the whole order is and the later ones name it (`engine::parts`), so the
  overtrading guard's wait and daily count see one entry. Its pause after losing
  trades still stops the next part, and every other check runs on each. Only a
  person's own order can go this way, and never past the size it named. In Live
  each part is an entry of its own.
- **Practice trades crypto perpetual futures.** A `CRYPTO` quantity is whole
  contracts of Delta Exchange India, valued in rupees at the exchange's fixed
  85 to a dollar, at any hour. An order blocks its worth over its `leverage`, and
  only that is at stake: the book ends the position when its loss reaches the
  maintenance margin, marked by an order labelled `LIQUIDATED`, and pays or
  takes funding every eight hours. Both need FlintTrade to be running: a
  funding time more than ten minutes past is not paid. An order can be at the
  market, wait at a limit price, or wait as a stop that then goes at the
  market; a waiting one stays until it is filled or cancelled, past midnight
  too. A price off the exchange's step is refused (`price_step`), except on an
  order that only closes. The
  desk's Crypto widget sends nothing in Live, and `leverage` is refused there
  (`leverage_unsupported`), as the account's own setting at the exchange
  decides it.
- **Practice trades options on crypto too.** They are bought at the lowest offer
  and sold at the highest bid; with nobody on that side a market order is
  refused (`crypto_no_quote`), and one past its expiry always is
  (`crypto_expired`). A buyer pays in full, so its `leverage` is 1
  (`crypto_leverage`); a seller blocks a share of the coins' worth and is
  liquidated as a future is. At 17:30 IST waiting orders end, and the position is
  settled at what the exchange says the option paid, never at a guess.

- **Write latches in the broker router.** `WriteRouter` refuses an ordinary
  place, modify or cancel while the kill switch is latched
  (`kill_switch_active`) or the account's MTM latch holds
  (`mtm_breaker_active`), before the gate, as the gateway's write lease does.
  `WriteCall` now carries the latches, so no caller can leave them out.
- **Phase 9 safety rules.** The account ACL, the lifecycle ledger written
  before every adapter call, `OUTCOME_UNKNOWN` blocking later writes and the
  operator's audited decision that clears it, extended verbs through
  `execute_gated`, the kill switch's and the MTM breaker's flatten through
  the emergency path, one overtrading guard per account and per Practice
  book fed by Practice fills, and a fresh tick for the MIS square-off.
  Each is equal to or stricter than the Python; none is wired into the
  engine yet, and Live stays locked.
- **The engine's order routes.** `crates/engine` answers the order,
  mode, kill-switch and Practice routes in Rust: the screen-only mode
  switch, the mode guard and its header check, GTT refused on every submit
  route, admission on every submit route, brackets, the risk-increasing
  modify, the kill switch's latch and reset, the 429 order-cap answer,
  Practice's own budget and the smart-order budget. Practice LIMIT and
  stop orders rest and fill from live ticks (the engine's route refused
  them with 503), a LIMIT the live price has already met fills at once, and the MIS square-off prices every open MIS position
  from its latest tick. Every Live write stops after its admission with
  `live_path_locked`.
- **What sends a Live order, not in use.** A Live place, change or cancel
  that passes its admission is handed to `engine::live_orders::LiveOrders`.
  The app binds `LiveLocked`, which answers `live_path_locked` and sends
  nothing. `flinttrade_host::brokers::orders::LiveWriter` sends to Upstox,
  Zerodha, TradeSmart, Delta Exchange, Dhan, Groww, INDmoney or Kotak Neo,
  whichever the account is at, through the gate and `WriteRouter`, and the
  host binds it only when `LIVE_ORDERS_OPEN` is true; it is `false`. One write at a time is made on
  an account: its last checks read the account with the write before it in,
  and the kill switch is read again as a write leaves. The engine's state is
  let go while an account is read or written, so the kill switch and
  Practice never wait for a broker. Closing Live accounts with the kill
  switch first waits, for 25 seconds at most, for the write on its way, so
  that what it opens is closed too. Each write that may have reached the
  broker is in the audit log with its outcome (accepted, refused or
  unknown), who sent it and the order; a write that never left is not. The
  record is kept in `live_attempts.sqlite` before the order goes and until the
  log has it. After a crash the next start writes what was left: an order
  with no answer by then as `ORDER_OUTCOME_UNKNOWN`, `stopped_before_answer`,
  whether or not it had left. Tried only against a stand-in for each broker.

  An order is saved in `live_attempts.sqlite` before it is sent and removed
  once the broker has answered. One with no clear answer, or in flight at a crash,
  holds back new orders on its account after a restart too, until the next
  day: an order sent here is good for the day at most, and what it did is
  then in the positions. Delta Exchange has no order for the day, so there it
  holds until it is settled. Cancels still go. When the record cannot be saved
  nothing but a cancel is sent.

  A person can also settle one themselves, on any day and with the kill
  switch on. `POST /api/v1/orders/unclear` reads the account's orders from
  the broker and lists, for each order with no clear answer, those of the same
  contract and side that may be it. `POST /api/v1/orders/settle` takes which
  one it was, or that it was none of them, together with the numbers of the
  orders the person was shown. It holds only while a fresh read shows exactly
  those orders, and no sooner than 30 seconds after the order was sent. An
  API key, an AI or a strategy cannot do either. The audit log keeps it as
  `ORDER_OUTCOME_SETTLED`. A broker lists only the orders still working and
  those of today, so for an order from an earlier day the answer says so
  (`sent_before_today`), and the positions must be looked at too. The same
  read says what the daily loss limit did to the account today
  (`loss_close`: `done`, `unfinished` or nothing), so that the person is told
  of a close they did not press.

  Exit-all on one account closes it as the kill switch's second button does,
  without turning the switch on: it cancels every waiting order, closes every
  position at the broker's own figures and reads the account back. Only a
  person can ask for it, and it goes on after a stop. It answers success only
  when the account was read back closed (`exit_all_incomplete` otherwise), and
  waits while the daily loss limit has a close with no answer on its way.

  A bracket sends its entry, and its stop or target only as the entry fills
  (`flinttrade_host::brokers::brackets::Brackets`). The Python sends both at
  once, so an exit could fill first and open a position the other way. While a
  bracket waits, the account's orders are read every 3 seconds; what has
  filled gets an exit of its own, never for more than the position still open
  less what other exits wait to close. A stop's limit lies past its trigger,
  and one whose trigger the price has already passed goes as that limit order.
  An exit that is refused, by the broker or later by the exchange, is tried
  again after a longer wait each time, up to a minute. Each bracket is saved in
  `live_attempts.sqlite` before its entry and before each exit, so it goes on
  after a restart; an entry that fills while FlintTrade is closed has no stop
  until the next start. An order with no clear answer is never sent again: the
  bracket waits until the person settles it. `POST /api/v1/orders/brackets`
  lists a Live account's brackets not done yet and how many units are
  unprotected. The price guard does not measure a bracket's stop, as it does
  not measure the stop of an open position: the exchange's own gap between
  trigger and limit holds it, and an option's needs that room to fill.

  A stop or target for more than a day is left with the broker
  (`engine::kept`, `brokers::kept`, `host::brokers::kept::KeptExits`).
  Zerodha, Dhan and TradeSmart take a stop, a target or a pair of which one
  fires; Upstox one of the two, and it sells or buys at the trigger price
  itself, so a stop there may not fill in a fast market. At Delta Exchange
  every resting stop lasts until it is cancelled. Groww's list of them gives
  one month and kind at a time, INDmoney lists none and none were found in
  Kotak Neo's API, so FlintTrade leaves none there. A sale of shares that
  fires on a later day needs that day's approval at the depository, unless the
  person signed a DDPI or power of attorney; the answer to a kept exit says so
  (`approval`). A broker does not look at the position when one fires, so it
  is placed only for units that are open and that nothing else waits to close,
  and an order of the day that would wait to close the same units is refused
  (`kept_exit_waiting`); closing at the price now is not. Every 15 seconds
  while a market is open FlintTrade compares what it left there with the
  position, and cancels what is more than is open, or places it again for what
  is left; it does so only when two looks 9 seconds apart agree. Nobody does
  this while FlintTrade is closed: a position closed then in the broker's own
  app leaves its stop waiting until the next start. What a person placed at
  the broker themselves is listed and never cancelled. Each is saved in
  `live_attempts.sqlite` before it goes. One with no clear answer is not sent
  again; it is looked for in the broker's list, and holds back new orders
  until the person settles it, on later days too. Cancelling every order
  leaves these, as they protect positions, and says how many; closing the
  whole account cancels them first.

  Dhan also takes an entry with its stop and target in one order, a super
  order, whose stop can follow the price. A bracket with both goes there that
  way, through the same layers and gate as any entry, and one over the freeze
  quantity is refused, since each part would need exits of its own. Dhan's
  documents say that the exits act on what filled of the entry and that one
  cancels the other. They also say that a position closed by another order may
  leave them waiting, so FlintTrade watches them as it does a kept exit
  (`KeptExits`). Dhan can't make the pair smaller, and it goes when its entry
  is cancelled. So when only a part of the position is left, or the rest of a
  part-filled entry is cancelled from FlintTrade, a pair of its own is placed
  for what is open, or a stop of the day for an intraday position, from where
  the stop had followed the price to; that one no longer follows, and for some
  seconds there is none. An entry cancelled in Dhan's own app takes its exits
  along and nothing takes their place. Not tried with a real account: whether
  an entry that is in can still be cancelled by its own leg to end the pair,
  whether the stop's price in Dhan's list is the one it has followed to, and
  how long the pair of a delivery position lasts.

  Upstox, Zerodha, Dhan, INDmoney and Kotak Neo say over a WebSocket when an
  order changed (`flinttrade_brokers::news`, `host::brokers::news`), and the
  brackets and kept exits are then looked at about a third of a second later
  instead of at their next turn, at most once a second or so. The message is
  only a bell: nothing it says is used, and the books are read as ever. The
  looks on the clock go on beside it, so a connection that is lost, or one a
  broker never sends anything on, costs only the head start. A lost connection
  is opened again after 5 seconds, then later each time, up to 5 minutes.
  TradeSmart, Groww and Delta Exchange are looked at on the clock alone:
  TradeSmart's SDK can write its token to a log when it listens, and the other
  two are not connected this way yet. None of it has been tried with a real
  account.

  FlintTrade's daily loss limit works only while FlintTrade runs. Dhan can
  close positions by itself at a loss it was given that day, and a person can
  ask for that on an account (`host::brokers::loss_exit`, `POST
  /api/v1/orders/loss-exit`); it is off until they do. It is set a quarter
  beyond FlintTrade's limit, so that the two do not both close one position,
  and never at a loss that Dhan counts already. One the person set in Dhan's
  app is neither replaced nor ended. Dhan's help pages say that it counts and
  closes intraday and derivative positions, not delivery and MTF, at the
  market price, and that it lasts for the day. So it is a second line and not
  the same limit: with a profit on delivery shares Dhan can reach its loss
  while FlintTrade's figure is still inside. Not tried with a real account:
  whether `INTRADAY` in the API covers derivatives carried overnight as the
  app does, and what Dhan answers when none is set.

  A broker lists shares bought on earlier days apart from its positions. An
  order that sells them is cut to the shares the account still owns, today's
  sales counted, less what other orders wait to sell.

  Resting triggers (GTT orders) that cannot be read, asked twice, do not hold
  back a close of the whole account: its orders are cancelled and its positions
  closed, and it is not called finished, as a trigger may still be waiting.

  Funded shares (MTF) are bought at Upstox, Zerodha, TradeSmart, Dhan and
  Kotak Neo. At Upstox and Kotak Neo they are sold only to close: FlintTrade
  sends no funded sale that opens. Upstox publishes which shares it funds and
  FlintTrade lists them; at the others the broker refuses one it does not. Not
  tried with a real account: any funded order, Upstox's list at its real
  address, and Dhan's margin of several orders, whose documents and SDK name
  the answer's figure differently (both are read).

  Shares held can be sold only with the depository's approval, unless the
  person signed a DDPI or power of attorney. Dhan and Zerodha have a way in
  their APIs (`flinttrade_brokers::approval`): the person opens the page from
  FlintTrade and approves there, and FlintTrade reads what was approved. At
  the other brokers they approve in the broker's own app. Zerodha refuses a
  sale with no approval with HTTP 428, which is told as
  `sell_approval_needed`; what the others answer is not documented. Closing
  an account with the kill switch cannot give the approval: such a sale is
  refused and the account reads as not closed.

  At a start, and at each new sign-in, what an account holds is compared with
  what it held when FlintTrade last looked (`flinttrade_host::brokers::seen`),
  and `GET /api/v1/native/accounts/changes` lists what differs. What it holds
  is kept in `live_attempts.sqlite` every minute while a market is open, and
  only from books read whole. It tells the person and changes nothing. An
  order that filled in the last minute before FlintTrade was shut is listed
  too, as nothing proves who made a change.

  A wrong clock holds new Live orders. `flinttrade_host::clock_check` compares
  this computer's clock every 15 minutes with the `Date` a web server answers
  with (an empty request to raw.githubusercontent.com, where the rule files
  come from). From 2 seconds the desk tells the user; beyond 5 seconds a Live
  order that opens or adds to a position is refused with `clock_wrong`
  (`new_order_hold` in `crates/engine/src/orders.rs`). An order proven to
  close, a smaller order, a cancel, a stop and the kill switch always go, and
  Practice is not held. A clock that could not be compared, or was changed
  since, holds nothing.

  A safety notice can hold new Live orders at one broker, for a version that
  reads that broker wrongly (`holds_live` in
  `crates/update/data/safety-notices.json`). `new_order_hold` refuses with
  `held_by_safety_notice` and the notice's own words, and lets the same orders
  go as a wrong clock does. A notice counts only with GitHub's proof that
  FlintTrade's own workflow made it, and only for the versions it names: one
  that is missing, changed or not proved holds nothing.

  The first Live, and the first after its words change, needs the risk notice
  (`flinttrade_core::risk_notice`). Without Python, `POST /v1/auth/live`
  answers `risk_notice_needed` until the PIN comes with the notice's date and
  with the user's yes or no on the undertaking the exchange has brokers take
  (`self-built-algo-undertaking` in
  [the rules](BROKER_AND_EXCHANGE_RULES.md)). Either answer goes on:
  FlintTrade asks, and judges nothing. The Go Live window also says whether
  orders at the chosen broker were tried with real money, and compares this
  computer's internet address with the one registered there; a different
  address warns and stops nothing. No lawyer has read the notice.

  **Limits across accounts.** Each Live account has its own limits and its own
  day. Two more hold what opens a position, in `new_order_hold`. A person can
  pause one account (`engine::account_pauses`): it takes no new order until
  they let them in again with the PIN, through a restart too. And
  `loss_all_rupees`, off until it is set, is a day's loss over every Live
  account together: once reached, no account takes a new order until the next
  day. It adds up what the daily loss watch measured last, every 30 seconds,
  so an account that could not be measured today is not in it, nor is one
  whose money is not rupees. Neither closes anything, and an exit, a cancel
  and a smaller order always go.

  **A basket.** In Live the desk sends the legs bought first and looks at the
  account's orders every 2 seconds, for up to 30, until each has filled. Only
  then do the legs to sell go (`desk-core::basket::look_again`). A leg that
  has not filled by then rests at the broker, and the legs to sell stay in the
  basket. A share and its future at once stays in Practice, as a broker can
  fill one and not the other.

  The code this needs is built: the desk's Go Live window, its ticket,
  scalper, ladder and basket, and its screens for orders to settle, brackets
  without their stop and the stops a broker keeps. Before `LIVE_ORDERS_OPEN`
  and the desk's own `LIVE_OPEN` may be true:

  - each broker's orders tried once with a real account and real money: place,
    change, cancel, exit, a stop that triggers, and everything its documents
    leave open below;
  - for commodity and currency orders, which are refused until then, one lot
    placed and read back at each broker;
  - the owner's yes.

  Left out of the first Live version: one stop for a group of Live positions
  (each position has its own, and the day's loss limit closes the account),
  and Live orders with an API key.
- **What TradeSmart's documents leave open.** Not tried with a real account:
  how a market order's price protection is counted, so none is sent; how
  long an order's tag may be; how the used part of a margin-funded holding
  moves in the day; whether MCX quantities are lots or units, so commodity
  orders stay refused; and that the cash it gives is what the day began
  with, which the daily loss limit counts from. If that cash fell during the
  day the limit would be reached sooner, never later.
- **What Dhan's documents leave open.** Not tried with a real account: what
  MCX and currency quantities count, so both are refused, and closing
  everything leaves such a position open and says so; how far a market
  order's price protection reaches and what becomes of a part that does not
  fill; what the parts of a split order answer, so FlintTrade splits an exit
  itself; what answers a sale of shares that still needs the holder's CDSL
  approval; and which day the `close` of its prices is of. That last one is
  not used: the previous close comes from the exchanges' own files (below).
  Its prices need
  Dhan's paid data plan, without which a new order is refused too. Dhan's
  sign-in in Rust is used where FlintTrade runs without Python, as the
  installers run it; beside Python, Flask signs in and no Dhan account reaches
  the sender.
- **What Groww's documents leave open.** Not tried with a real account:
  whether a short position's net is below zero, so its sign is worked out from
  its parts; what a trigger order's list counts its month from and how long
  one rests, so several months are read before closing everything calls them
  gone; whether a change's quantity counts what is already filled; what
  becomes of an order over the freeze, so FlintTrade splits an exit itself;
  whether a fill's time without an offset is Indian time, as it is read; that
  the clear cash is what the day began with, which the daily loss limit
  counts from; and when its contract file is new for the day. Its prices name
  no day for their close either, so the previous close comes from the
  exchanges' own files too.
- **The previous close where a broker gives none.** `previous_close.rs` in the
  host takes it from the files the exchanges publish after each session: the
  settlement price of a future or option (NSE's and BSE's), which is what the
  exchange settles the day from, and the closing price of an NSE share. The
  session is the last one before today by NSE's files and calendar; when a
  day that may have been one has no file, nothing is given, never an older
  price. An account has no daily loss figure, and a new order there is
  refused, while it holds from an earlier day a share listed on BSE alone, a
  share that did not trade on the last session, or a share or a contract on a
  company that splits, gives a bonus or otherwise changes its shares today.
  The same goes until the files are in, which the first look downloads. A
  future whose price the exchange lowers for a large dividend counts from the
  price before it. Closing works through all of this.
- **What INDmoney's documents leave open.** Not tried with a real account.
  Its funds do not say what margin is in use, so it is worked out: what the
  day began with, what was added less what was withdrawn, and the day's
  profit, less what is free. A loss counts as margin in use, so the figure is
  too high rather than too low. It does not say
  whether a short position's net is below zero or whether the totals bought
  and sold count what was carried in, so both are worked out from the parts,
  and a position whose parts disagree is left open and said. Its order book is
  the day's: a trigger order placed on an earlier day in INDmoney's own app to
  last until expiry may not be in it, and closing everything cannot cancel what
  it does not see. Also open: how a trigger order that waits reads in the book;
  whether a change's quantity counts what is already filled; whether an order
  for exactly 75,000 shares is taken (an exit asks for 74,999 at most); how its
  contract file writes an expiry, so one that could be read in two ways refuses
  the file; and when that file is new for the day. INDmoney turns a market
  order into a limit order near the price, so an exit can rest unfilled; the
  next look at the account sees it.
- **What Kotak Neo's documents leave open.** Not tried with a real account;
  Kotak's own Python SDK, version 3.0.13, was read in place of documents.
  Kotak does not say what the day began with, so the daily loss limit counts
  from what is free and in use now, less the day's profit. A loss is not
  added back, so the limit can come sooner for it; money added during the day
  and pledged margin count as there from the start, so it can come later for
  those.
  Also open: what a tag may hold; whether a change's quantity counts what is
  already filled; what becomes of an order over the freeze, so FlintTrade
  splits an exit itself; which codes mean trouble inside Kotak, so its words
  are read too; what MCX quantities count, so those orders are refused and
  closing everything leaves such a position open and says so; where carried
  margin-funded shares show; and when its contract files are new for the
  day. Where Flask runs, it still signs Kotak Neo accounts in, so none
  reaches the sender there.
- **Delta Exchange's own money.** A new order there runs the same checks as
  anywhere else, on a market that never closes. Its money is dollars, so the
  limits in rupees (the daily loss and the price guard) are left out for it
  and never compared with dollars; the limits that are a percentage or a
  count hold. An account whose only daily loss limit is in rupees therefore
  has none there, and one whose only price guard is in rupees gets the
  starting 5 %. The warning about a 1 % move is in rupees and is not given.
  The margin of an order is FlintTrade's estimate, as Delta has no
  calculator. A new order is refused when the day's profit or loss cannot be
  worked out: while the account holds coins, trades a spot pair or a contract
  that pays in the coin, or its wallet's history does not add up. Practice
  does not trade there, as its money is rupees. Not tried with a real
  account: what Delta answers for a contract with no position, a halted
  contract's exit, and whether its wallet history and margins read as its
  documents show them.
- **The engine's routes in the host, behind a switch.** With
  `FLINTTRADE_RUST_ORDER_ROUTES` on (the default on Linux and macOS), the host answers the
  routes above itself and Flask keeps the rest. Sessions are checked as the
  Python's `decode_token` checks them, from the same `jwt_secret`, revoked
  ids, password change and account binding (`engine::jwt`), and stricter
  where it can be; the calendar is core's session rules with each
  exchange's holidays, and an unloaded year or an unanswered venue reads as
  closed (`engine::market`); a resting Practice order's ticks come from
  the host's own price feed, no older than 120 seconds (30 for a market
  order, which fills 0.1% worse than the price); a Practice sale past what is
  held opens a short on the margin Upstox's calculator gives, and is refused
  when that cannot be read; the Practice book
  is the account Flask keeps on disk, changed under one lock by whichever
  engine is working on it, and an order is refused when it cannot be read
  or saved; the kill switch
  hands its emergency writes to the Python engine and is audited. Started
  with no Python, the host always answers these routes, makes the Practice
  account itself and has no other engine to hand anything to. The
  decision model is asked through Unsloth Studio (row 36); until one is
  connected, a new AI entry is refused.
- **AI's Live permission.** `engine::ai_permission` keeps which AI may trade
  Live, on which account and until when, given on the desk with the PIN and
  ended by the kill switch; `engine::orders` checks it before and after the
  other checks. Who gave or ended it, and when, is kept in the same file in
  the same step (`ai_permission_log`). The Python has nothing like it. No AI
  is connected to these routes yet, and the rules under AI orders below are
  still to come.
- **The mode change in Rust, behind its own switch.** With
  `FLINTTRADE_RUST_SIGN_IN` on (off by default), the host makes the session
  itself (`engine::signin`): Live needs a screen, the PIN and a confirmed
  authenticator, the old session is ended before the new one is given, and
  of two requests presenting one session only the first is answered. Wrong
  codes count towards the lockout. Live orders stay locked either way.
- **The overtrading guard after the five layers.** `safety::check_entry`
  runs `check_order`, then the guard for a new entry that is not a strict
  reduction, and `OvertradingGuard::admit` checks and counts the entry in one
  step, as the engine's `SafetySystem.check_order(overtrading_entry=True)`
  does.

## Modes

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 1 | Two modes, Practice and Live; a retired `explore` claim never places. | `core::safety::gate::Mode` holds only Practice and Live, so an explore request cannot reach the gate. | `mint_vectors` (`safety_gate_vectors.rs`; the explore mint is checked as unrepresentable) | deliberate difference (`gate-two-modes`) |
| 2 | The desk sends a Practice order only on an engine reading from the last 30 seconds: Practice, Live locked, a broker connected. With no mode or in Live it sends nothing. | `desk-core::order_gate::order_gate` | `practice_orders_are_refused_unless_the_engine_confirms_practice`, `with_no_mode_or_in_live_nothing_is_sent` (`desk/src/order_gate.rs`) | matches |
| 3 | Practice closes open MIS positions at the square-off time (shares, futures and options, and MCX each at their own); NRML and CNC are not touched. | `core::practice::PracticeConfig::square_off_due`, `PracticeBook::intraday_due`, `PracticeBook::square_off_all` | `square_off_is_due_from_its_minute` (`core/src/practice/config.rs`), `practice_squares_off_only_open_mis_positions_once_their_time_has_come` | matches |
| 4 | A square-off price must be a tick no older than 120 seconds; a position with no fresh price stays open and is tried again. | `core::practice::PracticeBook::square_off_intraday`, `SQUARE_OFF_MARK_MAX_AGE_SECONDS` (added): on a due trading exchange it cancels the resting MIS orders and closes each MIS position at a tick no older than 120 seconds; the others are listed under `needs_price` and stay open. | `practice_square_off_needs_a_tick_no_older_than_120_seconds` | matches |
| 5 | Live stays locked: the desk has no Live control, and only Upstox, Zerodha, TradeSmart, Delta Exchange, Dhan, Groww, INDmoney and Kotak Neo may write. | `brokers::router::UNLOCKED_BROKERS`; the desk's gate sends Practice only. The app binds `engine::live_orders::LiveLocked`; `host::brokers::orders::LiveWriter` calls the router and is bound only when `LIVE_ORDERS_OPEN`, which is `false` (added). | `an_adapter_under_another_ones_name_is_locked` (`brokers/tests/router.rs`), `the_desk_sends_only_practice_orders_to_one_route` (`desk/src/order_gate.rs`), `an_order_goes_from_the_route_to_upstox_and_back_only_when_live_is_open` (`host/tests/brokers.rs`) | deliberate difference (`broker-write-locks`) |
| 6 | The mode changes only from a screen: `POST /v1/auth/mode` and `/v1/auth/live` refuse the API key and automation with 403 `mode_switch_screen_only`. | `engine::mode_switch::handle`, `screen_switch_refusal` (added): the API key and in-process automation (`InProcess`, which no HTTP request can carry) are refused before the body, PIN or session is read; the switch itself is never called. | `the_mode_switch_refuses_the_api_key_and_in_process_automation_before_reading_anything` (`engine/tests/modes.rs`) | matches |
| 7 | A mode that cannot be read sends nothing: a missing claim is 401, an unknown one 400. | `Mode::from_code` reads only `practice` and `live`; `engine::session::order_mode`, `mode_claim` (added): no session or no claim is 401, a claim that is not text or names no mode 400, Example 403 `mode_blocked`, on place, modify, cancel and cancel-all. | `a_missing_claim_is_401_and_an_unknown_or_unreadable_one_400` (`engine/tests/modes.rs`) | matches |
| 7a | A saved strategy trades on Practice only. | `engine::orders::by_strategy` (added): `InProcess::PracticeStrategy` may place and cancel single orders, with the Practice header and no Live session; anything else is 403 `strategy_practice_only`. It has its own order budget and is checked as automation. The kill switch and a restart end it (`host::strategy_runs`). | `engine/tests/practice_strategy.rs`, `host/tests/strategy_runs.rs` | added |

## Order-gating model

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 8 | Every submit route (place, routed place, exit-all, a one-leg bracket) goes through admission when it is placed. | `engine::orders` (added): place, routed place, a bracket and exit-all each run admission (order rules, quantity, account reads, the decision model, the five layers and the overtrading guard; exit-all its confirmation, Layer 5 and a readable position book); a place, a bracket and exit-all then go to `engine::live_orders::LiveOrders`, which in the app is that lock. An exit the open position proves skips the decision model. | `every_submit_route_goes_through_admission_and_live_stays_locked`, `a_live_entry_runs_the_overtrading_guard_after_the_five_layers`, `a_live_order_the_layers_refuse_is_403_with_its_layer` (`engine/tests/admission.rs`) | deliberate difference (`engine-routes-stricter`) |
| 9 | The mode guard runs first; an `X-FlintTrade-Mode` header that disagrees with the claim is 403. | `engine::session::header_mismatch` (added), checked before the claim on every order route, and also on the routed writes, exit-all, the kill switch and the bracket guard. | `a_mode_header_that_disagrees_with_the_signed_claim_is_403` (`engine/tests/modes.rs`) | matches |
| 10 | The decision model admits or refuses before SafetySystem (Live) or the sandbox (Practice). | `engine::live::decision_check` (added) runs before `safety_refusal` on Live and before the Practice book; the model itself is a trait (`DecisionModel`) whose default is down. Differs: it stops AI orders only. The user's own order goes on with a warning, and one with no note is not asked about. | `every_submit_route_goes_through_admission_and_live_stays_locked`, `the_decision_model_admits_ai_practice_entries_and_exits_skip_it`, `the_model_only_warns_on_the_users_own_order`, `a_model_that_is_down_never_stops_the_users_order`, `a_live_exit_skips_the_model` (`engine/tests`) | deliberate difference (`decision-model-warns-user`) |
| 11 | An allowed Live place runs `check_order` L5, L4, L1, L2, L3, then the overtrading guard for a new entry that is not a strict reduction. | `core::safety::check_order`, `core::safety::check_entry` (added) | `check_order_vectors` (`safety_vectors.rs`), `layers_run_l5_l4_l1_l2_l3_and_stop_at_the_first_refusal`, `overtrading_runs_after_the_five_layers_on_new_entries_only` | matches |
| 12 | `gate_order` mints the `SafetyContext` bound to the order and the principal; it runs no layer and is the only mint. | `core::safety::gate::gate_order`, `admit_order`; `SafetyContext` has private fields and no constructor. | `mint_vectors`, `admit_vectors` (`safety_gate_vectors.rs`) | matches |
| 13 | The router refuses a read-only broker session. | `brokers::router::WriteRouter` (`admit`) | `a_read_only_session_is_refused_before_the_gate` | matches |
| 14 | The session provider applies the account ACL before the write. | `brokers::router::AccountAcls`, `WriteRouter` (`admit`; `WriteCall::acls`), on place, modify, cancel, extended and emergency writes (added) | `an_actor_not_listed_for_the_account_is_refused_before_the_gate`, `execute_gated_holds_the_latches_and_the_acl_for_ordinary_writes` | deliberate difference (`acl-no-first-use-claim`) |
| 15 | `_verify_safety` re-HMACs the context, matches it field by field (order, mode, caller, actor, account) and consumes the one-shot gate. | `core::safety::gate::verify_at_broker`, `GateLedger` | `verify_vectors`, `ledger_vectors`, `a_spent_context_cannot_be_used_twice` (`safety_gate_vectors.rs`); `a_gate_id_is_spent_once`, `a_context_for_another_order_does_not_verify` | matches |
| 16 | A context whose check is refused is spent too. | `verify_at_broker` takes the context by value. | `a_spent_context_cannot_be_used_twice` | deliberate difference (`gate-context-spent`) |
| 17 | The order rules and the broker's order budget run after the gate (`OrderRuleRefused`, `OrderBudgetExceeded`). | `WriteRouter` (`admit_rules`, `check_budget`); `core::orders::rules`, `core::safety::budget::OrderBudget` | `order_budget` (`safety_guards_vectors.rs`), `the_rule_grid_matches` (`orders_vectors.rs`), `an_order_the_rules_cannot_read_is_refused` | matches |
| 18 | An order whose symbol the rules cannot read is refused. | `WriteRouter` (`order_not_readable`) | `an_order_the_rules_cannot_read_is_refused` | deliberate difference (`broker-rules-bare-future`) |
| 19 | The exit cap reads the broker's net position just before the write, cuts an exit to it, refuses a flat or same-side position, and refuses when the position cannot be read. | `brokers::router` (`cap_exit`). It also counts delivery shares of earlier days, which a broker lists apart (`WriteCall::shares`, added), and leaves room for exits already waiting in the order book (a resting trigger, such as a GTT, is not counted here; `host::brokers::kept` refuses an exit that would wait beside one FlintTrade placed), and refuses when they close it all (`exit_already_waiting`, added) | `an_exit_leaves_room_for_the_exits_already_waiting`, `shares_of_earlier_days_can_be_sold_as_an_exit`, `an_exit_is_cut_to_the_open_position`, `an_exit_with_no_open_position_is_refused`, `an_exit_whose_position_cannot_be_read_is_not_sent` | matches |
| 20 | The algo tag is stamped and counted against its ceiling. | `WriteRouter` (`tag`), `core::safety::algo_tag::AlgoTagGuard` | `algo_tag` (`safety_guards_vectors.rs`) | matches |
| 21 | Only then is the attempt written to the lifecycle ledger and the adapter called. | `core::safety::lifecycle::LifecycleLedger` (`prepare_dispatch`, `mark_invoked`, `acknowledge`, `mark_not_sent`); `WriteRouter` (`begin`, `finish`) after the rate cap, just before the adapter (added) | `the_attempt_is_written_to_the_ledger_before_the_adapter_is_called` | matches |
| 22 | A Practice place never enters the broker router. | `WriteRouter` (`practice_mode`) | `practice_requests_never_reach_the_broker` | matches |
| 23 | A quantity that is not a positive multiple of the lot is refused; so is an order whose lot size is not verified. | `core::orders::freeze::admit_quantity` (`NotLotMultiple`, `LotUnknown`, `NotPositive`); on the engine's routes the lot is the one in the broker's contract file (`engine::contracts`), never the request's | `quantity_admission_matches_or_fails_closed` (`orders_vectors.rs`), `admission_fails_closed` (`core/src/orders/freeze.rs`), `engine/tests/lots.rs` | matches |
| 24 | NSE index caps (NIFTY 1,800, BANKNIFTY 600, FINNIFTY 1,200, MIDCPNIFTY 2,800, NIFTYNXT50 600, NIFTYFPI 8,500), a broker `freeze_qty` first, the cap in whole lots, the order not split. | `freeze::resolve_freeze_quantity`, `admit_quantity` (`OverMax`); `core/data/orders/freeze_quantities.json`. On the engine's routes the freeze is the one in the broker's contract file, then this table; the request's `freeze_qty` is ignored. An order that says it is an exit, and is proven to be one, may be over the freeze: Upstox splits it | `freeze_limits_and_placeable_caps_match` (`orders_vectors.rs`), `nifty_places_at_most_whole_lots_under_the_freeze`, `an_exit_over_the_freeze_goes_on_for_upstox_to_split` | deliberate difference (`order-lots-limit`) |
| 25 | BSE caps (SENSEX options 1,000 and futures 500, BANKEX 900 and 600, SENSEX50 1,800) when the broker sends no `freeze_qty`. | The same, BSE tables | `freeze_limits_and_placeable_caps_match`, `nifty_places_at_most_whole_lots_under_the_freeze` | matches |
| 26 | A GTT body is 422 `gtt_unsupported` on every submit route, before the decision model. | The Upstox adapter refuses a `gtt` variety and a GTT order id (`variety_not_ported`); `engine::gtt::variety_refusal` (added) refuses any spelling of GTT with 422 `gtt_unsupported` first on place, routed place, exit-all, a bracket and the smart-route start. Stricter: a `variety` that is not text is 400. | `a_gtt_body_is_422_on_every_submit_route_before_anything_else` (`engine/tests/modes.rs`), `every_spelling_of_gtt_is_refused` (`engine/src/gtt.rs`), `upstox_write_vectors` | deliberate difference (`engine-routes-stricter`) |
| 27 | No submit route reaches a broker's forever or super-order endpoint. | The `Broker` trait writes only place, modify and cancel. | none needed: no such write exists | matches |
| 28 | A bracket: one stop-loss or one target, each leg admitted; Practice is 403 `practice_unsupported`; GTT, a broker-held variety, both legs and a trailing stop are refused. | `engine::bracket::place`, `advanced_guard` (added): in Practice the entry passes the checks of a Practice place and the engine watches its stop and target (`engine::position_exits`); Live without the PIN 403 `live_locked`; a trailing stop and both legs 422, neither 400, GTT and `super`/`forever` 422; the exit leg is admitted through the five layers, then the entry as an entry, and both go to `LiveOrders::bracket`, which sends the exit only as the entry fills (`host::brokers::brackets`). In Practice both may be given. Stricter: the prices must be positive numbers, a stop or target on the wrong side of the entry is 400 `exit_wrong_side`, and a disagreeing mode header is 403. Upstox refuses the bracket and cover varieties. | `a_bracket_takes_one_stop_loss_or_one_target_and_refuses_the_rest` (`engine/tests/admission.rs`), `an_entry_brings_its_stop_and_target_measured_from_its_fill` (`engine/tests/position_exits.rs`), `a_bracket_hands_its_entry_and_its_one_exit_over_together` (`engine/tests/live_orders.rs`), `a_brackets_stop_is_sent_as_its_entry_fills_and_never_for_more`, `a_bracket_never_opens_a_position_the_other_way` (`host/tests/brokers.rs`), `upstox_write_vectors` | deliberate difference (`engine-routes-stricter`) |
| 29 | Ordinary modify and cancel are blocked while Layer 5 is latched; a cancel is not exempt. | After a stop a person's cancel, exit, or change to an order that only closes a position goes on, once the account proves it. An AI's does not, and nobody's does while the Live accounts are being closed (`kill_switch_closing`). `engine::orders::kill_block`, `KillState::for_a_write`; `WriteRouter` keeps its latches for whatever the engine does not vouch for. | `while_stopped_a_person_can_cancel_and_close_but_not_open`, `while_stopped_an_ai_can_neither_cancel_nor_close`, `nothing_of_ones_own_is_sent_while_everything_is_being_closed` (`engine/tests/live_orders.rs`), `a_latched_kill_switch_refuses_every_write_before_the_gate` | deliberate difference (`stop-lets-exits-go`) |
| 30 | A risk-increasing modify runs `check_order`; a proven no-increase modify and a cancel skip it. | `engine::orders` (`live_modify`, added): blocked while Layer 5 is latched, save as row 29 says; the resting order is read and the replacement classified: the same contract, side and product, no more units and no more margin skip the layers; anything else runs `check_order` on the proposed order. An unreadable order or margin sends nothing. Upstox can't change a contract, side or product, so its writer refuses that (`unsupported_change`). | `a_risk_increasing_modify_runs_the_layers_and_a_proven_reduction_skips_them`, `while_layer_5_is_latched_a_cancel_goes_on_and_a_change_to_an_entry_does_not` (`engine/tests/admission.rs`) | matches |
| 31 | Modify and cancel are minted over the canonical fingerprint with `_op`, and the router re-verifies. | `core::safety::gate` canonical JSON; `brokers::gated::GatedModify`, `GatedCancel` | `canonical_vectors`, `verify_vectors`, `a_place_payload_cannot_modify` | matches |
| 32 | An extended verb is minted by `gate_broker_write`: one of the 13 `GATED_WRITE_VERBS`, `_op` equal to the verb. | `core::safety::gate::gate_broker_write` | `the_write_verbs_are_the_engines`, `mint_vectors` | matches |
| 33 | `execute_gated` re-verifies and dispatches an extended verb. | `WriteRouter::execute_gated`, `brokers::GatedWrite`, `Broker::execute` (added): the verb and `_op`, the latches, lock, ACL, read-only check and gate, then the tag, rate cap and ledger | `execute_gated_reverifies_and_dispatches_an_extended_verb`, `execute_gated_holds_the_latches_and_the_acl_for_ordinary_writes`, `emergency_writes_pass_the_latches_but_only_as_reducing_verbs` | matches |
| 34 | Exit-all records a reduce-only proof for each contract before it requests exits. | No record is made beforehand. `host::brokers::orders` (`exit_all`) closes from what the broker's own positions show, cancels what waits first, and reads the account back. | `a_person_closes_the_whole_account_and_again_when_more_is_opened`, `the_daily_loss_limit_cancels_and_closes_the_account_once` (`host/tests/brokers.rs`) | deliberate difference (`exit-proof-at-the-door`) |

## Decision model admission

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 35 | A typed verdict (`allow`, `reason`, `limits`); a denial or a clamp stops before SafetySystem and the sandbox; the model cannot raise a quantity or overturn a rule. | `engine::live::Verdict`, `decision_check` (added), for an AI order: a denial is 403 `decision_model_denied`, a clamp 409 `decision_model_clamp` naming the quantity, and neither places; an allowed order is placed at the quantity asked for, never the model's, and still runs every layer after it. | `the_decision_model_admits_ai_practice_entries_and_exits_skip_it`, `the_decision_model_cannot_raise_a_quantity` (`engine/tests/practice.rs`) | deliberate difference (`decision-model-warns-user`) |
| 36 | Down is checked first and refuses Practice and Live; an uncertain answer clamps in Practice and denies in Live. | `engine::decision::NoteModel` (added) on `core::safety::decision_model::admit_new_order`: the model's state first, then the note's length, Live's qualification, an empty note as uncertain, and the three A/B questions at the engine's thresholds (deny 0.80, uncertain 0.55). The state is let go while the model is asked (`engine::Held::unlocked`), so the kill switch latches meanwhile and stops that order; the book, the account and the time are read again after. The host asks Unsloth Studio (`host::engine::studio`); it holds no qualification yet, so every Live AI entry is refused as not qualified. Differs: the model sets no quantity limit, so an uncertain answer or an empty note lets a Practice order through whole and still denies Live. | `a_model_that_is_down_refuses_every_ai_order_unasked`, `an_uncertain_answer_or_an_empty_note_lets_practice_through_whole`, `the_model_sets_no_quantity_limit`, `live_ai_needs_a_qualified_model_and_a_certain_answer`, `the_kill_switch_latches_while_the_model_is_asked_and_stops_that_order` (`engine/tests/decision.rs`), `a_connected_studio_admits_ai_practice_orders_and_a_failure_takes_it_out_of_use` (`host/tests/engine.rs`) | deliberate difference (`decision-model-no-quantity`) |
| 37 | The model's weights and manifest are hashed against the pins before launch, and rechecked on Ready and each watch tick. | `host::engine::model_files`: the five pinned files of Laya English are hashed before the model is first asked anything, and a missing, changed or extra file that would be loaded takes it out of use. They are compared again by inode, size and time every 5 seconds and at every order. It needs the model's folder in the hand-over, from an Unsloth Studio on this computer; without one the files are unchecked, which Live refuses. Unsloth Studio never says which folder it loaded, so this proves what is on the disk only. | `the_pinned_files_are_checked_before_the_model_is_asked_and_at_each_order`, `a_model_with_other_files_is_never_asked`, `only_the_pinned_model_in_a_studio_here_can_have_its_files_checked` (`host/src/engine/studio.rs`), `a_folder_that_is_not_the_pinned_one_fails`, `the_pin_is_the_python_engines` (`host/src/engine/model_files.rs`) | matches |
| 38 | A reduce-only close qualifies only when it reduces the same contract without changing its sign, within the open quantity minus pending exits; unreadable books establish nothing. | `engine::live::reduces`: the same contract and product, on the other side, no more than is open less every order already waiting on that side. Positions or orders that can't be read prove nothing, and the order is checked as an entry. | `a_close_counts_the_closing_orders_already_waiting`, `while_stopped_a_person_can_cancel_and_close_but_not_open` (`engine/tests/live_orders.rs`) | matches |
| 39 | A second exit while one is pending is 409 `exit_pending`; unreadable broker orders with a retained exit are 409 `exit_orders_unreadable`. | `brokers::router` (`cap_exit`): exits already waiting count against the position. A second one is cut to what is left, and refused with 403 `exit_already_waiting` when nothing is. Orders or positions that can't be read are 403 `position_unreadable`. | `an_exit_leaves_room_for_the_exits_already_waiting`, `an_exit_whose_position_cannot_be_read_is_not_sent` (`brokers/tests/router.rs`) | deliberate difference (`exit-proof-at-the-door`) |
| 40 | Exit-all needs a server-side reducing proof: unavailable evidence is 503, ambiguous 409, and neither sends a square-off. | `engine::orders::exit_all` answers 503 when the positions cannot be read. After that nothing is sent that the broker's own positions do not show, and an account that cannot be proven closed is 502 `exit_all_incomplete`, never closed. | `a_person_closes_a_whole_account_after_a_stop_too` (`engine/tests/live_orders.rs`), `a_person_closes_the_whole_account_and_again_when_more_is_opened` (`host/tests/brokers.rs`) | deliberate difference (`exit-proof-at-the-door`) |
| 41 | Cancel-all only requests cancellation; an acknowledgement is not a closed position. | `host::brokers::orders` (`cancel`, `cancel_all`) answers `cancel_confirmed: false` and closes no position. | `a_cancel_sends_the_order_number_and_cancel_all_every_one` (`host/tests/brokers.rs`) | matches |
| 42 | The desk opens incident class `decision_model` when the model is Down, which closes a new Live place. | The server refuses, not the screen: while the model is down every new AI order is refused, and the user's own goes on with a warning. `GET /api/v1/operator/status` gives the model as `ready` or `down` with the reason, for the screens to show; the desk shows no notice of it yet. | `a_model_that_is_down_refuses_every_ai_order_unasked`, `a_model_that_is_down_never_stops_the_users_order` (`engine/tests/decision.rs`), `a_new_user_finishes_setup_and_can_start_on_a_broker` (`host/tests/alone.rs`) | deliberate difference (`decision-model-warns-user`) |

## Unknown broker outcomes

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 43 | An adapter call whose acknowledgement is lost is `OUTCOME_UNKNOWN` and blocks later normal writes. | `LifecycleLedger::mark_outcome_unknown`, `assert_write_ready`; `WriteRouter` holds the attempt as its fault and refuses every later ordinary write on that account but a cancel (`lifecycle_faulted`, `lifecycle_outcome_unresolved`; the Python refuses them on every account, cancels too: `lifecycle-one-account`); a clean snapshot does not clear it (added). The broker's own 4xx refusal, other than its timeout, says that it did not take the write, so it is not unknown (`lifecycle-broker-refusal`) | `a_lost_acknowledgement_is_outcome_unknown_and_blocks_the_accounts_later_orders`, `an_unknown_outcome_holds_back_only_its_own_account`, `a_ledger_carried_over_a_restart_holds_its_unknown_attempts`, `an_order_the_broker_turned_down_is_not_unknown` | deliberate difference (`lifecycle-broker-refusal`, `lifecycle-one-account`) |
| 44 | Recovery is the operator's decision in the Reconciliation widget, under the outcome lease, against a fresh selector snapshot. | `LifecycleLedger::prepare_resolution`, `record_snapshot` (added): the typed attempt, selector and date must match; the snapshot (the forced reconciliation's generation) must come after the outcome became unknown; snapshot times only move forward and a pending retry needs a newer generation. The widget, the PIN-unlocked session and the lease are the engine's and the desk's (`&mut` holds the ledger here). | `a_decision_needs_its_exact_selector_and_a_snapshot_after_the_unknown_outcome`, `snapshots_only_move_forward_and_keep_every_observation`, `an_attempt_that_is_not_unknown_takes_no_decision` (`core/tests/lifecycle_rules.rs`) | matches |
| 45 | Applied-placement evidence, basket child indexes, and operation-specific modify and cancel evidence; anything incomplete stays blocked. | `LifecycleLedger` (`validate_evidence`, `canonical_decision`) (added) | `an_applied_placement_needs_a_matching_order_first_seen_after_the_call`, `not_applied_conflicts_with_any_matching_order_seen_since_the_call`, `basket_ids_are_bound_to_child_indexes_that_partition_every_child`, `a_cancel_is_proven_by_the_fresh_orders_status`, `a_modify_is_proven_by_its_requested_fields_and_a_mixed_state_stays_blocked`, `an_operation_without_recovery_evidence_stays_blocked` | deliberate difference (`lifecycle-evidence-exact`) |
| 46 | `PENDING_AUDIT`, the hash-chained audit receipt, `PENDING_ROUTER_CLEAR`, and a crash after adapter entry marked `OUTCOME_UNKNOWN`. | `LifecycleLedger::finalize_resolution`, `complete_resolution`, `recover_after_restart`; `WriteRouter::clear_lifecycle_fault`, `verify_lifecycle_fault_clear`, `complete_resolution` (added). The audit chain itself is the engine's: its receipt check is passed in. | `a_decision_is_audited_then_cleared_by_the_router_then_committed`, `finalising_checks_the_evidence_again`, `a_crash_after_adapter_entry_is_marked_outcome_unknown`, `an_unknown_outcome_is_recovered_only_through_an_audited_decision_and_this_routers_clear` | matches |

## Safety layers

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 47 | `check_order` runs L5, L4, L1, L2, L3 and stops at the first refusal. | `core::safety::check_order` | `check_order_vectors`, `layers_run_l5_l4_l1_l2_l3_and_stop_at_the_first_refusal` | matches |
| 48 | L5: a latched kill switch refuses every order, checked first. | `core::safety::kill::KillSwitch::validate` | `kill_switch_vectors`, `a_latched_kill_switch_refuses_every_order_first` | matches |
| 49 | L4: pause at 3 % and hard stop at 15 % of the frozen opening capital; no broker cancel or flatten; a strict reduction passes. | `core::safety::daily::check` | `daily_pnl_vectors`, `l4_pauses_at_3_percent_and_hard_stops_at_15_percent_of_the_opening_capital` | matches |
| 50 | L4 compares the loss with the limits as an exact ratio. | `core::safety::ratio` | `daily_pnl_vectors` (7 cases carry the Rust answer), `exact_at_the_limit` | deliberate difference (`safety-exact-ratio`) |
| 51 | L4 latches until a manual reset; a day's P&L that cannot be read refuses. | `daily::check`, `daily::reset` | `l4_latches_hold_until_a_manual_reset`, `l4_refuses_when_the_days_pnl_cannot_be_read` | matches |
| 52 | L1: a tradeable exchange (no index segment) and the market open for it. | `core::safety::order::check`, `session::admit_session` | `order_vectors`, `l1_refuses_an_index_segment_and_a_closed_market` | matches |
| 53 | L1: market and stop-market orders refused while entry is limit only. | `order::check` (`limit_orders_only`) | `order_vectors` | matches |
| 54 | L1: a symbol and a positive quantity within the exchange cap (NSE and BSE 50,000; NFO and BFO 5,000; CDS and BCD 10,000; NCDEX and NCO 5,000; MCX 1,000). | `order::check`, `safety::DEFAULT_QTY_LIMITS`. Differs: on the engine's routes only the NSE and BSE share caps apply, and only to AI; every other exchange is held to the limit in lots (`engine::live::quantity_refusal`) | `order_vectors`, `defaults_match_the_engine`, `l1_exchange_quantity_caps_are_the_documented_ones` | deliberate difference (`order-lots-limit`) |
| 55 | L1: the same cap on a second leg. | `order::check` | `order_vectors`, `l1_holds_a_second_leg_to_the_same_cap` | matches |
| 56 | L1: validity is `DAY`, `IOC`, `GTC`, `GTD` or `EOS`. | `order::ALLOWED_VALIDITIES` | `order_vectors`, `l1_takes_only_day_ioc_gtc_gtd_and_eos` | matches |
| 57 | L1: a LIMIT or SL price within 5 % of the last price. | `order::check`, `PriceGuard::BadSide`: only a buy above or a sell below its reference is refused, by more than 5 % or ₹2, whichever is larger; on the engine's routes the user can widen that or switch it off for their own orders. A LIMIT is measured from the last price and an SL from its trigger; an SL that strictly reduces a position is not guarded. The shadow still compares the Python's rule (`PriceGuard::EitherSide`). | `order_vectors`, `l1_guards_a_limit_only_on_the_side_that_fills_badly`, `l1_lets_a_cheap_contract_price_2_rupees_past_the_last_price`, `l1_measures_a_stop_from_its_trigger_and_never_holds_back_a_protective_one` | deliberate difference (`price-guard-bad-side`; `safety-exact-ratio`: a price exactly at the edge passes) |
| 58 | L2: at most five open positions and a 60 % margin-use guard; a strict reduction passes. | `core::safety::position::check`, `is_strict_reduction` | `position_vectors`, `l2_allows_five_open_positions_and_a_strict_reduction_past_them`, `l2_refuses_at_60_percent_margin_in_use`; on Live the positions that resting orders would open count too (added): `orders_waiting_to_open_positions_count_towards_the_limit` | matches |
| 59 | L3: net delta within ±500 and net vega within ±10,000; a strict reduction passes. | `core::safety::greeks::check` | `portfolio_vectors`, `l3_holds_net_delta_within_500_and_net_vega_within_10000` | matches |
| 60 | The MTM circuit breaker (₹50,000 by default) latches for the trading day and admits only emergency reductions. | `core::safety::mtm` (`breached`, `MtmLatches`) | `mtm_breach_and_selectors`, `mtm_sequences` (`safety_guards_vectors.rs`), `the_mtm_breaker_latches_at_a_50000_loss_and_admits_only_emergency_writes` | matches |
| 61 | An MTM latch also stops ordinary writes at the broker router. A person's own cancel, and an order of theirs proven to only close a position, still go, cut to what is open; not while the breaker's own closing order may be on its way (HTTP 409 `daily_loss_closing`). The Python refuses them. | `WriteRouter` write latches, `LiveWrite::reduces`, `flinttrade_host::brokers::orders` (added) | `an_mtm_latch_refuses_every_write_for_its_account_only`, `a_person_can_still_cancel_and_close_after_the_daily_loss_limit` | deliberate difference |
| 62 | The MTM breaker flattens through the gated emergency path. In the Python, `live_loss_watch` measures each Live account and trips it; `host::brokers::loss_watch` does so here, every 30 seconds, for the accounts FlintTrade sent a Live order to. | `brokers::emergency::trip_mtm_breaker`, `EmergencyDispatcher`, `MTM_EMERGENCY_POLICY`, `host::brokers::orders::LiveWriter::close_for_loss` (added): at the limit the account is latched, then its orders are cancelled and its positions flattened through `WriteRouter::execute_gated` with the intent source `emergency_reduction`, on that account alone; a journal, drain or dispatcher failure leaves the latch set and sends nothing. That the account is being closed is kept in the emergency journal, so an unfinished close goes on after a restart, and an earlier day's latch is let go on the next day. On Upstox the steps come from `brokers::upstox::flatten`. | `the_daily_loss_limit_cancels_and_closes_the_account_once`, `a_close_with_no_answer_holds_the_persons_own_until_it_is_finished` (`host/tests/brokers.rs`), `the_mtm_breaker_flattens_the_breached_account_through_the_emergency_path` (`brokers/tests/emergency.rs`), `the_kill_switch_waits_for_an_exit_the_loss_limit_sent` (`brokers/tests/upstox_close_all.rs`) | deliberate difference (`emergency-intents-in-memory`) |
| 63 | The intraday (MIS) block list is empty by default and no order route calls it. | `core::safety::intraday::IntradayBlockList` (not wired, as in the Python; the engine's routes use Upstox's daily list instead) | `intraday` (`safety_guards_vectors.rs`), `the_intraday_block_list_is_empty_by_default_and_refuses_only_mis` | matches |

## Overtrading guard

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 64 | Defaults: 3 losses pause for 300 seconds, a 60-second cooldown, 10 entries per symbol per IST date (0 is no limit), a hold warning after 6 hours that never refuses. | `core::safety::overtrading::OvertradingConfig` | `overtrading` (`safety_guards_vectors.rs`), `overtrading_defaults_are_the_documented_ones`, `overtrading_hold_warning_never_refuses` | matches |
| 65 | The pause is checked first, then the cooldown, then the daily count; a trade that does not lose ends the streak but not a running pause; the count starts again each IST date. | `OvertradingGuard::can_trade`, `record_trade_result` | `overtrading`, `overtrading_checks_the_pause_then_the_cooldown_then_the_daily_count`, `overtrading_counts_again_on_each_ist_date_and_zero_is_no_limit` | matches |
| 66 | Live: the guard runs after L5, L4, L1, L2 and L3 pass; an order another layer refuses is not counted; an allowed entry starts its cooldown and counts at once. | `safety::check_entry`, `OvertradingGuard::admit` (both added) | `overtrading_runs_after_the_five_layers_on_new_entries_only` | matches |
| 67 | One guard per account selector (`adapter:account`). | `core::safety::overtrading::OvertradingGuards`, `safety::check_account_entry` (added) | `overtrading_keeps_one_guard_per_account_selector` | deliberate difference (`overtrading-canonical-selector`: a selector that is not one canonical account has no guard and its entry is refused) |
| 68 | An entry the router refuses before the broker, or whose gate cannot be minted, is given back. | Not added: giving back loosens the guard, so an entry once allowed stays counted. | `practice_runs_the_same_guard_one_per_book_on_entries_only` (an entry the book refuses stays counted) | deliberate difference (`overtrading-no-give-back`) |
| 69 | Exits are never checked or counted; a flip through flat is an entry. | `check_entry` (`is_strict_reduction`) | `overtrading_runs_after_the_five_layers_on_new_entries_only` | matches |
| 70 | A refusal is 403 with `code` (`overtrading_paused`, `overtrading_cooldown`, `overtrading_daily_limit`) and `Order blocked by safety system [OVERTRADE]: <reason>`. | `OvertradingRefusal::code`; the HTTP answer and its words are the engine's. | `overtrading` (the reasons are worded as the Python did) | matches |
| 71 | A guard that fails refuses with `overtrading_unavailable` and sends nothing. | The Rust guard has no failure path, so an entry is never sent unchecked. | `overtrading_runs_after_the_five_layers_on_new_entries_only` | matches |
| 72 | Practice: the same guard after the decision model, one per Practice book; an entry the sandbox rejects is given back. | `PracticeBook::overtrading`, `admit_entry`, `place_entry`, `is_exit` (added); the decision model before it is the engine's. | `practice_runs_the_same_guard_one_per_book_on_entries_only`, `practice_exits_are_proved_by_the_book_and_a_flip_is_an_entry` | deliberate difference (`overtrading-no-give-back`: a refused entry stays counted; `practice-exit-proof`) |
| 73 | The loss streak is fed from every Practice fill that closes quantity, with its gross realised P&L. | `PracticeBook` feeds its guard from every fill that closes quantity (orders, resting fills, exits, square-off, settlement) with the fill's gross realised P&L (added). On Live, `core::safety::closed` works the streak out from the day's fills, once a broker's are read (added). | `practice_fills_that_close_quantity_feed_the_loss_streak` | matches |

## Kill switch

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 74 | `POST` and `DELETE /api/v1/safety/kill-switch` latch and reset Layer 5. | `engine::kill::activate`, `reset` (added): `POST` takes any signed-in session with its subject and token id (no PIN), where the Python needs a Live one, and either stops new orders or also closes everything (`action`); it refuses narrowing to one account and latches Layer 5 first. A close cancels and closes the Practice account at live prices and, from Live, then runs the emergency writes (207 and the latch held when none are bound or something is still open; what is left in Practice is closed as its prices come). The press is kept with the order limits too (`store::order_limits`), so it outlives a restart even when the journal could not take it. `DELETE` takes the PIN from a screen when no Live account was closed; otherwise it needs the PIN unlock and is refused while the last writes are incomplete unless the body confirms the reset with open exposure, then runs `KillSwitch::check_reset` with the runner's authority over every account. The latch is kept in the emergency journal the Python engine uses too (`store::emergency_journal`), so it outlives a restart: every Live write asks the journal first, and a reset ends its record before it unlatches. A close first waits for the Live write on its way (`engine::live_orders::Turns`), and a reset is refused until it is in. A journal that cannot be written never holds back an activation (`journal_recorded: false`); one that cannot be read refuses Live writes and the reset. Each change is a record in the hash-chained audit log (`engine::kill::KillAudit`, `store::audit_chain`), synced before the answer: an activation never waits on it, and a reset is refused, latched, until its record is written, where the Python resets and reports `audit_recorded: false`. Served by the host behind its switch, the emergency writes go to the Python engine's own kill switch with the same signed request, and a reset clears the Rust latch only once the Python reset held. | `the_kill_switch_post_latches_layer_5_first_and_delete_resets_it`, `every_kill_switch_change_is_audited_and_a_reset_waits_for_its_record`, `the_latch_outlives_a_restart_and_a_reset_ends_it`, `a_journal_that_cannot_be_read_refuses_live_writes_and_resets_but_no_press`, `an_owner_that_ended_the_shared_latch_itself_is_no_conflict_but_a_new_press_is` (`engine/tests/modes.rs`), `stop_refuses_new_practice_orders_and_leaves_what_is_open`, `close_empties_the_practice_account_and_says_live_was_not_closed`, `what_cannot_be_closed_yet_is_closed_later_and_a_stop_does_not_call_it_off`, `practice_turns_it_off_with_the_pin_from_a_screen`, `practice_cannot_turn_off_what_live_was_closed_with`, `a_press_while_live_is_turned_off_stays_in_the_journal`, `a_stop_on_top_of_a_latch_made_elsewhere_still_needs_live_to_turn_off` (`engine/tests/kill_switch.rs`), `the_kill_switch_latches_here_presses_flasks_and_is_audited` (`host/tests/engine.rs`) | deliberate difference (`kill-switch-reset-waits-for-audit`, `one-kill-switch`) |
| 75 | No Telegram trigger is carried into the Rust app. | Nothing in `crates` or `apps` speaks to Telegram. | none needed | matches |
| 76 | The desk's kill switch and MTM breaker (₹25,000 day loss on the Practice account's MTM, checked on each account read and before every order) make its gate refuse every new order; one that only closes an open Practice position goes, counting the lots already sent since the account was read. The breaker runs only while the engine keeps no order limits. | `desk-core::order_gate` (`press_kill_switch`, `check_breaker`, `MTM_LIMIT`, `order_gate`), `Ticket::against` | `the_kill_switch_turns_on_and_off`, `the_breaker_trips_at_the_day_loss_limit`, `a_halted_desk_refuses_every_trade`, `an_order_that_only_closes_still_goes_while_halted` (`desk-core/src/order_gate.rs`) | matches |
| 77 | The desk's switch is the engine's when the engine shares it: a press stops the desk at once. A stop is sent until the engine takes it; a close is sent once, and becomes a stop when it can't be sent or its answer is lost. On an engine's older routes it is the desk's own and does not latch Layer 5. | `desk-core::order_gate::follow_engine`, `Client::press_kill_switch`, `turn_off_kill_switch` | `the_switch_follows_the_engine_except_while_a_press_waits`, `a_close_that_could_not_be_sent_waits_as_a_stop`, `a_press_while_the_switch_is_turned_off_stays` (`desk-core/src/order_gate.rs`), `the_kill_switch_is_read_pressed_and_turned_off` (`desk-core/src/engine/tests.rs`) | matches |
| 78 | L4's thresholds do not activate the kill switch. | `check_order` only reads the switch. | `l4_pauses_at_3_percent_and_hard_stops_at_15_percent_of_the_opening_capital` | matches |
| 79 | While latched, only emergency reductions are admitted; a durable Layer 5 episode in the journal latches the switch; an unreadable journal refuses. | `KillSwitch::admit_write`; the engine's order routes read the journal through `engine::kill::KillState::admit` | `kill_switch_vectors`, `the_latch_outlives_a_restart_and_a_reset_ends_it`, `the_kill_switch_admits_only_emergency_reductions_while_latched` | matches |
| 80 | The kill switch applies to every order, AI orders included. | `check_order` and the router's write latches refuse whatever the actor. | `a_latched_kill_switch_refuses_every_order_first`, `a_latched_kill_switch_refuses_every_write_before_the_gate` | matches |
| 81 | A reset waits for running work, complete emergency writes, the journal and authorisation, in that order. | `KillSwitch::check_reset` | `kill_switch_vectors` | matches |
| 82 | Activation cancels open orders and requests position flattening. | `brokers::emergency::activate_kill_switch`, `EmergencyDispatcher`, `L5_EMERGENCY_POLICY` (added): the switch latches first, then every account's resting orders are cancelled and positions flattened through the router's emergency path; a lost answer is never sent again. On Upstox (`brokers::upstox::flatten`) sold positions are closed first, an exit over the freeze is split by Upstox and nothing is closed twice. The host closes the accounts at the brokers signed in to here itself (`host::engine::emergency::EveryAccount`) while the Python closes the rest; the press is complete only when every account FlintTrade holds was read back closed. | `the_kill_switch_closes_an_account_signed_in_only_here` (`host/tests/brokers.rs`), `a_press_is_complete_only_when_every_account_was_closed_by_one_of_them`, `kill_switch_activation_cancels_open_orders_and_requests_flattening`, `the_kill_switch_latches_even_when_its_dispatch_cannot_run`, `a_broker_without_an_authoritative_read_back_fails_closed`, `a_lost_emergency_answer_is_never_replayed`, `an_emergency_write_still_needs_the_account_acl`, `it_cancels_what_rests_then_buys_back_shorts_then_sells_longs` | deliberate difference (`emergency-intents-in-memory`) |

## AI orders

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 83 | AI is off by default. | `engine::ai_permission`: an AI sends no Live order without a permission given on the desk with the PIN, for one AI, one account and an end date; none is given by default. Practice needs none. | `it_is_given_only_from_a_screen_with_the_pin`, `an_ai_trades_live_only_where_it_was_allowed` (`engine/tests/ai_permission.rs`) | matches |
| 84 | Every AI order runs the AI policy, the five layers and the gate, then the router; no step is skipped. | `engine::orders::by_ai`: the permission, then the same admission as a person's order with AI's limits (`OrderLimits::for_trader`), then the permission again and the sender, which signs the gate and calls the router. | `an_ai_trades_live_only_where_it_was_allowed`, `an_ai_changes_an_order_only_as_it_could_place_it`, `a_stop_while_the_model_is_asked_holds_the_order` (`engine/tests/ai_permission.rs`) | matches |
| 85 | AI's own daily loss limit is half the account's cap and can only be lowered; an unreadable P&L refuses. | AI stops at the account's own first loss step, and at the starting 3% when the user has switched theirs off (`OrderLimits::for_trader`, `State::keep_check`). An unreadable P&L refuses. | `with_the_loss_steps_off_a_losing_day_stops_ai_and_closes_nothing`, `ai_reaching_its_own_loss_step_stops_and_closes_nothing_of_the_users` (`engine/tests/order_limits.rs`) | deliberate difference (`ai-order-limits`) |
| 86 | One lot per AI order by default, in whole lots, never above the account's per-order limit. | `core::orders::lots`, `engine::live::quantity_refusal`: one lot unless the user raises it, whole lots, never above the user's own limit or the freeze. | `an_order_from_automation_is_held_to_one_lot` (`engine/tests/lots.rs`), `an_ai_cannot_reprice_an_order_over_its_own_lots` (`engine/tests/ai_permission.rs`) | matches |
| 87 | At most 5 new AI orders per symbol per day, on listed instruments only (none by default), MIS only. | The account's own count of entries in one contract, 10 a day, which holds AI also when the user has switched it off. No list of instruments and any product: the permission names the account instead. | `ai_keeps_the_starting_value_of_a_limit_the_user_switched_off` (`core/src/safety/limits.rs`) | deliberate difference (`ai-order-limits`) |
| 88 | Every Live AI order is a LIMIT in the band; MARKET is refused. | `brokers::live::check` refuses MARKET and SL-M on Live for every actor. | `live_market_orders_are_refused_before_anything_is_sent`, `market_orders_are_refused` (`brokers/src/live.rs`) | matches |
| 89 | The intent source is `ai:codex` or `ai:studio`, signed into the gate. | `engine::orders::ai_identity` signs the source of the AI that asked; the sender lets no other agent write (`core::ai_orders::is_bound`). | `an_ai_trades_live_only_where_it_was_allowed` | matches |

## Rust order path

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 90 | On Live, MARKET and SL-M are refused for every instrument and actor; a LIMIT needs a positive price and last price, an SL a positive price and trigger, and neither may be worse than that reference by more than 5 % or ₹2 (5 % alone at Delta Exchange, priced in dollars); nothing is converted. | `brokers::live::check`, `LiveBand::l1_default`. Still fixed here: the broker's order path has to take the user's own price guard when it is wired. | `default_is_l1s_band`, `a_limit_is_guarded_only_on_the_side_that_fills_badly`, `a_stop_is_guarded_from_its_trigger_and_an_exits_stop_is_not`, `a_change_that_names_no_side_is_held_to_both`, `no_price_or_reference_is_refused` (`brokers/src/live.rs`), `live_limits_need_a_last_price_and_the_band`, `a_live_modify_goes_as_a_banded_limit` | deliberate difference (`live-limit-band`) |
| 91 | The write router runs: broker lock, read-only session, gate, Practice refused, the Live LIMIT-with-band rule, order rules and budget, exit cap, algo tag, rate cap, then the write. | `WriteRouter::place`, `modify`, `cancel`. The exit cap finds the position by Upstox's key, as Upstox writes an option's name its own way (`upstox-exit-by-key`). | the router tests in `brokers/tests/router.rs`, `an_options_exit_finds_its_position_by_upstoxs_key` among them | deliberate difference (`upstox-exit-by-key`) |
| 92 | The shadow is observe-only and runs the Rust check on the same inputs as the Python's. | `core::safety::shadow::run` | `shadow_requests_answer_as_the_composite_vectors`, the four tests in `core/src/safety/shadow.rs` | matches |
| 93 | A context expires 10 seconds after it is minted and is signed with HMAC-SHA256. | `gate::DEFAULT_TTL_SECONDS`, `SafetyContext::verify` | `boundary_vectors`, `mint_vectors`, `contexts_the_engine_minted_verify_here` | matches |
| 94 | Payload values are signed as the engine writes them. | `gate::Value` takes no float. | `canonical_vectors` | deliberate difference (`gate-payload-values`) |
| 95 | Reconciliation, its schedule, the reduce-only decision with its exit holds, and broker-session expiry. | No copy of an account is kept to compare with. Each check of an order reads the account at the broker. `host::brokers::seen` keeps what an account last held and, after a start or a new sign-in, says what changed. An order with no clear answer holds back new ones on its account until a person settles it from a fresh read or the next day comes. The reduce-only decision is rows 38 and 39. `Accounts::session` gives no session past its end. | `a_start_says_what_changed_at_the_broker_since_the_last_look`, `what_ended_by_itself_is_not_called_a_change`, `a_person_settles_an_order_with_no_answer_and_new_orders_go_again`, `a_session_the_broker_ended_is_dropped` (`host/tests/brokers.rs`) | deliberate difference (`reconcile-at-the-broker`) |

## Rate limits

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 96 | 10 orders a second per broker per exchange; place, modify and cancel share one budget; the eleventh is refused. | `core::safety::rate::OrderRateLimiter`; `WriteRouter` (`throttle`) on all three writes | `order_rate` (`safety_guards_vectors.rs`), `orders_are_capped_at_10_a_second_per_broker_per_exchange`, `the_eleventh_write_in_a_second_is_refused`, `a_full_second_then_refused` | matches |
| 97 | A lower value applies; 0 or a value above 10 is used as 10. | `rate::cap_order_rate` | `the_cap_is_the_order_rate_row`, `the_order_cap_can_be_lowered_but_never_raised_or_switched_off` | matches |
| 98 | NFO and CDS count as NSE, BFO and BCD as BSE, MCX on its own; a write with no exchange spends from both NSE and BSE. | `rate::order_venue`, `OrderRateLimiter::admit` | `order_rate`, `the_venues_and_the_unknown_exchange_rule` | matches |
| 99 | The refusal is HTTP 429 `order_rule_blocked` with `Regulation · Not placed …` (or modified, cancelled). | `engine::practice::rate_refusal`, `engine::words::order_rate_result` (added): HTTP 429 `order_rule_blocked` with the `order-rate-threshold` row's words, the first words naming the action, and the row in `rule_results`. The Live router's guard code stays `order_rate_exceeded`. | `the_eleventh_practice_order_in_a_second_is_429_order_rule_blocked` (`engine/tests/limits.rs`), `rate_refusals_name_their_action` (`engine/src/words.rs`) | matches |
| 100 | Practice place, modify and cancel use the same cap against their own budget. | `engine::practice::PracticeDesk::spend_rate` (added): place, modify and cancel spend from Practice's own `OrderRateLimiter` under the `practice` key; a modify or cancel reads the exchange from the order it changes. | `the_eleventh_practice_order_in_a_second_is_429_order_rule_blocked`, `practice_spends_its_own_budget_not_a_live_brokers` (`engine/tests/limits.rs`) | matches |
| 101 | Smart orders: 2 a second per signed-in user, 20 a second per process. | `engine::limits::RouteLimiter`, `SMART_ORDERS` (added) on the smart-route start and named option strategies, keyed by the verified subject of a full session (others share one bucket per peer). Stricter: the limiter always exists, where the engine let requests through with none configured. | `smart_orders_are_held_to_two_a_second_per_user_and_twenty_for_the_process` (`engine/tests/limits.rs`), `smart_orders_allow_two_a_second_per_user`, `smart_orders_allow_twenty_a_second_for_the_process` (`engine/src/limits.rs`) | matches |

## Sessions and credentials

| # | Rule | Rust | Test | Status |
|---|---|---|---|---|
| 102 | A broker token and the gate secret are never printed. | `brokers::AccessToken` (redacted `Debug`, no `Display`), `gate::GateSecret` | `debug_never_shows_the_token` (`brokers/src/secret.rs`), `the_secret_never_prints` (`core/src/safety/gate/tests.rs`) | matches |

Not rules of the Rust order path, so not counted: the Live unlock criteria
(a process step: one expiry week of shadowed Practice orders), the audit
log's events and directories (Rust writes only the kill switch's records to
the chain yet; the others move with their routes), the data request limits, and the market metadata
note.
