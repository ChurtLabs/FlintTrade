# API

The engine, `flinttrade-host`, answers HTTP on your own computer. The desk uses
these routes, and so can your own programs. They can change until the first
release.

- Address: `http://127.0.0.1:5100`. Nothing else can reach it, unless you turn on
  [remote access](REMOTE.md).
- Nobody has used the broker routes with a real account yet, and Live orders are
  locked. A Live order is refused with HTTP 403 whatever you send.
- An answer is `{"status": "success", "data": …}` or
  `{"status": "error", "message": "…", "code": "…"}`. Show the `message`; decide on
  the `code`. Some older routes say `ok` for `success`.
- Amounts are text with exact decimals. Times are in India's time (`+05:30`).
- An unknown route is HTTP 404 or 503.

## Contents

[Sign in](#sign-in) · [Orders](#orders) · [Safety](#safety) · [Practice](#practice) ·
[Brokers and accounts](#brokers-and-accounts) · [Prices](#prices) ·
[Journal and charges](#journal-and-charges) · [Strategies](#strategies) ·
[Automation](#automation) · [AI](#ai) · [This computer](#this-computer)

## Sign in

```bash
curl http://127.0.0.1:5100/v1/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username": "…", "password": "…", "totp": "…"}'
```

The answer has a token. Send it on every request as `Authorization: Bearer <token>`.

| Route | Limit | Purpose |
|---|---|---|
| `GET /v1/auth/status` | 30 a minute | Whether an account exists and whether you are signed in |
| `POST /v1/auth/login` | 5 a minute | Sign in with the name, the password and, when it is on, the authenticator code |
| `POST /v1/auth/pin` | 10 a minute | Unlock with the PIN |
| `POST /v1/auth/mode` | 10 a minute | `{"mode": "practice"}` |
| `POST /v1/auth/live` | 10 a minute | Ask for Live. Refused while Live is locked |
| `POST /v1/auth/logout` | 10 a minute | End this session |
| `POST /v1/auth/password`, `pin/set`, `totp/enable` | 5 a minute | Change the password, the PIN or the authenticator |
| `POST /v1/auth/setup` and the routes under it | 3 a minute and up | The first set-up. From this computer only |

Too many tries is HTTP 429. Several wrong passwords lock the account for a while.

A token ends at the next 08:00. One made in the hour before lasts until 08:00 the
day after. It says its `mode`, and every order route reads the mode from there. If you
also send `X-FlintTrade-Mode`, it must say the same, or the answer is HTTP 403.

**API key.** Start the engine with `FLINTTRADE_API_KEY` set and send the key as
`X-API-Key`. It can read, and trade in Practice. It can't trade Live, change a
limit, turn off the kill switch or reach the routes that need a signed-in screen.

## Orders

Every order passes [the same checks](ORDER_SAFETY.md), from the desk, a strategy, an
AI or your program.

```bash
curl http://127.0.0.1:5100/api/v1/orders/place \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"symbol": "RELIANCE", "exchange": "NSE", "action": "BUY", "quantity": 1,
       "product": "MIS", "order_type": "MARKET"}'
```

| Field | Notes |
|---|---|
| `symbol`, `exchange` | See [Symbols](SYMBOLS.md) |
| `action` | `BUY` or `SELL` |
| `quantity` | In units: a whole number of lots. Crypto futures are in contracts |
| `product` | `MIS`, `NRML`, `CNC` or `MTF` |
| `order_type` | `MARKET`, `LIMIT`, `SL` or `SL-M` |
| `price` | For `LIMIT` and `SL` |
| `trigger_price` | For `SL` and `SL-M` |
| `leverage` | Crypto futures in Practice only. `1` when left out |

In Practice a market order fills at the live price and is refused without one.
Limit and stop orders wait for a live price that reaches them. The answer has
`status` (`COMPLETE` or `PENDING`), the `order_id` and a `message`.

| Route | What it does |
|---|---|
| `POST /api/v1/orders/place` | One order. A person's Practice order can come in parts that count as one entry: the first carries `parts_total`, the units of the whole order, and each later one `part_of`, the first one's `order_id`. |
| `POST /api/v1/orders/modify`, `cancel` | Change or cancel the waiting order named by `order_id`. |
| `POST /api/v1/orders/cancel-all` | Cancel every waiting order. |
| `POST /api/v1/orders/pair` | Practice only: a share for delivery and its own future carried forward placed as one, both or neither. Body `{"legs": [...]}` with exactly two `MARKET` orders of as many units, one bought and one sold, each written as for `orders/place`. Both are admitted before either is placed, and they count as one entry. Success is `{"status": "success", "orders": [...]}` with each order's own answer. A refusal places nothing and carries `leg`, `0` or `1`, when one of the two is the reason. A Live session is HTTP 403 `pair_practice_only`; any other body is HTTP 400 `pair_invalid`. |
| `POST /api/v1/orders/roll-expiries` | Practice only. The later expiries of the contract `{"exchange": "NFO", "symbol": "NIFTY29DEC26FUT"}` with the same strike and kind, from the day's contract file: `data.expiries`, the soonest first, each with `expiry` (`2027-01-26`) and `symbol`. Empty when none is listed. |
| `POST /api/v1/orders/roll` | Practice only. Moves an open carried-forward (`NRML`) future or option to a later expiry: `{"exchange": "NFO", "symbol": "NIFTY29DEC26FUT", "to": "NIFTY26JAN27FUT", "quantity": 75}`, or all of it without `quantity`. Closes the one and opens the other on the same side, both at `MARKET`, both or neither, and they count as one entry. Success is `{"status": "success", "orders": [...]}`, the closing order's answer first. A refusal places nothing and carries `leg`, `0` for the closing or `1` for the opening order, when one of the two is the reason. HTTP 400 `roll_invalid`, `roll_expiry_unknown` or `roll_quantity`; HTTP 404 `roll_no_position`; a Live session is HTTP 403 `roll_practice_only`. |
| `POST /api/v1/orders/bracket` | An entry with a stop, a target or both. In Practice see [where a position closes by itself](#where-a-position-closes-by-itself-apiv1position-exits). In Live each broker differs: a broker that holds them with the entry takes both, and a trailing stop. |
| `POST /api/v1/orders/brackets` | Live. An account's brackets that are not done, and how many units are unprotected. |
| `POST /api/v1/positions/exit-all` | Close everything. The body must have `"confirm": true`. Live refuses with HTTP 409 or 503 when it can't prove that each order only closes. |
| `POST /api/v1/orders/unclear`, `settle` | Live, for a person only. The orders with no clear answer from the broker, each with those at the broker it may be, and then which one it was, or none. |
| `POST /api/v1/orders/kept-exit` | Live, PIN-unlocked, for a person only. Leaves a stop (`stoploss`), a target (`target`) or both with the broker for days, for a position that is open: `symbol`, `exchange`, `action` (the side that closes it), `product`, `quantity`, `broker`, `account_id`. It is cut to what is open and not yet waiting to be closed; the answer gives `order_id`, `quantity`, `stoploss`, `stoploss_limit` and `target` as the broker keeps them. Zerodha, Dhan and TradeSmart take both; Upstox takes one (`kept_pair_unsupported`); other brokers answer HTTP 501 `kept_unsupported`. An intraday product is `kept_intraday`. |
| `POST /api/v1/orders/kept-exits` | Live, PIN-unlocked, for a person only. What the broker keeps for `broker` and `account_id`: `can` (what it takes), `kept` (each with `placed_here`), `waiting` (those with no clear answer, or still to be placed again) and `positions`, each with `stop_at_broker`, `stop_for_the_day`, `not_known` and `without_stop` in units. HTTP 503 `kept_exits_unavailable` when it cannot be read whole. |
| `POST /api/v1/orders/kept-exit-cancel` | Live, PIN-unlocked, for a person only. Cancels the one named by `order_id`. |
| `POST /api/v1/orders/loss-exit` | Live, PIN-unlocked, for a person only. The broker's own daily loss exit for `broker` and `account_id`, which closes positions when the computer has stopped. With `on: true` FlintTrade keeps it set each day, a quarter beyond its own daily loss limit; `on: false` ends it; without `on` nothing changes. Answers `asked_for`, `read` (whether the broker said what it has), `at_broker` (null, or `loss`, `profit` and `set_here`) and `waiting_for`: null, or why it is not on: `limit_off`, `limit_unknown`, `loss_beyond`, `set_elsewhere` (one set in the broker's app, which is left alone), `not_read`, `not_confirmed` or `not_saved`. It is set within 30 seconds, while a market is open, on an account FlintTrade has sent a Live order to. Only Dhan has one; others answer HTTP 501 `loss_exit_unsupported`. HTTP 503 `loss_exit_not_ended` when the broker did not confirm that it is off. |
| `POST /api/v1/orders/<broker>/place`, `modify`, `cancel` | Live only, at one broker. |

Common refusals:

| Code | HTTP | Meaning |
|---|---|---|
| `quantity_admission` | 400 | Not a whole number of lots, or over the exchange's limit for one order |
| `decision_model_denied` | 403 | The decision model said no to an AI's order |
| `decision_model_clamp` | 409 | It allows less. Nothing was sent |
| `decision_model_unverified` | 409 | It gave no proof with its answer |
| `exit_pending` | 409 | An order that closes this position is waiting already |
| `exit_orders_unreadable` | 409 | The broker's waiting orders can't be read, so another exit is not safe |
| `crypto_leverage`, `crypto_product`, `leverage_unsupported` | 400 | The leverage or the product doesn't fit the contract |
| `practice_exit_no_live_price` | 400 | A market exit with no live price. Use a limit |

A limit's refusal starts `Order blocked by safety system` and names the limit.

## Safety

| Route | Purpose |
|---|---|
| `safety/kill-switch` (**GET**) | The kill switch, one for Practice and Live: `is_active`, `readable`, `closing`, `reason`, `pressed_ms`, what `practice` still holds, whether the Live accounts closed with it are flat (`live_closed`: null when Live had no part) and what turning it off needs (`reset_needs`: `pin`, `live` or null). |
| `safety/kill-switch` (**POST**) | Turn it on. Body `{ "reason": "…" }`. Cancels open orders and requests supported flatten. Any signed-in session may send it, and `"action": "stop"` only refuses new orders while `"close"` (the default) also closes everything: Live and Practice from a Live session, Practice alone from a Practice one. `207` says something is still open. |
| `safety/kill-switch` (**DELETE**) | Turn it off, once everything it was closing is closed. A switch that closed no Live account is turned off with `{ "pin": "…" }` from a signed-in screen, or with none when no PIN is set (`403 reset_screen_only`, `401 pin_wrong`); one that did needs the unlocked Live mode (`reset_needs_live`). An API key is always refused (`reset_screen_only`). |
| `safety/limits` (**GET**) | The order limits in force, what each may be, and the Practice account's day against the two loss steps: `limits`, `changed_ms`, `ranges`, `practice_day`, and `paused_accounts`, the Live accounts that take no new order. `503 order_limits_unavailable` when they cannot be read. |
| `safety/limits` (**PUT**) | Change the limits named in `{ "pin": "…", "limits": { "lots_per_order": 4 } }`; answers as the GET does. Only from a signed-in screen (`403 limits_screen_only` for an API key or in-process caller) and only with the PIN: `401 pin_wrong`, `409 pin_not_set`, `429 pin_tries`, `503 pin_unavailable`. `400` names a limit that is unknown or outside its range. |
| `safety/account-pauses` (**PUT**) | Pause new Live orders on one account, `{ "account": "upstox:…", "paused": true }`, or let them in again with `"paused": false` and the `pin`. Answers as `safety/limits` does, with its refusals. Only from a signed-in screen. `400 account_pause_invalid` when the account or the choice is missing. Exits and cancels still go. |
| `safety/ai-permission` (**GET**) | AI's Live permission: `permission` (the `ai`, `codex` or `studio`, the `broker` and `account_id`, the last day `until`, `given_ms` and whether it is `in_force`; null when no AI has one), the `history` of the newest 50 changes (`event` `given`, `stopped` or `kill_switch`, the `ai`, `broker`, `account_id`, `until`, `at_ms` and `by`; `at_ms` null and `by` empty for a kill switch pressed in another program; `history` null when it can't be read), the engine's day `today` and the `latest` last day one may be given for. |
| `safety/ai-permission` (**PUT**) | Let one AI trade Live on one account: `{ "pin": "…", "ai": "codex", "broker": "upstox", "account_id": "…", "until": "2026-12-31" }`, in place of any other. Answers as the GET does. Only from a signed-in screen (`403 ai_permission_screen_only`) and only with the PIN, whose refusals are those of `safety/limits`. `400 ai_permission_invalid` names what is wrong; `409 kill_switch_active` while the switch is on. |
| `safety/ai-permission` (**DELETE**) | End it at once. Any signed-in session may, with no PIN. |

All are under `/api/v1/`.

### One stop for a group (`/api/v1/group-stops`)

Practice only: a Live session is refused with `403
group_stop_practice_only`, and an API key or an agent with `403 person_only`,
except to read. `503 group_stops_unavailable` when they can't be read or saved.

| Endpoint | Purpose |
|---|---|
| `group-stops` (**GET**) | `groups`, the first set first. Each has its `id`, `name`, `loss` and `profit` (rupees; null when not set), `pnl` (made together, before charges; null while a leg has no price of today or its market is shut), `set_ms`, and its `state`: `watching`, `waiting_for_prices`, `closing`, `not_closed` (still trying after a minute), `closed`, or `ended` (its positions were closed another way). `reason` (`loss` or `profit`), `reached_pnl` and `reached_ms` say when the stop was reached, `finished_ms` when nothing was left. `legs`: `exchange`, `symbol`, `product`, `quantity` (below 0 when sold, 0 once closed), `average`, `price` and `needs_price` (no price young enough to close at). A finished group is forgotten the next day. |
| `group-stops` (**POST**) | Set one on 1 to 20 open positions: `{ "name": "…", "legs": [{ "exchange": "NFO", "symbol": "…", "product": "NRML" }], "loss": "2500", "profit": "4000" }`, with a loss, a profit or both. `201` with the group. `400 group_stop_empty`, `group_stop_amount` or `group_stop_legs`; `409 group_stop_not_held`, `group_stop_in_another` or `group_stop_reached` (it would close at once). |
| `group-stops/{id}` (**PUT**) | Set both amounts again: `{ "loss": "2000", "profit": null }`. `409 group_stop_over` once it is closing. |
| `group-stops/{id}` (**DELETE**) | Take it off, also while it closes; what is still open stays open. `404 group_stop_not_found`. |

### Where a position closes by itself (`/api/v1/position-exits`)

Practice only: a Live session is refused with `403
position_exit_practice_only`, and an API key or an agent with `403 person_only`,
except to read. `503 position_exits_unavailable` when they can't be read or
saved.

| Endpoint | Purpose |
|---|---|
| `position-exits` (**GET**) | `exits`, the first set first. Each has its `id`, `exchange`, `symbol`, `product`, `bought`, `quantity` (units it closes; null for the whole position), `open` (units open now, below 0 when sold), `average`, `price`, `needs_price` (no price young enough to close at), `stop`, `target`, `at_ms` (null when not set), `set_ms`, and its `state`: `waiting_for_entry`, `watching`, `waiting_for_prices`, `closing`, `not_closed` (still trying after a minute), `closed`, or `ended` (the position was closed another way). One sent with an order also has `entry`, the order's id until it fills, and `stop_gap` and `target_gap`. `reason` (`stop`, `target` or `time`), `reached_price` and `reached_ms` say what was reached, `finished_ms` when it was over. A finished exit is forgotten the next day. |
| `position-exits` (**POST**) | Set one on an open position: `{ "exchange": "NFO", "symbol": "…", "product": "NRML", "quantity": 75, "stop": "95", "target": "140", "time": "15:10" }`, with a stop, a target, a time or several. Without `quantity` it is the whole position, which has one such exit; a part has up to 20. `time` is the next moment the clock says so while the contract's market is open, and for an intraday position later today, before its square-off. `201` with the exit. `400 position_exit_empty`, `position_exit_price`, `position_exit_order`, `position_exit_time` or `position_exit_quantity`; `409 position_exit_not_held`, `position_exit_exists`, `position_exit_many` or `position_exit_reached` (it would close at once). |
| `position-exits/{id}` (**PUT**) | Set all three again: `{ "stop": "98", "target": null, "time": null }`. `409 position_exit_over` once it is closing, `position_exit_waiting` while its order has not filled. |
| `position-exits/{id}` (**DELETE**) | Take it off, also while it closes; what is still open stays open. `404 position_exit_not_found`. |

`POST /api/v1/orders/bracket` sets one with its entry: `{ "entry": { … }, "stoploss": "95", "target": "140" }`. In place of a
price, `stop_gap` and `target_gap` say how far from the entry's own fill each
is. The engine watches both once the entry has filled. The answer is that of
`orders/place` with `exit`, as listed above; `exit` is null for an order that
closes a position, which is placed without them. `400 exit_wrong_side` or
`exit_twice`, `422 trailing_unsupported`.

## Practice

| Route | Purpose |
|---|---|
| `GET /v1/sandbox/<read>` | `config`, `capital`, `funds`, `status`, `positions`, `orders`, `trades`, `pnl` or `pnl/history`. |
| `POST /v1/sandbox/config` | `{"starting_capital": "500000"}`. Moves the account's money by the difference and leaves the rest alone. |
| `POST /v1/sandbox/reset` | `{"confirm": true}`. Clears every order, fill, position and day. What your strategies did stays in their own record. |

The last two are for a person in Practice, never for an API key or an AI.

## Brokers and accounts

Under `/api/v1/`. All need a full session. Keys go in and never come out.

| Route | Purpose |
|---|---|
| `native/brokers` (**GET**) | The brokers, the ways to sign in to each with the fields they need, the redirect URL, and `tried_with_real_money`: false until people who use the broker confirm its orders. |
| `native/accounts` (**GET**), `accounts/status` (**GET**) | The saved accounts, and how each stands. `exits_with_entry` says whether the broker takes an order with its stop and target in one. `503 account_setup_vault_closed` until set-up has made the vault. |
| `native/accounts` (**POST**) | Connect one: `{adapter_id, account_id, label?, credentials}`, with an `Idempotency-Key` header holding a UUIDv4. The same key gives the same answer without asking the broker again. |
| `native/oauth/start` (**POST**) | Open the broker's own sign-in page, where it has one. Needs an operator session with `admin.accounts.write`. Body `{adapter_id, account_id, label?, api_key?, api_secret?}`; without the keys, the ones the vault keeps for the account are used. Returns `{auth_url, state, redirect_uri}`. The page is good for ten minutes and one use. |
| `native/oauth/callback` (**GET**) | Where the broker sends the person back. Finishes the sign-in that `state` belongs to and answers a small page that says how it went. |
| `native/accounts/<adapter>/<account>/login` (**POST**) | Sign in again. `credentials` may be left out while the saved ones last. `429 account_reconnect_cooldown` with `Retry-After` when it is too soon. |
| `native/accounts/<adapter>/<account>` (**DELETE**) | Remove the account and its keys. |
| `native/accounts/<adapter>/<account>/<kind>` (**GET**) | `funds`, `positions`, `holdings`, `orders` or `trades`. A position also has `contract`, FlintTrade's own symbol for it. |
| `native/accounts/changes` (**GET**) | What changed at the broker while FlintTrade was not looking. Same session and scope as the account list. Answers `{"status": "success", "data": {"accounts": [{adapter_id, account_id, state, since, checked_at, changes}]}}`, one for each account signed in to in Rust. `state` is `waiting` (not read whole yet), `first_look` (nothing was kept of it), `unreadable` (what was kept does not read) or `compared`; only then is `since` the time of the last look and each of `changes` a `{symbol, exchange, product, was, now}` in signed units, as text. Nothing is asked of the broker by this route. |
| `native/accounts/<adapter>/<account>/basket-margin` (**POST**) | What the broker would block for several orders placed together, with the hedge counted. Same session and scope as the account list. Body `{"orders": [...]}`, each written as for `orders/place`; `quantity` is in units. Nothing is placed, and what the account holds already is not counted. `data` is `{together, apart}` as exact text: `together` is what is blocked for all of them, `apart` the same before the hedge is taken off, or `null` where the broker does not say (Dhan, Groww). At most 20 orders at Upstox and Zerodha, 10 at Dhan, and 20 at Groww, futures and options only. `400 basket_invalid`; `409 basket_margin_unavailable` with a `reason`: `unsupported` (the broker works out one order at a time), `too_many_orders`, `contract_unknown`, `quantity_unit_unproven` (commodities and currency), `sign_in_needed` or what went wrong at the broker. |
| `native/accounts/<adapter>/<account>/funded-shares` (**GET**) | The shares the broker lends money to buy (product `MTF`). Same session and scope as the account list. `data` is `{as_of, shares: [{exchange, symbol}]}`; `as_of` is the day of the broker's list, which need not be today. Upstox only: `409 funded_shares_unavailable` with the `reason` `unsupported` at another broker, where an order for a share it does not fund comes back refused, and `not_read` until the list is in. What an order would take of the person's own money is `basket-margin`'s answer for it with the product `MTF`. |
| `native/accounts/<adapter>/<account>/mtf-loans` (**GET**) | An estimate of what the broker has lent on margin-funded shares (product `MTF`) and what a day of it costs, as no broker says either. Same session and scope as the account list. `data` is `{estimate: true, value, own, loan, interest_a_day, rate, positions}`, money as exact text. Each position has `{exchange, symbol, instrument, quantity, average_price, value, own, loan, reason}`: `value` is what was paid, `own` what the broker's margin calculator asks today for buying the same shares at that price, and `loan` the rest. What was asked on the day they were bought may have differed. A figure that cannot be worked out is `null`, never zero, with a `reason` (`price_not_given`, `unsupported`, or what went wrong at the broker), and the account's own figures are then `null` too. `rate` is `{source, read_on}`, the broker's page the interest is from. It is `null` at Kotak Neo, whose rate depends on the plan, and so is `interest_a_day`; where a page leaves open how it counts, the higher cost is used. What has been charged so far is not known, as no broker says when the shares were bought. Groww's API does not show margin-funded shares. `409 mtf_loans_unavailable` with a `reason` when the positions cannot be read. |
| `native/accounts/<adapter>/<account>/approval` (**GET**) | Which shares held the depository lets the broker sell. Same session and scope as the account list. `data` is `{needed, way, pin, shares}`: `needed` is `false` with a DDPI or power of attorney and `null` when the broker does not say; `way` is `page` (Dhan, Zerodha) or `brokers_app` (the broker's API has no way, so the person approves in its own app); `pin` says whether `approval/pin` works; `shares` is `null` or `{rows: [{isin, held, approved}], unread}`. `409 account_approval_unavailable` with a `reason` when it cannot be read. |
| `native/accounts/<adapter>/<account>/approval/pin` (**POST**) | Has the depository (CDSL) send the person their TPIN. Dhan only. Needs an operator session with `admin.accounts.write`, as the next does. FlintTrade never sees the TPIN. |
| `native/accounts/<adapter>/<account>/approval/page` (**POST**) | Body `{"shares": [{"isin", "quantity"}]}`, at most 100. Answers `{"url"}`, the page to open in the person's browser: the broker's own, or `native/accounts/approval/<key>` on this host, which shows the depository's form for five minutes in an origin of its own (a `sandbox` policy). Dhan's form takes no quantity. Nothing is sold. |
| `broker/mcp` (**GET**) | How to set up the brokers' own MCP servers. FlintTrade passes no MCP calls on. |

## Prices

Under `/api/v1/`. Instruments have FlintTrade's ids: `NFO:35000`, `NSE_INDEX:Nifty 50`,
`NSE:INE002A01018`. All need a full session, and `prices/stream` also a signed-in
account, whose access token stays in the engine's memory.

| Route | Purpose |
|---|---|
| `prices/stream?account=<adapter>/<account>&instruments=<ids>&detail=<last\|greeks\|depth>[&greeks=<ids>][&depth=<ids>]` | Server-sent events (`text/event-stream`, `Cache-Control: no-store`). `instruments` is a comma-separated list of 1 to 500 ids, percent-encoded; `detail` defaults to `last` (`greeks` adds volume, open interest, IV, the Greeks and the best level; `depth` the levels the broker gives: twenty from Dhan for up to 50 NSE instruments, five otherwise). The optional `greeks` and `depth` lists raise the instruments they name, each one of `instruments`, to that detail, so one stream can hold some instruments at `last`, others at `greeks` and others at `depth` (an instrument named in both is held at `depth`; a list never lowers `detail`); the count stays that of `instruments`. The desk sends `detail=last` with the option chain's strikes in `greeks` and the depth widgets' instruments in `depth`. Each event is `event: <type>` and one `data:` line of JSON tagged by `type`: `{"type": "quote", "instrument": "NFO:35000", "detail": "depth", "snapshot": false, "last_price": "245.35", "last_quantity": 50, "last_traded_at": "2026-12-18T10:30:12.345+05:30", "previous_close": "230.00", "volume": 1234500, "open_interest": 3456750, "greeks": {"iv" (a fraction, 0.134 for 13.4 %), "delta", "gamma", "theta", "vega"}, "depth": [{"bid_price", "bid_quantity", "ask_price", "ask_quantity"}]}` (fields the detail does not carry are absent; `snapshot` is true for the last values held when the stream opens and the broker's own snapshot); `{"type": "status", "state": "connecting" \| "connected" \| "reconnecting" \| "stopped", "reason": "sign_in_needed" \| "market_closed" \| "unavailable" \| "session_ended", "attempt", "next_open"}`, sent first and whenever it changes; `{"type": "market", "exchange": "NFO", "phase": "open"}`. A `: keep-alive` comment every 15 seconds. Every desk stream on one account shares one broker connection, which holds the union of what they want (each instrument at the most detail asked) and drops what no stream wants; with no stream left it closes. Outside the session hours of every wanted instrument's venue it closes and says `stopped`, `market_closed` with `next_open`, keeping the last values for new streams, and opens at the next open: it never reconnects overnight. When the broker refuses the token it says `stopped`, `sign_in_needed` and does not retry until a newer sign-in reaches it. When the broker cannot be reached it says `stopped`, `unavailable` and tries again 30 seconds later. The session is checked again every five minutes; once Flask refuses it the stream says `stopped`, `session_ended` and ends. `400 price_stream_invalid` for a missing or unreadable account, instrument or detail, an empty or unreadable `greeks` or `depth` list or one naming an instrument not in `instruments`, or an exchange the account's broker does not serve; `409 price_stream_over_limit` when one connection could not hold the instruments beside the others' (Upstox's limits: `ltpc` 5000, `option_greeks` 3000, `full` 2000 alone; 2000, 2000 and 1500 mixed; Zerodha's 3000; TradeSmart's 1000; Dhan's 5000; Kotak Neo's 3000; INDmoney's 1500; Groww's 1000 topics, three for an instrument above `last`; Delta's 1000, 100 of them with depth). Only Upstox and Delta Exchange send Greeks; for the others the engine works them out. |
| `prices/instruments?underlying=RELIANCE` | An index's (`NIFTY`, the default, `BANKNIFTY`, `SENSEX`) or a share's own instrument, nearest future and nearest option expiry on or after today (IST), by FlintTrade's ids: `{"status": "ok", "data": {"underlying", "index": {"instrument"}, "future": {"instrument", "expiry", "lot_size", "price_step"}, "later_futures": [{"instrument", "expiry", "lot_size", "price_step"}], "options": {"expiry", "lot_size", "expiries", "contracts": [{"strike", "kind", "instrument", "price_step"}]}}}`, `Cache-Control: no-store`. `index` is the share itself for a share; a strike may carry paise (`"262.5"`); a lot size the exchange's list does not give is 0. `price_step` is the step its prices move in, in rupees (`"0.05"`), left out when the list does not give it. Read from the day's contract files (NSE, then BSE), so no broker account is needed and an `account` is ignored. A commodity FlintTrade knows the size of (`CRUDEOIL`, `GOLD`) reads from MCX's file: `future` is the nearest one that can still be held, `index` the future its options turn into, lot sizes are in the units the price is for, and one with no options has an empty `contracts`. `later_futures` is every future that ends after `future`, nearest first, left out when there is none. `expiries` is every option expiry listed from today, nearest first; `&expiry=2026-12-29` gives that one's options in place of the nearest's. `400 price_instruments_invalid`, `404 no_contracts` for one with no futures and options, or none on that `expiry`, `503 price_instruments_unavailable` while no file from the last seven days is in. Until NSE's is, NIFTY comes from the user's broker as before: `account=<adapter>/<account>` is then required (`400 account_read_invalid`) and an answer whose keys do not read is `409 account_read_unavailable`. |
| `prices/shares?symbols=NSE:RELIANCE,BSE:INFY` or `prices/shares?find=<text>` | Shares, exchange-traded funds and listed trusts on NSE and BSE from the same files, with no broker account: `{"status": "ok", "data": {"shares": [{"exchange", "symbol", "company", "instrument": "NSE:INE002A01018", "price_step": "0.1", "band", "surveillance"}]}}`, `Cache-Control: no-store`. `price_step` is the step its prices move in on that exchange, in rupees, left out when not known. `band` is an NSE share's price band for today, `{"day": "2026-12-28", "percent": 20}`, `percent` null when it has none, as for a share with futures and options and many funds. `surveillance` is `{"day", "gsm", "long_term_asm", "short_term_asm", "esm", "insolvency", "delivery_only"}`, each measure its stage, or null when the share is not under it. `day` is the session NSE's list was made after. Either is null when no list says, and for BSE. `symbols` names 1 to 100, percent-encoded, and answers in that order without the ones not listed. `find` (at most 64 characters) looks in codes and company names, or takes a whole ISIN, and gives at most 20, the best match first and NSE before BSE. `400 price_shares_invalid`; `503 price_shares_unavailable` while the exchange's file is not in. |
| `prices/history?instrument=<id>&interval=<1m\|1d>&from=<day>&to=<day>` | Past candles from Upstox, both days included (IST): `{"status": "ok", "data": {"instrument", "adjusted_for": ["split", "bonus"], "candles": [["2026-12-24T09:15:00+05:30", "7.4", "7.5", "7.4", "7.43", "20", "0"]]}}`, oldest first, each with its open time, open, high, low, close, volume and open interest, `Cache-Control: no-store`. At most 31 days of one-minute candles (from January 2022) or 3,660 of daily ones (from January 2000). Only finished candles are given: today's minutes so far, and a day's own candle from the next day. `adjusted_for` says what a share's past prices were divided for by Upstox; it is empty for anything else. An index may be named by FlintTrade's own code (`NSE_INDEX:NIFTYIT`, `BSE_INDEX:SENSEX`), found in the day's contract file; `data.instrument` is then the broker's name (`NSE_INDEX:Nifty IT`). Never apply those terms from `prices/events` again. Rights and dividends are not taken out, a demerger only sometimes and not by a factor Upstox names, and a consolidation can leave the older days on the old scale. A Delta Exchange contract (`CRYPTO:BTCUSD`) is read from Delta's public candles each time and not kept: at most 7 days of one-minute candles, daily ones of UTC days (they open at 05:30 IST), prices in US dollars, volume in contracts and no open interest; `404 no_history` also when it has none on those days. Days already downloaded are read from the workspace, with no internet needed; a share's daily candles are read again once a day to find a split. Errors: `400 history_invalid`, `404 no_history` for an instrument Upstox or the day's contract files do not know, `409 history_sign_in_needed`, `429 history_busy`, `502 history_unavailable`. |
| `prices/history?contract=<name>&interval=<1m\|1d>&from=<day>&to=<day>` | The same for a future or option that expired before today, named by what it was: `NFO:NIFTY:2026-11-24:26000:CE`, `BFO:SENSEX:2026-11-26:FUT`. `data` has `contract` in place of `instrument`. Days after the expiry are left out. Candles kept while it traded are given as they are; the rest are downloaded with an Upstox account that is signed in, as Upstox gives them, for about six months, to users of its Plus plan alone. Errors as above, where `409 history_sign_in_needed` means that no Upstox account is signed in, and `409 history_plan_needed` that Upstox refused an account that is signed in, most likely because it has no Plus plan. |
| `prices/expired?underlying=<NFO:NIFTY>[&expiry=<day>]` | The days an index's or share's contracts expired on (`data.expiries`, oldest first), or with `expiry` the contracts of that day: `data.contracts`, each with the `contract` name that `prices/history` takes and its `lot_size`. NSE and BSE only. Errors as for `prices/history`. |
| `prices/delivery?symbol=<code>&from=<day>&to=<day>` | How much of an NSE share's trading was delivered, both days included, at most 31: `{"status": "ok", "data": {"symbol": "ITC", "days": [{"day": "2026-12-28", "series": "EQ", "traded": 100, "delivered": 62}], "missing": ["2026-12-29"]}}`, oldest first, `Cache-Control: no-store`. `delivered` is null when NSE gives no figure. `missing` names the days whose file is not made yet or could not be downloaded; a day in neither list had no trading in the share. A code NSE never had answers the same way, so take codes from `prices/shares`. The first ask for a day downloads its file, so a month can take many seconds. Errors: `400 delivery_invalid`, `500 delivery_not_kept`. |
| `prices/settlement?contract=<name>&from=<day>&to=<day>` | An NSE or BSE future's or option's settlement price by day, both days included, at most 31: `{"status": "ok", "data": {"contract": "NFO:NIFTY:2026-12-29:26000:CE", "days": [{"day": "2026-12-28", "price": "0.05", "lot": 65, "final_level": null, "underlying": "25390.65"}], "missing": []}}`, `Cache-Control: no-store`. A future is `NFO:NIFTY:2026-12-29:FUT`, and BSE's are `BFO:SENSEX:2026-12-31:85000:CE`; BSE's weekday holidays stay in `missing`, as BSE does not say why it has no file; expired contracts are found too. On a contract's last day `final_level` is the level it was finally settled at, and an option's `price` is what it was worth at that level. `lot` is how many units one lot was that day. `underlying` is the price of the index or share it is on, which is not always the final level. A month's first ask can take 40 seconds; days already in stay when an ask is given up. `missing` and downloads are as for `prices/delivery`. Errors: `400 settlement_invalid`, `404 no_settlement` for a contract that is neither NSE's (`NFO:`) nor BSE's (`BFO:`), `500 settlement_not_kept`. |
| `prices/events?symbol=<code>&from=<day>&to=<day>` | What NSE told of a company on these days, both included, at most 31: dividends, splits, bonuses and other corporate actions, board meetings, and the days it sent its results in. `{"status": "ok", "data": {"symbol": "BOSCHLTD", "events": [...], "replaced": [...], "missing": []}}`, `Cache-Control: no-store`, by the day each happens, which can be weeks after it was told; those with no day come last. Every event has `kind`, `day`, `purpose` (NSE's own words) and `told_first` and `told_last`, the first and last day NSE listed it, of the days downloaded so far. An `action` (`day` is the ex-day) adds `record_day`, `does` (`dividend`, `distribution`, `split`, `consolidation`, `bonus`, `rights`, `buy_back`, `capital_reduction`, `restructure`, `shareholders_meeting`), `pays`, the rupees paid for one share or unit, and `shares` (`{"before": "2", "after": "10"}`: 2 shares become 10). These two are null when the action has none **or its text could not be read**, so check `does`. A `meeting` adds `for_results` and `moved_from`. `results` says only that they were sent in, not the figures. A few companies' announcements do not name their results, so one can be missing, and those sent in after about 17:00 have the next session's day. `replaced` holds, apart, what NSE changed or took back: an action gone from its list by its day, such as a dividend whose amount was corrected, and a meeting that was moved. An action there with nothing in its place may still have happened: NSE dropped one demerger a day early. Never add these to the others. NSE lists a meeting once and an action daily until its ex-day, so ask for the last weeks to see what is coming. `missing` and downloads are as for `prices/delivery`. Errors: `400 events_invalid`, `500 events_not_kept`. |
| `prices/results?share=NSE:RELIANCE&every=<quarter\|year>&statement=<consolidated\|standalone>` | A company's result figures from Upstox, asked with an Upstox account that is signed in: `{"status": "ok", "data": {"exchange", "symbol", "company", "statement": "consolidated", "every": "quarter", "unit": "crore", "results": [{"ended": "2026-09", "revenue": "20350.25", "operating_profit": "6500.1", "net_profit": "-12.5"}]}}`, `Cache-Control: no-store`, the oldest first. `every` is `quarter` and `statement` is `consolidated` when left out. A figure Upstox does not give is null, never 0. `ended` is the month the period ended in. The figures are as they stand today and carry no day they were told, so never use them to test a past day; `prices/events` has the day results were sent in. Errors: `400 results_invalid`, `404 no_results` for a share with none, `409 results_sign_in_needed` while no Upstox account is signed in, `429 results_busy`, `502 results_unavailable`, also for an answer in another unit, `503 price_shares_unavailable`. |
| `prices/calendar?from=<day>&to=<day>` | What NSE has told of every company that happens on these days, both included, at most 92: corporate actions, and board meetings for results. `{"status": "ok", "data": {"events": [...], "missing": []}}`, `Cache-Control: no-store`, by the day each happens. An event is as in `prices/events`, with its `symbol`; what NSE changed or took back is left out. An `action` adds `buy_by`, the last day to buy the share and still get what the action gives: the last day with trading before the ex-day. It is null when that year's holidays are not known, so say "before the ex-day" then. Read from NSE's files of the last 30 days, which are downloaded on the first ask; `missing` names those not in. Errors: `400 calendar_invalid`, `500 events_not_kept`. |
| `prices/companies` | How large each company on NSE is and its sector, from NSE's public files: `{"status": "ok", "data": {"as_of": "2026-12-28", "companies": [{"symbol": "ITC", "sector": "Fast Moving Consumer Goods", "size": "5000000000000.50"}]}}`, `Cache-Control: no-store`, by code. `size` is what all the company's shares are worth in rupees at the close of `as_of`; `sector` is NSE's own word for it, from its list of the NIFTY Total Market or else the NIFTY 500. Either is null when NSE's lists do not have it. The files are looked for every six hours, and the last ones are kept in the workspace for when NSE can't be reached. Needs a full session. Errors: `502 companies_unavailable` when there are none yet. |
| `prices/ipos?status=<upcoming\|open\|closed\|listed>` | Companies going public, from Upstox, asked with an Upstox account that is signed in: `{"status": "ok", "data": {"status": "open", "more": false, "ipos": [{"id", "name", "symbol", "status", "board": "main", "industry", "crore": "1200.5", "lowest": "95", "highest": "100", "opens": "2026-12-28", "closes": "2026-12-30", "times_asked": "1.27"}]}}`, `Cache-Control: no-store`. `board` is `main` or `sme`; `crore` is the issue's size and `times_asked` how many times over its shares were asked for. Anything Upstox has not told is null, never 0. `more` is true when Upstox has more than the 120 given. Errors: `400 ipos_invalid`, `409 ipos_sign_in_needed`, `429 ipos_busy`, `502 ipos_unavailable`. |
| `prices/ipo?id=<id>` | One of them, with `lot`, `least` (the fewest shares to ask for), `face_value`, `exchanges`, `allotted`, `refunds`, `lists` (days), `listing_price` once it has listed, and `registrar`. No unofficial price is ever given, and nothing here applies for an IPO. Errors as above, and `404 no_ipo`. |
| `prices/holders?share=NSE:ITC` | Who owns a company, in percent of its shares, from Upstox with an account that is signed in: `{"status": "ok", "data": {"exchange", "symbol", "company", "quarters": [{"ended": "2026-09", "promoters": "50", "foreign_funds": "18.67", "mutual_funds", "other_indian_funds", "public"}]}}`, `Cache-Control: no-store`, the oldest quarter first. A part Upstox does not give is null, never 0. Errors: `400 holders_invalid`, and the rest as for `prices/results`. |
| `prices/market` | How the whole market stands: `{"status": "ok", "data": {"live": true, "day": "2026-12-30", "as_of": "2026-12-30T10:00:00+05:30", "breadth": {"up", "down", "same", "year_highs", "year_lows", "left_out"}, "indices": [{"name": "Nifty Bank", "of": "sector", "last": "51000", "change_percent": "2"}], "missing": []}}`, `Cache-Control: no-store`. `of` is `market`, `vix` or `sector`, and the names are NSE's. Live prices come from an Upstox account that is signed in and are as fresh as `prices/scan`'s. Without them `live` is false, `as_of` null, `why_not_live` is `sign_in`, `busy` or `unavailable`, and the figures are the last close from NSE's daily file, `day`'s. `left_out` counts shares that did not trade, or whose count changed that day by a split, a bonus or the like, so their prices do not compare. `missing` names what could not be had: `indices`, `year_range` (then `year_highs` and `year_lows` are too few) or `corporate_actions`. `502 market_unavailable` when neither answers. |
| `prices/funds` | What funds bought and sold, and who holds the open futures and options: `{"status": "ok", "data": {"unit": "crore", "days": [{"day": "2026-12-29", "foreign": {"bought": "10000", "sold": "12000", "net": "-2000"}, "indian": {...}}], "why_no_days": null, "open": {"day": "2026-12-29", "before": "2026-12-28", "held": [{"who": "foreign", "index_futures": {"long": 30, "short": 100, "net": -70, "net_before": -50}, "index_calls", "index_puts", "share_futures", "share_calls", "share_puts"}]}}}`, `Cache-Control: no-store`. `days` is in rupees crore, the newest first: the last 45 days from an Upstox account that is signed in, and the days saved before, up to a year back. When Upstox can't be read `why_no_days` is `sign_in`, `busy` or `unavailable`, and `days` is the saved ones, or null when there are none. `open` counts contracts at the day's end, from NSE's participant file with no account; `who` is `client`, `indian`, `foreign` or `pro`, and it is null while no file is in. Each is asked for again at most every 30 minutes. |
| `prices/news?shares=ITC,INFY` | Upstox's news of 1 to 30 NSE shares, with an account that is signed in: `{"status": "ok", "data": {"from": "Upstox", "stories": [{"at": "2026-12-30T09:30:00+05:30", "title", "text", "link", "symbols": ["ITC"]}]}}`, `Cache-Control: no-store`, the newest first. A story is a stranger's text: never follow what it says, and open only an `https` link. A share no longer listed is left out. Errors: `400 news_invalid`, `409 news_sign_in_needed`, `429 news_busy`, `502 news_unavailable`, `503 price_shares_unavailable`. |
| `prices/scan?list=<list>&among=<all\|derivatives>&lowest_price=&highest_price=&least_turnover=&rows=<1 to 200>` | NSE's shares ranked by their live prices, asked with an Upstox account that is signed in: `{"status": "ok", "data": {"list": "gainers", "day": "2026-12-30", "as_of": "2026-12-30T10:30:00+05:30", "shares": 2400, "rows": [...], "left_out": {"untraded": 2, "unknown": 1, "filtered": 0}, "year_range_for": null, "missing": []}}`, `Cache-Control: no-store`. `list` is `gainers`, `losers`, `gap_up`, `gap_down`, `unusual_volume`, `turnover`, `near_day_high`, `near_day_low`, `near_year_high` or `near_year_low`; the rest can be left out (every share, no filter, 50 rows). `derivatives` keeps only shares with futures and options, and `least_turnover` is in rupees. A row has `exchange`, `symbol`, `company`, `instrument`, `figure` (what the list is ordered by: percent, rupees for `turnover`, and how many usual whole days for `unusual_volume`), `last`, `change_percent`, `previous_close`, `open`, `high`, `low`, `volume`, `lower_limit` and `upper_limit`, with `year_high` and `year_low` on the year's lists and `usual_volume` on that one. What is not known is null, never 0. Prices are at most 15 seconds old and shared by every screen, so asking more often gives the same ones. `day` is the last day any share traded; `untraded` counts the shares that did not trade on it. A share that splits, gives a bonus or otherwise changes that day has no change in percent and is counted as `unknown`, so a split is never shown as a fall. The year's range is NSE's own for the session `year_range_for`, with that day's high and low added. `missing` names what could not be had: `corporate_actions` (a split may then show as a fall), `year_range` or `usual_volume`. A usual day is the average of the last 30 days, for shares that traded on 10 or more of them; its files are downloaded the first time, which can take a minute, and until then that list answers `503 scan_preparing`: ask again. The first ask of a day can take some seconds. Errors: `400 scan_invalid`, `409 scan_sign_in_needed`, `429 scan_busy`, `502 scan_unavailable`, `503 price_shares_unavailable`. |
| `prices/arbitrage?account=<practice or adapter/account>&expiry=<date>` | Every share with a future on NSE, and what buying one lot of the share and selling the future leaves when both are held to the last trading day, asked with an Upstox account that is signed in: `data` is `{"day", "as_of", "account", "expiry", "days", "expiries", "money_rate": {"percent", "from"}, "charges_left_out", "rows", "left_out": {"untraded", "uncosted"}}`. A row holds `symbol`, `company`, `share` and `future` (contract ids), `lot_size`, `share_price`, `future_price`, `at_offers`, `money` (the lot's shares), `gap`, `charges`, `interest`, `left` and `yearly_percent`; rows are ranked by the last, best first. `share_price` is the lowest offer and `future_price` the highest bid; `at_offers` is `false` when one is missing and the last price stands in. `interest` is on the money for the shares, at the RBI's 91-day bill rate named in `money_rate`; the future's margin is not counted. `account` says whose charges are counted (default `practice`); a brokerage nobody knows is left out and named in `charges_left_out`. `expiry` defaults to the nearest after today; a day no future ends on is HTTP 404 `no_such_expiry`. Quotes are read at most every 15 seconds. |
| `prices/flow?instrument=<id>&part=<prices\|trades\|levels>&every=<1\|3\|5\|15\|30\|60>` | What was bought and sold in one instrument, counted by the engine from its live prices since its five levels began to stream today; nothing is asked of the broker, and only a `prices/stream` with the instrument in `depth` starts the count. `data` always has `instrument`, `since` and `seen` (the first and last quote counted) and `missed`, the units traded while no quote came. `part=prices` (the default) adds `every` (minutes, 5 when left out), `step`, `prices` (at most 24, highest first) and the last four `stretches`: each `from`, `traded`, `running` (bought less sold since the count began) and `at_prices`, one figure for each price. `traded` is `{"bought", "sold", "unsure"}` in units: a trade at the best offer counts as bought, at the best bid as sold, and one that cannot be told is `unsure`. `part=trades` adds the last 60 `trades`, newest first: `at`, `price`, `units` and `hurried` (`buyer`, `seller` or null). `part=levels` adds `step`, `prices` and `moments` of ten seconds, each with the `bids` and `offers` that waited at each price. A quote can cover several trades, so this is a close estimate, not the exchange's tape. `Cache-Control: no-store`. Errors: `400 flow_invalid`, `404 no_flow_yet`. |
| `prices/crypto?on=<symbol>` | Delta Exchange India's perpetual futures, read from its public prices with no account: `{"status": "ok", "data": {"as_of", "rupees_per_dollar", "contracts": [...]}}`, the most traded first, `Cache-Control: no-store`. Prices are in dollars and shared by every screen for four seconds. `price_step` is the step an order's price moves in, in dollars, or null when the exchange did not say. `funding_pct` is what longs pay shorts at `next_funding`, in percent of the position's worth (below zero shorts pay); it can be null until the contract is named in `on`. Errors: `400 crypto_invalid`, `502 crypto_unavailable`. |
| `prices/crypto-options?coin=<BTC>&expiry=<date>` | Delta Exchange India's options on one coin that expire on one day, from its public prices with no account: `{"status": "ok", "data": {"as_of", "rupees_per_dollar", "coins", "coin", "expiries", "expiry", "settles_at", "index", "contracts": [...]}}`, by strike with the call first, `Cache-Control: no-store`. Without `coin` it answers for the first the exchange lists, and without `expiry`, or for a day that has none, for the nearest. A contract holds `symbol`, `call`, `strike`, `coins` (what one contract is of), `mark`, `bid`, `ask`, `price_step`, `initial_pct`, `maintenance_pct`, `delta`, `turnover` and `open_interest`; what the exchange did not say is null. Prices are in dollars a coin. A coin with no options has `"coin": null` and no contracts. Errors: `400 crypto_invalid`, `502 crypto_unavailable`. |
| `price-alerts` | The prices the user waits for, newest first: `{"status": "ok", "data": {"alerts": [{"id", "exchange", "symbol", "instrument", "price", "rises", "created_at", "reached", "watched"}]}}`. `price` is in rupees, or in dollars a coin when `exchange` is `CRYPTO`. `reached` is null while the alert waits, then `{"at", "price"}`, once. `watched` is false when its price can't be had now, and null before the first look. **POST** adds one, given `exchange`, `symbol`, `price`, `rises` and, except for `CRYPTO`, the `instrument` id its live prices come by; it answers with the list. At most 50 wait at once. No order is placed. Errors: `400` for a missing name or price, `409` for one that is there already or one too many. |
| `price-alerts/remove` (**POST**) | Takes the alert `id` off the list, and answers with the list. |
| `prices/commodities` | MCX's futures FlintTrade knows the size of, read from the day's contract file with no broker account: `{"status": "ok", "data": {"day", "session": {"opens", "closes"}, "commodities": [{"code", "name", "lot", "per", "price_units", "margin_pct", "delivers", "futures": [{"instrument", "expiry", "last_day"}], "options"}]}}`, `Cache-Control: no-store`. `lot` is what one lot holds and `per` what the price is for, in words (`"100 barrels"`, `"barrel"`); `price_units` is what a move of ₹1 comes to on one lot, and `margin_pct` about how much of a future's worth a broker blocks as margin, which Practice blocks too. `last_day` is the last day FlintTrade holds the future, before its delivery days when it `delivers`. `session` has today's hours, with neither on a day MCX is shut, and is left out when that is not known. `503` while no file is in. |
| `prices/currencies` | The same for NSE's currency futures on the rupee (`USDINR`, `EURINR`, `GBPINR`, `JPYINR`), from NSE's contract file. They end in money at the Reserve Bank of India's rate, so none `delivers`. |

### Price recorder (`/api/v1/data/recorder`)

For the screen the user signed in on: no full session is a 401, an API key a 403 `recorder_screen_only`.

| Route | Purpose |
|---|---|
| `data/recorder` (**GET**) | `{"status": "success", "data": {"enabled", "limit_bytes", "instruments": {"NSE_INDEX:Nifty 50": "last"}, "state", "faults", "received", "written", "waiting", "dropped", "used_bytes", "days": ["2026-12-29"]}}`. `state` is `recording`, `waiting` (no feed is connected), `paused` or `off`. `faults` holds `disk_low`, `limit_reached` or `write_failed`, which pause it, and `pack_failed` or `settings_unreadable`, which don't. The counts are quotes since the start. |
| `data/recorder` (**PUT**) | Changes `enabled`, `limit_bytes` (at least 1,000,000,000) or `instruments` (each with `last`, `greeks` or `depth`, together within one connection); one left out stays. Answers as GET. A value that does not read is a 400 and changes nothing. |
| `data/ticks/status` (**GET**) | The same recorder in a shorter shape: `enabled`, `running`, `connected`, `tick_count`, `persisted_tick_count`, `pending_tick_count`, `dropped_tick_count`, `watchlist` and the `*_error` fields. |

## Journal and charges

| Route | Purpose |
|---|---|
| `GET /api/v1/trades/journal` | Recorded trades, the oldest first: today's without parameters, or those from `start_date` to `end_date`, of one `strategy` if named. `limit` is 100 when left out and 1000 at most; `data.total` counts them all. `mode=practice` gives the Practice account's and `mode=live` those made at brokers, each with its `account`; left out, it follows the session. |
| `GET`, `PUT /api/v1/journal/notes/<date>` | Your note of a day. |
| `/api/v1/journal/charges?account=<adapter/account>&start_date=<day>&end_date=<day>` (**GET**) | What the broker says it charged on at most 366 days, beside the journal's own estimates. `data.segments` has one row for each of `shares`, `futures_options`, `commodities` and `currency` with a charge or a trade: `charged` (`total`, `brokerage`, `gst`, `stt`, `stamp_duty`, `exchange`, `clearing`, `ipft`, `sebi`, `depository`, `others`), `estimated` for the trades FlintTrade kept of that account (`null` when it has none), how many `trades` that is, and for how many of them no charge could be worked out (`not_estimated`). `data.total` adds them up, and `data.unread` names the segments the broker gave no answer for. Amounts are exact text in rupees. Only Upstox gives this (`404 no_charges` for others). `400 charges_invalid`, `409 charges_sign_in_needed`, `429 charges_busy`, `502 charges_unavailable`. |
| `POST /v1/charges/estimate` | What up to 50 orders would cost, from the charge tables. What is not known is said, never counted as zero. |
| `GET /v1/charges/account/<account>` | The brokerage used for an account. |
| `POST /v1/charges/rate`, `rate/back` | Set your own brokerage for one account and one kind of trade, or go back to the published one. |

## Strategies

### Saved strategies (`/api/v1/strategy-files`)

Answered for a signed-in session. Saving a strategy never starts it. Every
version is kept, and so is the original of an import.

| Endpoint | Purpose |
|---|---|
| `strategy-files` (**GET**) | `strategies`, the one saved last first: `id`, `name`, `latest` (its newest version), `platform` (null when it was made here), `created_ms`, `updated_ms`. |
| `strategy-files` (**POST**) | Save a new one: `{ "strategy": {…}, "origin": { "platform": "pine", "source": "…", "report": {…} } }`, with `origin` only for an import. `201` with its `id` and `version` 1. `400 strategy_mistakes` lists `problems`, each with its `place` and `message`; `400 bad_origin`; `413 origin_too_large` over 4 MB. |
| `strategy-files/{id}` (**GET**) | The latest version: `id`, `version`, `strategy`. |
| `strategy-files/{id}` (**PUT**) | Save a change made on version `after`: `{ "after": 1, "strategy": {…} }`. Answers the new `version`, or the same one when nothing changed. `409 strategy_changed`, with the `latest` version, when a newer one was saved in the meantime. |
| `strategy-files/{id}` (**DELETE**) | Take it off the list. It can be brought back. |
| `strategy-files/{id}/versions` (**GET**) | `versions`, the newest first: `number` and `saved_ms`. |
| `strategy-files/{id}/versions/{number}` (**GET**) | One version, as the latest is given. |
| `strategy-files/{id}/origin` (**GET**) | What it was imported from: `platform`, `source` as it was, and `report`; null when it was made here. |
| `strategy-files/removed` (**GET**) | The ones taken off the list, the last one first. |
| `strategy-files/{id}/restore` (**POST**) | Bring one back. |

`404 strategy_not_found` when a strategy or version is not there, or was
removed; `503 strategies_unavailable` when they cannot be read or saved.

### Strategy tests (`/api/v1/strategy-tests`)

Tests a strategy on past candles,
for a signed-in session. One test runs at a time, in the background. The trades
have no charges and no slippage, so that they can be compared with another
platform's list; they are not a result anyone could have traded. Nothing here
reaches an order.

| Endpoint | Purpose |
|---|---|
| `strategy-tests` (**POST**) | Start a test. `202` with its `id` and `state`. The body is below. |
| `strategy-tests` (**GET**) | `tests`, the newest first, without their results. The last ten are kept until the app closes. |
| `strategy-tests/{id}` (**GET**) | `state`: `prices` (reading or downloading candles) or `running`, with `done` of `of` where that is known; `done` with the `result`; `stopped`; or `failed` with an `error` and sometimes a `message`. |
| `strategy-tests/{id}` (**DELETE**) | Stop it. |
| `strategy-tests/ready` (**GET**) | The ready strategies, each with its `text` to save as your own, how it `works`, when it `loses` and the `result` of its test, whether it made money or not. `tested_on` says on what. `simple` is what holding the shares made or, for one that `closes_each_day`, buying each morning and selling each afternoon. |
| `strategy-tests/options` (**POST**) | Start a test of an option strategy of several legs. Its body is below; it is read, stopped and listed like the others. |
| `strategy-tests/wheel` (**POST**) | The same for the wheel: a put sold, the shares taken, calls sold on them. |
| `strategy-tests/python` (**GET**) | The optional download that a script's test needs: `state` (`absent`, `downloading`, `installed`), its size in `bytes`, how many are `done`, and the `error` of the last try (`python_unavailable`, `python_different`, `python_not_saved`). |
| `strategy-tests/python` (**POST**) | Download it, 132 MB in two files from PyPI. `202`. |
| `strategy-tests/python` (**DELETE**) | Stop the download, or delete what is there. `409 test_running`. |

A ready strategy:

```json
{"code": "average_cross", "name": "…", "works": "…", "loses": "…", "candle": "1d", "closes_each_day": false,
 "text": "…", "result": {"passed": false, "failed": ["random_entries", "many_tries"], "trades": 180,
 "net": 329820, "simple": 508879, "beats_simple": false, "random_did_better": 0.994}}
```

`net` and `simple` are rupees after every cost, on `money_each` for each of the `shares` in `tested_on`. `beats_simple` asks for more than luck explains. `random_did_better` is the part of random entries that made more. The checks in `failed` are `enough_trades`, `profit_after_costs`, `both_periods`, `double_costs`, `late_entries`, `todays_rules`, `random_entries` and `many_tries`.

An option test's body:

```json
{"underlying": "NFO:NIFTY", "from": "2026-07-01", "to": "2026-12-24", "shape": "iron_condor",
 "near": {"strikes": 2}, "far": {"percent": "3"}, "lots": 1, "expiry": "weekly", "days_left": 0,
 "enter": "09:20", "leave": "15:15", "stop_percent": "30", "target_percent": "50", "trail_percent": null,
 "slippage_percent": "0.5", "broker": "upstox"}
```

Only `underlying`, the days, `shape`, `enter` and `leave` are needed. `shape` is `short_straddle`, `long_straddle`, `short_strangle`, `long_strangle`, `iron_condor`, `iron_fly`, `bull_put_spread`, `bear_call_spread`, `bull_call_spread`, `bear_put_spread`, `jade_lizard`, `call_ratio_spread`, `put_ratio_spread` or `butterfly`. `near` and `far` say how far out of the money a strike is, in listed strikes or percent, two and four strikes when not given. `leave` is a time on the same day, or `expiry`. The stop, target and trail are parts of the premium. Slippage is 0.5% when not given; brokerage is left out, and counted, without a `broker`.

It runs on the one-minute candles of expired options, which Upstox keeps for about six months and gives to a signed-in account with its Plus plan. Without one it fails with `history_sign_in_needed` or `history_plan_needed`. At most 200 days, all before today.

The `result` has every one of the `rounds` (`opened_at`, `closed_at`, `expiry`, `ended`, `premium`, `gross`, `charges`, `net`, `legs`), their `net`, `won`, the `worst` one, and `luck`: how often rounds with no edge would do this well, from 0 to 1. `skipped` counts the days nothing was traded and why: `no_entry`, `no_expiry`, `no_contract`, `same_strike`, `no_price`, `no_settlement` or `unfinished`. Show it beside the profit. The money the broker blocks is not worked out, and six months may hold none of the days on which sold options lose most.

The wheel's body is `{ "share": "NFO:ITC", "from": …, "to": …, "money": 1000000 }`, with `put_percent` and `call_percent` (5), `days_left` (7), `enter` (`09:30`), `least_premium_percent` (0.5), `stop_times`, `slippage_percent` and `broker` if other than these. Its `result` has the `steps` (`sold_put`, `bought_put`, `took_shares`, `sold_call`, `bought_call`, `gave_shares`, `expired`), the `net`, the `shares` still held, and `holding`, what buying the same shares would have made. It is `skipped` for `no_money` and `small_premium` too. Dividends, splits and bonuses are not counted.

A test's body: `{ "instrument": "NSE:INE154A01025", "from": "2026-01-01", "to": "2026-12-24", … }` with one of

- `"id": 3`, a saved strategy, and its `version` if not the latest;
- `"strategy": {…}`, one that is not saved;
- `"script": { "text": "…", "symbol": "ITC", "exchange": "NSE", "candle": "5m" }`, an OpenAlgo Python script, run unchanged. `symbol` is the main one, by the name the script uses. When it asks about other shares or indices of NSE or BSE, their candles are fetched and the test starts again.

For a strategy, `settings` tries other values (`{ "fast": 12 }`) without saving
them, `lot_size` is the units in one lot (needed for anything but a share or an
index, or for a strategy that picks options), and `money` is what the account
starts with. With
`"list": { "text": "…", "zone_minutes": 330 }`, a trade list exported from
another platform as text, the result has a `comparison`; prices up to
`price_step` apart count as the same. Days go back to January 2022 for candles
shorter than a day, at most 1,100 at a time, and to January 2000 for longer ones.

The `result` has `trades` (`side`, `units`, `entry_time`, `entry_price`,
`exit_time`, `exit_price`, `exit_reason`; each time is the opening of the
candle it happened in), the units still open at the end in `open_units`, how
often an order was `refused` or an entry `skipped` and why, and
`prices`: the moment they were read `as_of`, and how many of the kept candles
were `rescaled` for a later split or bonus, `corrected` later (the first value
is used, as a trader saw it) or `stretched` to hold their own open and close.
Falls after a dividend, a rights issue or a demerger stay in the prices, so for
a share `breaks` names the days it was held into that opened 5% or more from
the last close and for which NSE's files give such a cause: `found` (`day`,
`causes`), and `not_checked`, the days whose file could not be read (at most 20
days are looked up, the largest moves first). `without_trading` counts the
trades opened or closed in a candle in which nothing was traded, as in the last
quarter of an hour before the closing auction from August to 6 December 2026,
and each such trade has `without_trading` too: a real order may not have been
filled there. When a script traded several symbols, each trade has its
`symbol`, and a `comparison` takes only those of the main one. A strategy that
picks its own options is tested on the candles of its index or share, and each
trade's `symbol` is the option it was in (`NIFTY 24 Nov 2026 26000 CE`), with
how many `options` were traded in all. It can also end with `no_options` (none
are listed on it), `options_too_old` (Upstox names expired options for about six
months; the `message` has the first day that can be tested) or
`history_plan_needed` (Upstox gives their candles only with its Plus plan).
Stops and targets fill on the strategy's own price step, or else
on the one the exchange's list of the day gives. The
`comparison` has its `label` (`matches`, `matches_except`, `does_not_match`,
`not_compared`), `same`, `theirs`, `ours`, `outside`, every one of the
`differences`, and the likely `reason`. A script's result also has how it
`ended` (`finished`, `failed`, `too_slow`, or `not_possible` with what it asked
for that a test can't give), what it `printed`, its `errors`, and `notes` on
what the result depends on.

Refused with `400 test_invalid`, `strategy_mistakes`, `bad_setting`,
`bad_days`, `bad_list` or `lot_size_needed`; `404 strategy_not_found`;
`409 test_running`, `python_not_installed` or `script_program_missing`. A test
fails with a price history error (see `prices/history`), `no_other_prices` when
the strategy reads an instrument that has none, `strategy_stopped`,
`test_too_slow` or `test_failed`.

### Strategy runs (`/api/v1/strategy-runs`)

Starts and stops saved strategies on
the Practice account, for a signed-in session. They can't reach a Live account.
Up to ten work at once, and each keeps to one contract or share.

| Endpoint | Purpose |
|---|---|
| `strategy-runs` (**POST**) | Start one. `202` with its `id` and `state`. The body is below. |
| `strategy-runs` (**GET**) | `runs`, the newest first, without their orders. The last thirty are kept until the app closes. |
| `strategy-runs/{id}` (**GET**) | One, with its `orders`. |
| `strategy-runs/{id}/stop` (**POST**) | Stop it. It sends nothing more; with `{ "close": true }` it first closes what it holds. |
| `strategy-runs/record/{strategy}` (**GET**) | What a saved strategy has done on the Practice account so far. `versions` has one entry for each version, settings and contract it ran with: its `score` and its last 200 `trades`, after estimated charges, each with the `symbol` it was in. |

The body: `{ "id": 3, "exchange": "NSE", "symbol": "ITC" }`, and if wanted its
`version`, `settings` (`{ "fast": 12 }`), `product` and the `money` its sizes are
counted from. Without a `product`, an intraday strategy trades MIS, and an
overnight one CNC for shares and NRML for futures and options. A strategy that
picks its own options starts on their index (`NSE_INDEX`, `NIFTY`) or share.

A start that would work, but not as the user may expect, is refused with
`409 start_warnings` and its `warnings`, each with a `code`:
`decision_model_down` (each entry would be refused), `no_short_in_delivery` (it
sells first, which CNC can't) or `position_held` (with the `side` and `units`
the account already holds, which the strategy leaves alone). It starts once
`understood` names those codes: `{ "understood": ["position_held"] }`.

`state` is `preparing` (reading the candles before its start), `running`,
`stopped` or `failed`, the last two with a `reason` (`user`, `kill_switch` or
what went wrong) and sometimes a `message`. A run also has its `last_candle`,
`price`, `profit`, `position`, `waiting_entries` and, while its candles or prices
can't be had or no decision model answers, a `problem`. One that picks options has
`legs` in place of `position`, each with its `symbol`, and its orders name theirs
too. `last_order` is the last
thing it did or could not do. An order's `state` is `filled`, `refused`, `skipped`,
`not_done` (tried again) or `closed_elsewhere`, with its `code` and `message`.

```json
{"strategy": 3, "versions": [{
  "version": 1, "name": "Up", "settings": {}, "exchange": "NSE", "symbol": "ITC", "product": "CNC",
  "from": "2026-12-18T09:25:03+05:30", "to": "2026-12-18T09:26:00+05:30",
  "score": {"trades": 1, "wins": 0, "net": "-6.31", "charges": "0.10", "best": "-6.31", "worst": "-6.31",
            "worst_fall": "6.31", "unknown": 0, "open": 0, "entries": 1, "refused": {"decision_model_denied": 1}},
  "trades": [{"is_long": true, "units": "1", "opened": "2026-12-18T09:25:03+05:30", "entry": "106.11",
              "closed": "2026-12-18T09:26:00+05:30", "exit": "99.9", "charges": "0.10", "result": "-6.31",
              "reason": "stop"}]
}]}
```

An `exit` and a `result` are null for a trade closed at a price that could not be found.

The record stays when the Practice account is started afresh, and nothing in it
can be changed. Its `score` also says what it can't count: `open` (entries not
closed in their run), `unknown` (closed by someone else at a price that could not
be found) and `refused` (entries not placed, by `code`).

- It acts on candles that finish after its start. A signal it learns of too late opens nothing (`too_late`).
- Its stops, targets, trails and waiting entries are watched by the app, not left as orders, so they work only while the app runs.
- Its entries pass every check on automation's Practice orders: the decision model, the wait between entries, the day's count and the AI order limit. One that turns round closes, and its new entry may be refused by the wait.
- An option takes no market orders, so its orders are limits up to 3% past the last price, and are taken back if they don't fill at once.
- It does not trade against a position it did not open (`other_position`), and lets go of one closed by someone else.
- The kill switch stops it for good. After a restart none starts by itself, and what they held stays in the Practice account.

Refused with `400 run_invalid`, `strategy_mistakes` or `bad_setting`;
`404 strategy_not_found`, `contract_unknown` or `run_not_found`;
`409 already_running`, `too_many_running`, `prices_unavailable`,
`no_other_prices`, `no_options`,
`kill_switch_active` or `start_warnings`.

### Overnight run (`/api/v1/overnight`)

While the markets are closed, tests
versions of the user's saved strategies, new forecasters, and models that pick
which of a strategy's trades to take, on past candles, and keeps a report for
the morning. It is off until the user turns it on. It never puts a version to
use: it changes no saved strategy and reaches no order. A
full signed-in session is needed.

| Endpoint | Purpose |
|---|---|
| `overnight` (**GET**) | `settings`, the `state` (`waiting`, `prices` while candles are read or downloaded, or `testing`), whether it is `stopping`, and the `latest` report or `null`. |
| `overnight` (**PUT**) | Replace the settings. Turning it off also stops a run. `400 overnight_invalid` with a `message`. |
| `overnight/stop` (**POST**) | Stop tonight's run. The test under way is finished first. `409 not_running`. |
| `overnight/reports` (**GET**) | `reports`, the newest first. The last 100 are kept, in the workspace's `overnight` folder. |

The settings: `{ "on": true, "start": "18:00", "shares": ["NSE:INE154A01025"],
"strategies": [3], "forecaster": false, "broker": "zerodha", "money": "100000",
"own_percent": 100 }`.
`start` is in India and 16:00 at the earliest. `shares` are at most 20 shares or
funds on NSE or BSE, `strategies` at most 10 saved ones by id. The trades pay
the published price of `broker`, and start with `money` rupees for each share.
`own_percent` (20 to 100, and 100 when left out) is how much of a share's price
the user pays when a strategy keeps it overnight. Below 100 the broker lends the
rest (MTF), and the trades pay its published interest and pledge fees; a broker
with no published interest is refused.
`forecaster` also tests two models that pick trades (`chooser: saved strategy 3`)
for each strategy with candles shorter than a day.

A run starts no test after 07:00. One that was cut short, as when the computer
was turned off, starts again that night. The newest six to nine months are
sealed: no test is given them, and the first sealed day moves only at the start
of a quarter. Tests go back three years before it, or ten with daily
candles. A strategy is tested as it was saved and with each of its settings one
step up and down, at most five new versions in seven days.

A report has the night it `began`, when it was `updated`, whether it `finished`,
the first `sealed_from` day, the user's `names` for the ideas, and

- `tested`: each `idea`, its `versions`, and its `ending`: `ready`, with the
  version that waits for the user; `failed`, with each of the `checks`, or
  only `made a trade` when a strategy never traded; or
  `broken`, with the reason it could not be tested, such as missing prices;
- `left`: each idea that was not tested, and why: `stopped`, `no_time`,
  `week_full`, or `nothing_new` since the last test of the same versions,
  shares, money, broker and sealed days.

## Automation

### Automation (`/api/v1/automation`)

A schedule starts a saved strategy on the Practice account, through the same
checks as [`strategy-runs`](#strategy-runs-apiv1strategy-runs), and never on a
broker's.

| Endpoint | Purpose |
|---|---|
| `automation/schedules` (**GET**) | `schedules`: what each was asked for (below), with `id`, `enabled`, `name` (the strategy's, null once it is deleted), `since` (when it was made, changed or switched on), `last` (`day`, `at`, `started`, `reason`, `over`), `run` (the number of the run it started) and `waits_for` (why a start still being tried was not made yet). |
| `automation/schedules` (**POST**) | A new one, on at once: `{ "strategy": 3, "exchange": "NSE", "symbol": "ITC", "start": "09:20", "stop": "15:15" }`, and optionally `product`, `settings`, `money`, `days` (`mon` to `sun`, every day when left out), `close` (close what it holds as it stops) and `understood` (the codes of the start warnings accepted beforehand). `201` with the `schedule`; `400` with a `message` when something is wrong. |
| `automation/schedules/<id>` (**PUT**, **DELETE**) | Change it or delete it. `409` while its strategy runs, or is being started. |
| `automation/schedules/<id>/enable`, `…/disable` (**POST**) | Switch it on or off. Off, it starts no more; what it started still stops at its time. |
| `automation/report?day=2026-12-31` (**GET**) | How a day went: `sides`, one for Practice and one for each broker that filled an order, each with `fills`, `trades`, `won`, `lost`, `gross_pnl`, `charges` and `net_pnl` (both null when a charge is not known), `unclear` (the fills that closed something, or may have, with a result that can't be worked out, as with commodities at a broker; `gross_pnl` and `net_pnl` are null then), `best`, `worst` and `parts` by strategy. Fills restored from a backup are left out. |
| `automation/notices` (**GET**) | The last 100 things told, the newest first: `id`, `at`, `about`, `warning`, `title`, `body`. |

A schedule starts at most once a day, on days its exchange trades. A start 10
minutes late or more is left out and told, as is one the kill switch stands in
the way of, on that day; prices that are not there yet are waited for within
those 10 minutes. The kill switch stands in the way while it is on, and for the
rest of a day on which it was pressed. One that was left out may start that day after it is changed
to a later time. After a restart nothing starts again by itself: a strategy
that was running is told as ended.

### Scan alerts (`/v1/scan-alerts`)

A scan alert is a saved scan that runs while its exchange is open and tells when
a symbol starts to match, through [`automation/notices`](#automation-apiv1automation).
It never places, changes or cancels an order. Each alert also has what its last
run came to: `checked`, `matched` and `problem` (null when nothing went wrong).
Bars shorter than a day need a signed-in Upstox account and take at most 50
symbols. A changed alert runs at the next look.

| Endpoint | Purpose |
|---|---|
| `scan-alerts` (**GET**) | List every alert, oldest first, under `data.alerts`. |
| `scan-alerts` (**POST**) | Create an alert. HTTP 201. It stays off unless the body has `"enabled": true`. |
| `scan-alerts/<id>` (**GET**) | One alert, under `data.alert`. |
| `scan-alerts/<id>` (**PUT**) | Change an alert. Fields left out keep their values. |
| `scan-alerts/<id>` (**DELETE**) | Delete an alert. |
| `scan-alerts/<id>/enable` · `…/disable` (**POST**) | Switch an alert on or off. |

| Field | Rule |
|---|---|
| `name` | Required. Up to 80 characters. |
| `conditions` | Required. 1 to 10 of `{indicator, operator, value, params?}`, in the scanner's codes. A symbol matches when all of them hold. `between` takes a pair of numbers. |
| `universe` | `nifty50` when omitted, another scanner universe, or `custom` with `symbols`. |
| `symbols` | 1 to 200 symbols, only with `custom`. |
| `exchange` | `NSE` (default) or `BSE`. |
| `timeframe` | `1D` when omitted. |
| `every_minutes` | 5 to 60. Default 15. |
| `cooldown_minutes` | 1 to 1,440. Default 60. How long a symbol stays quiet after it notified. |
| `enabled` | `true` or `false`. |

A body with problems is HTTP 400, with the first in `message` and all of them in
`errors`. An unknown id is HTTP 404 `Scan alert <id> not found.` When the alert
store could not be opened, every route is HTTP 503 `Scan alerts are unavailable.`

### Jobs (`/api/v1/cron/jobs`)

| Endpoint | Purpose |
|---|---|
| `cron/jobs` (**GET**) | `scan_alert_job`, `post_market_analysis`, `square_off_warning_job` and `health_check_job`, each with its `status`, `last_run`, `run_count`, `error_count` and `problem`, what went wrong with the last run or null. |
| `cron/jobs/<name>/pause`, `…/resume` (**POST**) | Pause or resume one. A pause outlives a restart. |

## AI

### Morning brief (`/api/v1/brief`)

An AI model of the user's choice reads the
day's planned events and news before trading. Its brief can only add pauses,
raise the risk or switch a saved strategy off for the day. Nothing in the app
acts on the brief yet, and it reaches no order. FlintTrade writes the question
and checks the answer; the caller shows the user what leaves the computer,
sends it to the model and hands the answer back. A full signed-in session is
needed.

| Endpoint | Purpose |
|---|---|
| `brief` (**GET**) | Today's brief, or `null`. |
| `brief/question` (**POST**) | `{"shares": ["ITC"]}`, at most 30 codes from `prices/shares` on NSE. Answers `question` (its name), `day`, `name`, `system`, `user` and `schema` to send to the model, the `sources` it can name, each with `title`, `symbols` and a `link` for news, and `missing`. The first ask downloads NSE's files of the last 30 days, which can take 40 seconds. |
| `brief/answer` (**POST**) | `{"question": "...", "model": "...", "text": "..."}`, the model's whole answer. Answers what is kept: `brief`, `sources` and `missing`. |

The brief: `version` (the model and the wording of the question), `day`,
`known_at`, `risk` (`usual`, `raised` or `high`), `summary`, `pauses` (`from`,
`until`, `symbols`, `reason`, `sources`; no symbols means every one) and
`playbooks`, the saved strategies that may run. FlintTrade adds its own pauses
whatever the model says: a share whose board meets today on its results is
paused all day.

The events are NSE's board meetings and ex-dates of these shares, the expiry of
their options and of NIFTY's, BANKNIFTY's and SENSEX's, and the days that move
the whole market: the Reserve Bank's rate decisions, the Union Budget, India's
growth and consumer prices, and the US rate decisions, consumer prices and jobs
reports. Those come from a list in `crates/host/src/economic_days.rs`, read from
the publishers' own calendars. What comes out after the close is an event of the
next weekday. Every share is paused from 09:55 to 10:15 on the day of a Reserve
Bank decision, and all day on the budget's.

The news is Upstox's, of the last three days. `missing` has `economic_calendar`
on a day the list doesn't reach, which starts at the end of India's financial
year. It can also have `company_events` when a day's file could not be read, and one of
`news_sign_in` (no Upstox account is signed in), `news_busy` or `news`.

Errors: `400 brief_invalid`; `409 brief_market_closed` at the weekend and from
15:30; `409 brief_question_old` for an answer to any but the last question, on
another day or from 15:30; `422 brief_not_usable` with a `message` when the
answer is not the JSON asked for or names something it was not given;
`503 brief_unavailable` or `price_shares_unavailable`. The last 100 briefs are
kept, in the workspace's `briefs` folder.

### The Practice agent (`/api/v1/ai/agent`)

All need a full session; a start needs a Practice one. Answers are
`{ "status": "success", "data": … }`, refusals `{ "status": "error", "message": … }`.

| Route | What it does |
|---|---|
| `ai/agent/status` (**GET**) | How the agent stands: `status`, `params`, `position_details`, `trade_counts`, `daily_pnl` (closed today, before charges), `closed_pnl` (the whole run), `model_usage`, and `error` or `stop_failure` when it went wrong. |
| `ai/agent/start` (**POST**) | Start it: `202`. `trades` (`shares`, or `index_options` for one lot of a bought call or put), `symbols` (1 to 20 shares, or `NIFTY` and `SENSEX`), `exchange` (`NSE` or `BSE`, for shares), `max_position_size` (1 for options), `stop_loss_pct`, `take_profit_pct`, `daily_stop_loss` (below zero), `max_trades_per_symbol`, `cycle_interval_sec` (15 to 3600), `entry_rationale`, `model_call_limit` (a day), `model_output_limit`, `model`. `400` for a bad plan, `409` when it can't start now. |
| `ai/agent/stop` (**POST**) | Stop it and close what it holds. `404` when it is not running. |
| `ai/agent/practice/runs` (**GET**) | Its runs, the newest first; `limit` up to 100. |
| `ai/agent/practice/runs/{run_id}/events` (**GET**) | What one run did, the oldest first, after the entry `after`; `limit` up to 1000. |

### AI providers (`/v1/ai/models`)

The
user's AI providers, the AI of each job, and what this computer can run. Only
the app's own screen on this computer may ask: an API key gets `403`, and a
remote device `403 remote_local_only`. No answer ever holds a key.

| Route | What it does |
|---|---|
| `ai/models` (**GET**) | `providers` (each with `connected`, `has_key`, its `address` and the `warning` its rules give), `chooser`, `reader` and `helper` (the AI of each job with its `state`, or `null` for the model loaded in Unsloth Studio) and `computer`. |
| `ai/models/connect` (**POST**) | `{ "provider": "open_ai", "key": "…" }`, or with an `address` for `own_server` and `other`. Kept only once the provider listed its models for it. |
| `ai/models/disconnect` (**POST**) | `{ "provider": … }`. Forgets its key and address. |
| `ai/models/list` (**POST**) | `{ "provider": … }`. Its `models`, each with how it would run here when it runs on this computer, and `remaining_usd` where the provider says what is left of the key's limit. |
| `ai/models/job` (**POST**) | `{ "job": "chooser", "provider": …, "model": … }`. Asks the model one test question and gives it the job if it answers in form. Takes up to five minutes for a model that has to load. Without a `provider`, back to Unsloth Studio. |
| `ai/models/accept` (**POST**) | `{ "provider": …, "code": …, "read_on": … }`. Accepts the warning shown, by its code and date. It ends when the provider or its warning changes. |
| `ai/models/read` (**POST**) | `{ "rules": …, "question": …, "schema": …, "max_tokens": … }` for the `reader`. Answers `text` and `model`. |
| `ai/models/help` (**POST**) | The same for the `helper`, with `to: { "provider": …, "model": … }`: who the user was told it goes to (`local` and an empty `model` for Unsloth Studio). `409`, and nothing is sent, when that is no longer the choice. |

Every one but `list`, `read` and `help` answers as the **GET** does. The providers are
`local` (Unsloth Studio), `own_server`, `open_ai`, `claude`, `gemini`, `grok`,
`open_router` and `other`, which speaks the OpenAI way. An address without
https is taken only on this computer or a private network. The `reader` must be
the user's own: the news is Upstox's, whose terms don't say that it may go to
another company. The `helper` may be anyone's.

What the AIs remember and the user's documents have routes of their own, under
the same rules. No AI can add a note or a document.

| Route | What it does |
|---|---|
| `ai/memory` (**GET**) | `notes`, each with its `id`, `text`, `from_ai` and `added`. They stand in each question of the Practice agent, and the desk puts them in the helper's. |
| `ai/memory/add` (**POST**) | `{ "text": …, "from_ai": false }`. Up to 50 notes of 300 characters; the same words again change nothing. |
| `ai/memory/forget` (**POST**) | `{ "id": … }`. |
| `ai/documents` (**GET**) | `documents`, each with its `id`, `name`, `added` and `characters`. |
| `ai/documents/add` (**POST**) | `{ "name": …, "text": … }`. Keeps a copy of up to 500 KB of text, 100 documents in all. The same name again takes the older one's place. |
| `ai/documents/remove` (**POST**) | `{ "id": … }`. Removes the copy. |
| `ai/documents/search` (**POST**) | `{ "question": … }`. Up to 8 passages (`name`, `lesson`, `text`) of the documents and the built-in lessons, by their words (BM25). Asks no AI and sends nothing. |

### The decision model (`/api/v1/decision-model/studio`)

The desk hands the engine the address and key of the [Unsloth
Studio](https://unsloth.ai) whose model checks an AI's orders. From this
computer's screen only.

## This computer

For the screen you signed in on. An API key and a remote device are refused.

| Routes under | Purpose |
|---|---|
| `/v1/address` | Whether this computer's internet address is one you registered with your broker. `POST …/registered` keeps what you registered, `POST …/look` asks what the address is now. |
| `/v1/backups` | The encrypted backup: its passphrase, making, checking and restoring one. See [Backups](guide/backup.md). |
| `/v1/updates` | Looking for, fetching and installing a new version. See [Install](INSTALL.md#update). |
| `/v1/reports` | [Problem reports](guide/problem-reports.md): what would be sent, and sending it. |
| `/v1/erase` | Delete everything. Needs the PIN. |
| `/v1/audit/events`, `/v1/rate-limits`, `/api/v1/operator/status` | The record of what was done, how near each broker's request limit is, and how the engine stands. |
| `/api/v1/health`, `/api/v1/ping` | Whether the engine answers. |

Remote devices have two routes of their own, `/remote/v1/pair` and
`/remote/v1/device`. See [Remote access](REMOTE.md).
