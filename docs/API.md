# FlintTrade API Reference

FlintTrade owns the terminal’s authenticated HTTP transport. Example runs on sample data without a broker. Practice fills market orders on stocks and futures at the live price from a connected broker.

## 1. Base URLs

| Surface | Base URL (production) | Base URL (Vite dev proxy) | Purpose |
|---|---|---|---|
| FlintTrade backend | `http://<flinttrade-host>:5100/v1/` and `http://<flinttrade-host>:5100/api/v1/` | `/ft-api/v1/` and `/ft-api/api/v1/` | FlintTrade-specific endpoints. Blueprints mount at `/v1` *or* `/api/v1` — match the prefix the frontend uses. Operations, native brokers, and orders live under `/api/v1`. |

> **WSGI prefix strip.** Blueprints mount at `/v1/*` *or* `/api/v1/*` —
> match the prefix the frontend uses. The Vite dev proxy and a production
> reverse proxy add `/ft-api` before forwarding, and WSGI middleware strips
> that prefix before URL dispatch. A client path `/ft-api/v1/X` is `/v1/X`
> inside the backend; `/ft-api/api/v1/X` is `/api/v1/X`. Never double-prefix.

**What answers port 5100.** From a source checkout, `python scripts/ft.py start`
puts a small Rust host (`flinttrade-host`, `crates/host`) on the port when it
is built or cargo can build it, and the address is loopback. It serves the
terminal's built files and the two [live price routes](#live-prices-apiv1prices-get-the-engine-host),
and passes every other request to Flask on a private loopback port, so the
routes below are the same either way. Flask answers the port itself when
`FLINTTRADE_RUST_HOST=0` is set, when the address is not loopback, when there
is no host to run, and wherever `flinttrade_core.app` is started directly, as
Docker and the systemd service do. The live price routes don't exist then.

---

## 2. FlintTrade backend (`/ft-api/v1/*`)

### Order submission

Four routes submit an order. Every order FlintTrade submits goes
through admission when it's placed. Nothing else does, including
`POST /api/v1/orders/place-smart`, `POST /api/v1/orders/open-position`,
and `POST /api/v1/orders/close-position`, which are not mounted. The
Practice book under `/v1/sandbox/` can cancel or modify a resting order.
It has no place route and no square-off route. Practice square-off is
an opposite order on `POST /api/v1/orders/place`. Settings → Practice
adjusts virtual capital and square-off times; it does not place. Once the
configured square-off time passes on a trading day, the engine's
`practice_square_off_job` closes open Practice MIS positions at their live
price in the Practice book itself (fills tagged `SQUAREOFF`), as a broker's
own square-off would; it calls no order route and no broker.

| Route | What it does |
|---|---|
| `POST /api/v1/orders/place` | Practice and Live single-leg place. The server admits the body through the decision model. A client flag cannot choose reduce-only. A new Practice entry then passes the [overtrading guard](ORDER_SAFETY.md#overtrading-guard), and the order fills or rests in the sandbox; Practice does not enter SafetySystem. Live then runs SafetySystem, `gate_order`, and `BrokerRouter`. `"variety": "gtt"` is HTTP 422 `gtt_unsupported` before that admission. Example data that calls this route is HTTP 403 `mode_blocked`: `Orders are not available for Example. Switch to Practice or Live to trade.` The Terminal Order Pad records `Example order placed` (id starting `SAMPLE-`) on the client for that click. A crypto future (`exchange: "CRYPTO"`, `product: "NRML"`) in Practice may carry `leverage`, a whole number of times its margin the position is worth, `1` when left out; its `quantity` is in contracts. More than the contract allows is HTTP 400 `crypto_leverage`, another product HTTP 400 `crypto_product`, and with no price from the exchange HTTP 503 `crypto_price_unavailable`; on any other Practice order, or any Live one, it is HTTP 400 `leverage_unsupported`. In the Rust engine, a person's Practice order can come in parts that count as one entry: the first carries `parts_total`, the units of the whole order (HTTP 400 unless it is a whole number larger than `quantity`), and each later one `part_of`, the first one's `order_id`. A part for another contract, side or product, on a later day, after a restart, or past that size is a new entry. Live ignores both fields. |
| `POST /api/v1/orders/pair` | Practice only: a share for delivery and its own future carried forward placed as one, both or neither. Body `{"legs": [...]}` with exactly two `MARKET` orders of as many units, one bought and one sold, each written as for `orders/place`. Both are admitted before either is placed, and they count as one entry. Success is `{"status": "success", "orders": [...]}` with each order's own answer. A refusal places nothing and carries `leg`, `0` or `1`, when one of the two is the reason. A Live session is HTTP 403 `pair_practice_only`; any other body is HTTP 400 `pair_invalid`. |
| `POST /api/v1/orders/roll-expiries` | Rust engine only, Practice only. The later expiries of the contract `{"exchange": "NFO", "symbol": "NIFTY29DEC26FUT"}` with the same strike and kind, from the day's contract file: `data.expiries`, the soonest first, each with `expiry` (`2027-01-26`) and `symbol`. Empty when none is listed. |
| `POST /api/v1/orders/roll` | Rust engine only, Practice only. Moves an open carried-forward (`NRML`) future or option to a later expiry: `{"exchange": "NFO", "symbol": "NIFTY29DEC26FUT", "to": "NIFTY26JAN27FUT", "quantity": 75}`, or all of it without `quantity`. Closes the one and opens the other on the same side, both at `MARKET`, both or neither, and they count as one entry. Success is `{"status": "success", "orders": [...]}`, the closing order's answer first. A refusal places nothing and carries `leg`, `0` for the closing or `1` for the opening order, when one of the two is the reason. HTTP 400 `roll_invalid`, `roll_expiry_unknown` or `roll_quantity`; HTTP 404 `roll_no_position`; a Live session is HTTP 403 `roll_practice_only`. |
| `POST /api/v1/orders/<broker>/place` | Live only. `<broker>` is the adapter id. The same dispatcher admits through the decision model and then runs SafetySystem on that place. `"variety": "gtt"` is HTTP 422 `gtt_unsupported` before admission, including when the variety spelling differs only by case or separators. A non-Live session is HTTP 400 (`The routed order path serves live mode only. Use /api/v1/orders/place for explore/practice.`). |
| `POST /api/v1/positions/exit-all` | Live, PIN-unlocked. `"variety": "gtt"` is HTTP 422 `gtt_unsupported` before the live check, the reduce-only proof, and any broker call. Body must include boolean `"confirm": true` or the route returns HTTP 400. The server classifies every open contract and records a reduce-only proof before the gated `exit_all_positions` verb. A row that is not an exit stops the request with HTTP 409 and `Square-off stopped because a position is not a reduce-only exit.` An unreadable broker order book cannot qualify a live reduce-only close, so open positions stop here and no square-off is sent. Unavailable position evidence is HTTP 503 `Position evidence unavailable; no square-off was sent.` Ambiguous position evidence is HTTP 409 `Position evidence is ambiguous; no square-off was sent.` Neither sends a square-off. Known empty or flat positions retain the gated, acknowledgement-only operation. |
| `POST /api/v1/orders/kept-exit` | Rust engine only. Live, PIN-unlocked, for a person only. Leaves a stop (`stoploss`), a target (`target`) or both with the broker for days, for a position that is open: `symbol`, `exchange`, `action` (the side that closes it), `product`, `quantity`, `broker`, `account_id`. It is cut to what is open and not yet waiting to be closed; the answer gives `order_id`, `quantity`, `stoploss`, `stoploss_limit` and `target` as the broker keeps them. Zerodha, Dhan and TradeSmart take both; Upstox takes one (`kept_pair_unsupported`); other brokers answer HTTP 501 `kept_unsupported`. An intraday product is `kept_intraday`. |
| `POST /api/v1/orders/kept-exits` | Rust engine only. Live, PIN-unlocked, for a person only. What the broker keeps for `broker` and `account_id`: `can` (what it takes), `kept` (each with `placed_here`), `waiting` (those with no clear answer, or still to be placed again) and `positions`, each with `stop_at_broker`, `stop_for_the_day`, `not_known` and `without_stop` in units. HTTP 503 `kept_exits_unavailable` when it cannot be read whole. |
| `POST /api/v1/orders/kept-exit-cancel` | Rust engine only. Live, PIN-unlocked, for a person only. Cancels the one named by `order_id`. |
| `POST /api/v1/orders/loss-exit` | Rust engine only. Live, PIN-unlocked, for a person only. The broker's own daily loss exit for `broker` and `account_id`, which closes positions when the computer has stopped. With `on: true` FlintTrade keeps it set each day, a quarter beyond its own daily loss limit; `on: false` ends it; without `on` nothing changes. Answers `asked_for`, `read` (whether the broker said what it has), `at_broker` (null, or `loss`, `profit` and `set_here`) and `waiting_for`: null, or why it is not on: `limit_off`, `limit_unknown`, `loss_beyond`, `set_elsewhere` (one set in the broker's app, which is left alone), `not_read`, `not_confirmed` or `not_saved`. It is set within 30 seconds, while a market is open, on an account FlintTrade has sent a Live order to. Only Dhan has one; others answer HTTP 501 `loss_exit_unsupported`. HTTP 503 `loss_exit_not_ended` when the broker did not confirm that it is off. |
| `POST /api/v1/orders/bracket` | Live, PIN-unlocked. Entry plus exactly one of a stop-loss or a target. Each leg is admitted through the decision model, then placed through SafetySystem, `gate_order`, and `BrokerRouter`. Success is HTTP 201. Practice is HTTP 403 `practice_unsupported`. `"variety": "gtt"` is HTTP 422 `gtt_unsupported` before that admission. A broker-held variety is HTTP 422 `broker_held_unsupported` (`Not placed. Broker-held bracket legs aren't supported. Use one stop-loss or one target.`). A stop-loss and a target together are HTTP 422 `oco_unsupported`. A trailing stop is HTTP 422 `trailing_unsupported`. The Rust engine takes both, and a trailing stop with them, at a broker that holds them with the entry (Dhan): see [6.2](#62-place-a-bracket-order). |

`POST /api/v1/orders/cancel-all` cancels open orders. Practice cancels
pending sandbox orders. Live uses the gated `cancel_all_orders` verb and
does not place. A Live body with `strategy` set is HTTP 400, because that
verb cannot narrow by strategy.

Reduce-only is decided on the server. A close qualifies when it is the
same contract, the opposite side, and the quantity is no more than the
open quantity minus pending exits. On Live, the position book and the
broker order book must both be readable. Pending exits include the
broker's open orders and this desk's own pending exits. When the broker
order book cannot be read, a reduce-only close is refused and the order
takes the full check. There is no unreadable-book fallback. When the position book cannot be read, the
place is not classified as a close.
A second exit on the same broker account, while one of this desk's exits
on that contract is still unfilled, is HTTP 409 `exit_pending`, with
`message` and `reason` both
`Not placed. An exit for SYMBOL is already pending. Wait for it to fill, or cancel it and try again.`
Practice uses this code on the Practice book. On Live it is the code when
the broker order book can be read. The Live hold is for that broker
account. When a retained exit exists and the broker order book cannot be
read, the code is `exit_orders_unreadable`, and
`message` and `reason` are both
`Not placed. Broker orders for SYMBOL are unavailable. Reconcile them before another exit.`
The Positions row shows **Exit pending** for the unfilled exit. The
label is the symbol, or `this contract` when the symbol is empty.

Before the decision model, a quantity that is not a positive multiple of the lot is
refused with HTTP 400 and `code: "quantity_admission"`. The Order Pad
shows the lot sentence once,
inline: `Quantity must be a multiple of the lot size (N).` `N` is that
contract's lot. An unverified lot is
`Not placed. The lot size for <name> isn't verified.`
`<name>` is the underlying, for example NIFTY for NIFTY 24500 CE. The Order Pad shows it once, inline. The Practice
sandbox returns that sentence as HTTP 400 with `status: error` and no
`code` field. NIFTY 1,800, BANKNIFTY 600, FINNIFTY 1,200, MIDCPNIFTY 2,800,
NIFTYNXT50 600, and NIFTYFPI 8,500 each refuse an order above the cap,
with HTTP 400 and code `quantity_admission`. A broker `freeze_qty` on the
body refuses the same way and is used ahead of that table. `message` is
`Max {cap} per order for {symbol}. Place smaller orders.` `{cap}` is the
limit rounded down to a whole number of lots when `lot_size` is set, and
the limit itself when it is not. `{symbol}` is the underlying, or
`this contract` when the symbol is empty. The order is not split.
SENSEX options 1,000, SENSEX futures 500, BANKEX options 900, BANKEX futures 600, and SENSEX50 options and futures 1,800, from BSE notices 20230621-48, 20230526-54 and 20231201-16, refuse the same way when the body has no `freeze_qty`. They are compared with the quantity in units.
When the lot is known but no per-order limit is, an index, commodity or
unreadable contract is refused with the same code and the message
`Not placed. The per-order limit for {symbol} isn't verified.` A stock future or
option passes, and so does an order on a cash or crypto segment.

When the request sends `X-FlintTrade-Mode` and that value differs from the
JWT `mode` claim, place, the broker place route, and the extended gated
order routes return HTTP 403
`{"status":"error","message":"X-FlintTrade-Mode does not match the authenticated mode"}`.
That body has no `code` field. A missing header, or a header equal to the
claim, is not a mismatch.

While the decision model is Down, a new order is paused and a qualifying close is still
admitted. Live still runs SafetySystem after that record. The desk line is
`Decision model is down. New orders are paused until it's ready. Closing positions still works.`
While the decision model is not Ready, Positions, the Practice Order Pad and the Live Order Pad show `Exit requested. Check Positions and Orders for the result.`
Exit-all shows `Exit-all requested. Check positions and orders for the outcome.`

**Overtrading guard.** It is on for new entries in Live and in Practice, and
never checks an exit. A refusal is HTTP 403 with a `code`, and a `message` that
starts `Order blocked by safety system [OVERTRADE]:`. The defaults are a
60-second cooldown between entries on one symbol, 10 entries per symbol per IST
date, and a 300-second pause on every symbol after 3 losing trades in a row.
The codes are under [Error responses](#7-error-responses). A bracket whose
entry leg is refused this way is HTTP 422 with that sentence in `error` and no
`code`. See
[ORDER_SAFETY.md](ORDER_SAFETY.md#overtrading-guard).

A position whose sign flips after the broker book has loaded keeps its
row, tagged **Unexpected**, and the Positions book shows
`Position changed after your broker's orders loaded. You're now <long or short> <quantity> <symbol>. Close it if that wasn't intended.`
until dismissed.

Layer 5 (`POST /api/v1/safety/kill-switch`) cancels resting orders and then
flattens through the emergency `exit_all_positions` verb. Ditto execution
endpoints, including `/api/v1/ditto/kill-all`, remain unavailable until
native cutover.

### Analysis (`/api/v1/*`; Vite proxy `/ft-api/api/v1/*`)

Powered by `packages/services/screener/`. The analysis blueprint mounts at
`/api/v1`, not `/v1`. POST endpoints expect a JSON body (`symbol`,
`exchange`, and `expiry` / `expiry_date` for option-chain tools). GET
endpoints are marked.

| Endpoint | Purpose |
|---|---|
| `gex` (**POST**) | FlintTrade analysis route: Gamma Exposure dashboard data, computed locally on historical chains. |
| `volsurface` (**POST**) | Volatility surface across strikes and expiries. |
| `ivsmile` (**POST**) | IV smile curve. |
| `straddlepnl` (**POST**) | Live straddle P&L for an at-the-money pair. |
| `oiprofile` (**POST**) | OI profile data. |
| `maxpain` (**POST**) | Max-pain calculation. |
| `gammadensity` (**POST**) | Gamma density surface across strikes and expiries. |
| `screener/fii-long-short` (**GET**) | FII long/short ratio from participant-wise derivative positions. |
| `screener/fii-dii` (**GET**) | FII/DII cash-market activity summary. |
| `screener/arbitrage` (**POST**) | Cash-future and cross-exchange arbitrage scan. |
| `candlestick-patterns` (**POST**) | Candlestick pattern detection over OHLCV history. |
| `/v1/index-contribution` (**GET**) | Index constituent contribution — `breadth_bp` at `/v1`, not `analysis_bp`. |

### Chart preferences (`/api/v1/chart`)

| Endpoint | Purpose |
|---|---|
| `chart` (**GET/POST**) | Chart-preference get/set. |

### Native broker connect and reads (`/api/v1/native/*`)

Source: `packages/core/core/src/flinttrade_core/native_account_routes.py`.

These endpoints are the first-party native broker HTTP surface the terminal
calls from Settings → Broker and the Brokers app. **Connect, reconnect and
remove work for Dhan and Kotak Neo**, the two brokers with a reviewed account
driver. Every other account-management write returns `503`
`broker_account_cutover_unavailable`: another broker, set-primary, and OAuth
start and callback. A connected account answers `funds`, `positions`,
`holdings`, `orders` and `trades` when `brokers.account_acls` in
`workspace.json` lets the operator read it; without that entry the answer is
`403` `account_read_unauthorised`. Account and market-data reads of any other kind
return `409` with zero provider calls. A connection does not turn on Live
orders. Other exact reads use the in-process `BrokerReadPort`, not this HTTP
family. Brokers that are built but not cleared for activation stay
`connectable=false` while any declared `native_connect_blocker` remains.
Legacy gateway `/v1` account/auth mutations are likewise unavailable (`503`) and
still reject native broker ids with `data.native_connect_blockers` when a
catalogued native broker is evidence-gated.

| Endpoint | Current behaviour |
|---|---|
| `native/brokers` (**GET**) | Native broker catalogue with connectability, native-connect blocker reasons, static-outbound-IP requirement, `tried_with_real_money` (false until people who use the broker confirm its orders; the engine host adds it), login-method schemas, OAuth/postback URLs, and MCP metadata. Without Python the engine host answers with the brokers it signs in to itself. |
| `native/accounts` (**GET**) | Vault-backed native account list (metadata only). Not a live session refresh. A signed-in account's row in `accounts/status` says in `exits_with_entry` whether its broker takes an order with its stop-loss and target in one. Without Python the engine host answers this and `accounts/status`; both are `503` `account_setup_vault_closed` until setup has made the vault. |
| `native/accounts` (**POST**) | Connect a Dhan or Kotak Neo account, or an Upstox account with a pasted `access_token`. Needs an operator session with `admin.accounts.write` and an `Idempotency-Key` header holding a UUIDv4. Body `{adapter_id, account_id, label?, credentials, is_primary?}`. Returns the durable `receipt` and `runtimeStatus`; the same key returns the same receipt without calling the broker again. Any other broker returns `503`. |
| `native/oauth/start` (**POST**) | Open the broker's own sign-in page, for Upstox. Needs an operator session with `admin.accounts.write`. Body `{adapter_id, account_id, label?, api_key?, api_secret?}`; without the keys, the ones the vault keeps for the account are used. Returns `{auth_url, state, redirect_uri}`. The page is good for ten minutes and one use. Any other broker returns `503`. |
| `native/oauth/callback` (**GET**) | Where the broker sends the person back. Finishes the sign-in that `state` belongs to and answers a small page that says how it went. |
| `native/postbacks/<adapter_id>` (**POST**) | Bounded, redacted broker postback intake for diagnostics/order-update evidence; not an order execution path. Not an account-mutation cutover route. |
| `native/accounts/<adapter>/<account>/login` (**POST**) | Reconnect a Dhan or Kotak Neo account, with the same key and receipt as connect. Too soon after the last try is `429` `account_reconnect_cooldown` with `Retry-After`. Any other broker returns `503`. For an Upstox account, `credentials` may be left out: the token the vault keeps is used while it lasts. |
| `native/accounts/<adapter>/<account>/<kind>` (**GET**) | `funds`, `positions`, `holdings`, `orders` and `trades` read a connected account the ACL allows. A position also carries `contract`, FlintTrade's own symbol for it, where the broker's contract file names it. Every other kind returns `409` with zero provider calls. The other documented kinds (`limits`, `profile`, `orderstatus`, `orderhistory`, `ordertrades`, `trades`, `ltp`, `quotes`, `quote_details`, `ohlc`, `depth`, `margin`, `scrip_master`, `holidays`, `timings`, `optiongreeks`, `history`, `expiry`, `optionchain`, `search`, `search_scrip`) are the intended surface, not a current live-session API. |
| `native/accounts/<adapter>/<account>/host-feed-session` (**GET**) | **Private to the engine host; no client reaches it.** The Upstox account's access token, for the market data connection `flinttrade-host` runs itself. Without the host link secret in `X-FlintTrade-Host-Link` (compared in constant time; `flinttrade-host` makes a new one each time it starts Flask and passes it in `FLINTTRADE_HOST_LINK_SECRET`, which Flask takes out of its environment) the answer is a plain `404`, as for a route that does not exist, and the host's public proxy answers `404` for this path, however it is spelt, without passing it on. The host forwards the desk's own operator session, so the same checks as `feed-instruments` follow: `401` without a session; `403 account_read_unauthorised` without `admin.accounts.read` or outside the account's ACL; `400 account_read_invalid`; `409 account_read_unsupported` for another broker; `409 account_read_unavailable` when the account is signed out, its token has expired, the router is down or the vault fails (never echoed). Answers `{"status": "ok", "data": {"access_token", "expires_at"}}` with `Cache-Control: no-store`; asks nothing of the broker and logs nothing of the token. |
| `native/accounts/<adapter>/<account>/feed-instruments` (**GET**) | The Upstox instrument keys for the desk's live prices: `?underlying=NIFTY` (the default and, for now, the only index; another is `400 account_read_invalid`). Same session, scope, ACL and refusals as `host-feed-session` after its host link. The desk reads `prices/instruments` on the engine host instead, which names the same instruments by FlintTrade's ids. Answers `{"status": "ok", "data": {"underlying": "NIFTY", "index": {"instrument_key"}, "future": {"instrument_key", "expiry"}, "options": {"expiry", "contracts": [{"strike", "kind", "instrument_key"}]}}}` with `Cache-Control: no-store`: the index, the nearest future and the nearest option expiry's calls and puts on or after today (IST), resolved by the Upstox adapter from its option contracts for the index and its instrument search narrowed to NSE futures. The answer is checked field by field and rebuilt, so nothing else the adapter returns leaves; an answer out of shape is `409 account_read_unavailable`. Never a credential. |
| `native/accounts/<adapter>/<account>/set-primary` (**POST**) | Unavailable. Returns `503`. It remains the write-default gate for a connected, non-read-only native session. |
| `native/accounts/changes` (**GET**) | Served by `flinttrade-host`, not Flask: what changed at the broker while FlintTrade was not looking. Same session and scope as the account list. Answers `{"status": "success", "data": {"accounts": [{adapter_id, account_id, state, since, checked_at, changes}]}}`, one for each account signed in to in Rust. `state` is `waiting` (not read whole yet), `first_look` (nothing was kept of it), `unreadable` (what was kept does not read) or `compared`; only then is `since` the time of the last look and each of `changes` a `{symbol, exchange, product, was, now}` in signed units, as text. Nothing is asked of the broker by this route. |
| `native/accounts/<adapter>/<account>/basket-margin` (**POST**) | Served by `flinttrade-host`: what the broker would block for several orders placed together, with the hedge counted. Same session and scope as the account list. Body `{"orders": [...]}`, each written as for `orders/place`; `quantity` is in units. Nothing is placed, and what the account holds already is not counted. `data` is `{together, apart}` as exact text: `together` is what is blocked for all of them, `apart` the same before the hedge is taken off, or `null` where the broker does not say (Dhan, Groww). At most 20 orders at Upstox and Zerodha, 10 at Dhan, and 20 at Groww, futures and options only. `400 basket_invalid`; `409 basket_margin_unavailable` with a `reason`: `unsupported` (the broker works out one order at a time), `too_many_orders`, `contract_unknown`, `quantity_unit_unproven` (commodities and currency), `sign_in_needed` or what went wrong at the broker. |
| `native/accounts/<adapter>/<account>/funded-shares` (**GET**) | Served by `flinttrade-host`: the shares the broker lends money to buy (product `MTF`). Same session and scope as the account list. `data` is `{as_of, shares: [{exchange, symbol}]}`; `as_of` is the day of the broker's list, which need not be today. Upstox only: `409 funded_shares_unavailable` with the `reason` `unsupported` at another broker, where an order for a share it does not fund comes back refused, and `not_read` until the list is in. What an order would take of the person's own money is `basket-margin`'s answer for it with the product `MTF`. |
| `native/accounts/<adapter>/<account>/mtf-loans` (**GET**) | Served by `flinttrade-host`: an estimate of what the broker has lent on margin-funded shares (product `MTF`) and what a day of it costs, as no broker says either. Same session and scope as the account list. `data` is `{estimate: true, value, own, loan, interest_a_day, rate, positions}`, money as exact text. Each position has `{exchange, symbol, instrument, quantity, average_price, value, own, loan, reason}`: `value` is what was paid, `own` what the broker's margin calculator asks today for buying the same shares at that price, and `loan` the rest. What was asked on the day they were bought may have differed. A figure that cannot be worked out is `null`, never zero, with a `reason` (`price_not_given`, `unsupported`, or what went wrong at the broker), and the account's own figures are then `null` too. `rate` is `{source, read_on}`, the broker's page the interest is from. It is `null` at Kotak Neo, whose rate depends on the plan, and so is `interest_a_day`; where a page leaves open how it counts, the higher cost is used. What has been charged so far is not known, as no broker says when the shares were bought. Groww's API does not show margin-funded shares. `409 mtf_loans_unavailable` with a `reason` when the positions cannot be read. |
| `native/accounts/<adapter>/<account>/approval` (**GET**) | Served by `flinttrade-host`: which shares held the depository lets the broker sell. Same session and scope as the account list. `data` is `{needed, way, pin, shares}`: `needed` is `false` with a DDPI or power of attorney and `null` when the broker does not say; `way` is `page` (Dhan, Zerodha) or `brokers_app` (the broker's API has no way, so the person approves in its own app); `pin` says whether `approval/pin` works; `shares` is `null` or `{rows: [{isin, held, approved}], unread}`. `409 account_approval_unavailable` with a `reason` when it cannot be read. |
| `native/accounts/<adapter>/<account>/approval/pin` (**POST**) | Has the depository (CDSL) send the person their TPIN. Dhan only. Needs an operator session with `admin.accounts.write`, as the next does. FlintTrade never sees the TPIN. |
| `native/accounts/<adapter>/<account>/approval/page` (**POST**) | Body `{"shares": [{"isin", "quantity"}]}`, at most 100. Answers `{"url"}`, the page to open in the person's browser: the broker's own, or `native/accounts/approval/<key>` on this host, which shows the depository's form for five minutes in an origin of its own (a `sandbox` policy). Dhan's form takes no quantity. Nothing is sold. |
| `native/accounts/<adapter>/<account>` (**DELETE**) | Remove a Dhan, Kotak Neo or Upstox account, with the same key and receipt as connect. Any other broker returns `503`. |

Broker-hosted MCP setup catalogue: `broker/mcp` (**GET**). Metadata only; FlintTrade does not proxy MCP tool calls.

### Live prices (`/api/v1/prices/*`, GET; the engine host)

Served by `flinttrade-host` itself, not Flask. The host runs Upstox's market data connection with the official SDK (`upstox-rust`) and the account's access token, which it takes from Flask's private `host-feed-session` route and keeps in memory only: it never reaches the desk, a log or a file. The desk reads FlintTrade's common price model: instruments by FlintTrade's ids (`EXCHANGE:TOKEN`, `NFO:35000`, `NSE_INDEX:Nifty 50`), prices as exact decimal text on their tick, times in IST (`+05:30`). Both routes need the desk's operator session with `admin.accounts.read` that the account's ACL lists: the host forwards the session's headers to Flask before it answers, so the refusals are Flask's (`401`, `403 account_read_unauthorised`, `409 account_read_unsupported` or `account_read_unavailable`); `502` when Flask cannot be reached.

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

### Price recorder (`/api/v1/data/recorder`; the engine host)

Served by `flinttrade-host` itself, not Flask, for the screen the user signed in on: no full session is a 401, an API key a 403 `recorder_screen_only`.

| Route | Purpose |
|---|---|
| `data/recorder` (**GET**) | `{"status": "success", "data": {"enabled", "limit_bytes", "instruments": {"NSE_INDEX:Nifty 50": "last"}, "state", "faults", "received", "written", "waiting", "dropped", "used_bytes", "days": ["2026-12-29"]}}`. `state` is `recording`, `waiting` (no feed is connected), `paused` or `off`. `faults` holds `disk_low`, `limit_reached` or `write_failed`, which pause it, and `pack_failed` or `settings_unreadable`, which don't. The counts are quotes since the start. |
| `data/recorder` (**PUT**) | Changes `enabled`, `limit_bytes` (at least 1,000,000,000) or `instruments` (each with `last`, `greeks` or `depth`, together within one connection); one left out stays. Answers as GET. A value that does not read is a 400 and changes nothing. |
| `data/ticks/status` (**GET**) | The same recorder in the shape Flask answered: `enabled`, `running`, `connected`, `tick_count`, `persisted_tick_count`, `pending_tick_count`, `dropped_tick_count`, `watchlist` and the `*_error` fields. |

### Broker capability metadata (`/api/v1/broker/*`, GET)

Source: `packages/integrations/gateway/src/flinttrade_gateway/capabilities_routes.py`.

| Endpoint | Purpose |
|---|---|
| `broker/capabilities` (**GET**) | Per-broker capability matrix (order types, segments, depth, rate limits), with native connectability, blocker reasons, and static-outbound-IP requirement where catalogued. |
| `broker/recommendations` (**GET**) | Filter broker capability metadata for an operator-selected use case, including display name, connectability, native-connect blocker reasons, and static-outbound-IP requirement. `?use_case=<id>` for one job (for example `low_cost_execution`, `market_depth`); `?brokers=a,b` restricts the response to connected brokers. |

### Service providers and connections (`/ft-api/v1/services/*`)

Source: `packages/core/core/src/flinttrade_core/service_provider_routes.py`,
`service_connection_routes.py`, `service_providers.py`, and
`service_connections.py`.

This is a static, non-invoking control plane. Listing a provider or persisting
a connection does not resolve, probe, authenticate to, or start that provider.

The catalogue is composed at app startup from the AI, historical, and gateway
contributor descriptors. Catalogue `service_kinds` values include
`broker_execution`, `market_data_live`, `market_data_historical`, `news`,
`llm`, `forecast`, `agent_runtime`, `embedding`, and `decision`.

`decision` entries are catalogue providers for place admission, not LLM chat
profiles. Their default evidence scope is offline qualification until a Live
qualification record exists. Listing them does not probe or start the host.

| Endpoint | Purpose |
|---|---|
| `services/providers` (**GET**) | Static provider catalogue, returned as `{"status": "success", "data": {"catalogue_digest": …, "count": …, "providers": […]}}`. Requires `admin.observability.read` on a session JWT; an API-key request with no session token is treated as holding every scope. Returns 503 if the catalogue is unavailable. |
| `services/connections` (**GET**) | List every redacted inert LLM connection. Loopback only. Session JWT with `admin.services.read`, or `X-API-Key` / Bearer API key for GET/HEAD. |
| `services/connections` (**POST**) | Persist one inert LLM connection (`provider_id`, `label`, optional `model`, and provider-dependent `endpoint` / `auth_mode` / `credential`). Authenticated profiles require a supported `auth_mode`; host-based profiles require `endpoint`, while fixed or managed profiles reject endpoint overrides. Unauthenticated profiles reject credentials. Does not call the provider. Session JWT with `admin.services.write` required — an API key cannot mutate. |
| `services/connections/<connection_id>` (**GET**) | One redacted connection by canonical UUID4. Same read auth as the collection. |
| `services/connections/<connection_id>` (**PATCH**) | Update label / model / endpoint / auth_mode (and optional credential rotation). `provider_id` is immutable. Same write auth as create. |
| `services/connections/<connection_id>` (**DELETE**) | Delete one inert connection. Same write auth as create. JSON body must be an empty object. |

Connection reads and writes are loopback-only. Non-loopback peers receive 403
`forbidden` before route dispatch. Mutations require `If-Match` (collection
ETag) and `Idempotency-Key` (UUID4); missing `If-Match` is 428
`connection_revision_required`. Mutation endpoints share a 10-per-minute
limit. Individual redacted connection objects include `schema_version`,
`provider_id`, `connection_id`, `label`, `model`, `endpoint`, `auth_mode`,
`credential_configured`, `created_at`, and `updated_at` — never the secret
material. The collection read wraps those objects in `connections`; a delete
returns only `{"deleted": true}`. Every service-connection-family response is
`Cache-Control: no-store`.

The in-process `BrokerReadPort` (quotes, depth, history, account books, and
related exact reads) is not this HTTP surface and is not terminal UX. Native
HTTP reads other than the account books above stay `409`. Callers use the in-process port, not this HTTP family. See
[ARCHITECTURE.md](ARCHITECTURE.md#broker-reads-versus-gated-writes).

### News (`/api/v1/news`)

Source: `packages/core/core/src/flinttrade_core/operations_routes.py`. The
operations blueprint mounts at `/api/v1`, so the Vite/dev-proxy form is
`/ft-api/api/v1/news`. The terminal News widget calls this route only.

| Endpoint | Purpose |
|---|---|
| `news` (**GET**) | Server-side fetch of the static RSS publisher profiles (MoneyControl, ET Markets, LiveMint). There is no browser-side RSS or CORS-proxy fallback. |

### AI (`/api/v1/advisor*`, `/api/v1/ai/*`, `/api/v1/signals/*`; Vite proxy `/ft-api/api/v1/…`)

Source: `packages/services/ai/`. Blueprints mount at `/api/v1`. GET unless
noted. Advisor Chat uses `/api/v1/advisor` (not `/ai/advisor`). Managed local
inference (`/v1/ai/local-runtime`) is the exception — that blueprint stays
under `/v1`.

| Endpoint | Purpose |
|---|---|
| `advisor/status` (**GET**) | LLM readiness for Chat Connected honesty. `data.source` is `env` (explicit `LLM_PROVIDER`), `stored` (Settings → AI), or `default` (empty→ollama implicit default — not Connected). `configured` is true only for `env` or `stored`. |
| `advisor` (**POST**) | Chat completion. Analysis only — does not place Live or Practice orders. Returns 503 when no explicit LLM is configured. |
| `advisor/stream` (**POST**) | SSE variant of `advisor`. Same body; tokens then `done: true`. |
| `signals/recent` (**GET**) | Recent ML/indicator signals (the live signal source). |
| `ai/sentiment/summary` (**GET**) | Market-wide sentiment summary; neutral when no feed is connected. |
| `ai/sentiment/tickers` (**GET**) | Per-ticker sentiment from news feeds. |
| `ai/regime?symbol=` (**GET**) | ADX/ATR/BB market regime for a symbol (requires connected market data). |
| `sentiment/analyse` (**POST**) | Sentiment for a text snippet or symbol (LLM, rule-based fallback). |
| `ai/refine-strategy` (**POST**) | AI improvement suggestions for a backtested strategy. |
| `rag/query` (**POST**) | Knowledge-base RAG query (when RAG is enabled). |

Managed local inference is controlled through authenticated, localhost-only
routes under `/ft-api/v1/ai/local-runtime`. Runtime and model downloads never
start at boot and require an explicit confirmation payload. Every mutating POST
except `stop` also requires a client-generated `admission_id` matching
`adm_[0-9a-f]{32}`. The status operation echoes that admission ID, so a caller
can retry the same request idempotently and reconcile an HTTP timeout. `stop`
instead accepts only the exact ID of a currently running operation; terminal
operation IDs are rejected. Detailed receipts are size- and count-bounded; IDs
compacted from the detailed journal remain fail-closed in a fixed-size spent-ID
filter. An `indeterminate` receipt means the mutation outcome cannot be proved:
clients must not issue a replacement admission ID. Further mutations remain
blocked until the operator explicitly acknowledges that exact operation and its
original admission ID through `operations/reconcile`. Acknowledgement does not
replay the mutation or change its outcome to success; it records only that the
unknown result was reviewed. The terminal validates every successful status,
model-list and direct-result payload before changing local state, and clears a
pending admission only when a direct receipt has the exact shape required by
that action.

| Endpoint | Purpose |
|---|---|
| `ai/local-runtime/status` (**GET**) | Report the managed release, target and rollback versions, ownership, readiness, integrity, progress and teardown state. |
| `ai/local-runtime/install` (**POST**) | Download, hash-verify and install the pinned Ollama release after confirmation. |
| `ai/local-runtime/update` (**POST**) | Stage the preferred release while stopped, then retain the previously active verified release for rollback. |
| `ai/local-runtime/repair` (**POST**) | Recover invalid version metadata or replace a corrupt managed release while no Ollama listener is active. |
| `ai/local-runtime/rollback` (**POST**) | Rehash and activate the retained previous release while stopped. |
| `ai/local-runtime/uninstall` (**POST**) | Remove recognised managed runtime releases while preserving models and model-trust metadata. |
| `ai/local-runtime/start` · `ai/local-runtime/stop` (**POST**) | Start or stop only the Ollama process owned by this backend. |
| `ai/local-runtime/operations/reconcile` (**POST**) | Explicitly acknowledge one indeterminate receipt using its exact operation and original admission IDs, without replaying it or inferring success. |
| `ai/local-runtime/models` (**GET**) | Return the live bounded model catalogue after reconciling FlintTrade trust metadata. |
| `ai/local-runtime/models/pull` (**POST**) | Download one validated model identifier after confirmation. |
| `ai/local-runtime/models/delete` (**POST**) | Delete one exact unselected model name after confirmation. |
| `ai/local-runtime/models/prune` (**POST**) | Delete only unreferenced `flinttrade/sha256-*:locked` aliases; never walk arbitrary model blobs. |
| `ai/local-runtime/models/digests/accept` (**POST**) | Confirm one exact live digest and create a digest-derived inference alias. |
| `ai/local-runtime/models/digests/reset` (**POST**) | Remove invalid FlintTrade trust metadata without deleting Ollama model data. |

### Practice sandbox (`/ft-api/v1/sandbox/*`)

Practice simulated fills. The session claim for this book is `practice`. Source: `packages/core/data/src/flinttrade_data/sandbox_routes.py`.

| Endpoint | Purpose |
|---|---|
| `sandbox/status` (**GET**) | Combined status: current + initial capital, P&L, trade count. |
| `sandbox/capital` (**GET**) | Full capital state (initial / current / available / used margin). |
| `sandbox/capital/adjust` (**POST**) | Add or remove virtual capital (`{amount}`). |
| `sandbox/positions` · `sandbox/orders` · `sandbox/trades` · `sandbox/pnl` (**GET**) | Book, fill, and P&L reads. Orders are placed through `POST /api/v1/orders/place`. |
| `sandbox/order/<order_id>` (**DELETE** / **PATCH**) | Cancel or modify one pending Practice order. |
| `sandbox/orders/cancel-all` (**POST**) | Cancel every pending Practice order. Does not place. |
| `sandbox/positions/settle-expired` (**POST**) | Settle every Practice option whose expiry day (IST) has passed, from `{"settlement_prices": {"NIFTY": 24510.5}}`. Each option closes at its intrinsic value, `max(0, price - strike)` for a call and `max(0, strike - price)` for a put, so an out-of-the-money option closes at zero. Settlement is cash only, with no estimated charges, and fills are stored with strategy `EXPIRY`. Pending orders on a settled contract are cancelled. An option whose underlying has no price stays open and is listed in `needs_price`. A price that is not a positive number is HTTP 400 and changes nothing. Option rows in `sandbox/positions` carry `expiry_date` and `expired`. A monthly code without a day uses the last Tuesday on NFO and the last Thursday on BFO. |
| `sandbox/reset` (**POST**) | Clear all paper data (returns a backup). |
| `sandbox/exits` (**GET**) | Active Practice exits. `?all=1` adds triggered, closed and removed ones, newest first. |
| `sandbox/exits` (**POST**) | Set or edit a server-side exit. One position: `{"scope": "leg", "symbol", "exchange", "product", "stop", "target", "trail", "ltp"}`. Stop and target are prices; trail is a distance in points from the best price since it was set. Several positions together: `{"scope": "position", "legs": [{"symbol", "exchange", "product"}], "stop", "target", "trail", "marks": {"NSE:INFY": 100.5}}`, in rupees of combined open P&L. Set at least one. Levels are checked against the live price (`ltp` / `marks`, else the last recorded mark). A refusal is HTTP 400 `exit_refused` with one sentence, for example `Stop loss must be below the live price for a long position.` The same position or leg set edits its one active exit in place. When tick capture runs, the instruments are subscribed. |
| `sandbox/exits/<exit_id>` (**DELETE**) | Remove one active exit. A triggered exit is HTTP 400 `Only an active exit can be removed.` |
| `sandbox/exits/marks` (**GET**) | `instruments`: what the resting orders and active exits need prices for. |
| `sandbox/exits/marks` (**POST**) | `{"marks": {"EXCHANGE:SYMBOL": price}}` from the open terminal. Only instruments a resting order or an active exit watches are used. A resting order fills only while its market is open; exits are checked at any time. Returns `filled_order_ids` and `exit_order_ids`. |
| `sandbox/export` (**GET**) · `sandbox/import` (**POST**) | Export sandbox state, or restore it. Restore requires a Practice session JWT. Any other session, including an API key, is HTTP 403 `Restore is available in Practice Mode only.` Restored fills are stored with strategy `Restored from backup`. They are not sent to a broker and do not re-enter the order path. The desk shows a **Restored** tag whose tooltip is `Restored from backup. Not sent to a broker or checked by the decision model.` the decision model, strategy, benchmark, and training readers omit them. P&L still counts them. Performance shows `Excludes 1 restored fill` or `Excludes N restored fills`, and hides that line when the count is 0. |

### Strategies (`/api/v1/strategies/*`; Vite proxy `/ft-api/api/v1/strategies/*`)

Source: `packages/services/engine/src/flinttrade_engine/strategy_routes.py`.
The blueprint mounts at `/api/v1/strategies`. Backed by the
`STRATEGY_RUNNER` + `CRON_SCHEDULER` wired at app creation.

| Endpoint | Purpose |
|---|---|
| `strategies` (**GET**) | List uploaded user strategies (engine runner). Lab also lists the same runner via `GET /api/v1/backtest/strategies/uploaded`. There is no `/api/v1/strategies/uploaded` route. |
| `strategies/upload` (**POST**) | Upload + validate a strategy. |
| `strategies/<id>/start` · `…/stop` (**POST**) | Start / stop a running strategy. |
| `strategies/<id>/logs` (**GET**) | Tail a strategy's logs. |
| `strategies/<id>/schedule` (**POST**) · `strategies/scheduled` (**GET**) | Cron-schedule a strategy. |

### Scan alerts (`/ft-api/v1/scan-alerts/*`)

Source: `packages/services/automation/src/flinttrade_automation/scan_alert_routes.py`.
A scan alert is a saved scan that `scan_alert_job` runs while its exchange is
open, and that sends a desktop notification when a symbol starts to match. It
reads live data only, so nothing runs without a connected broker. A scan alert
never places, changes or cancels an order. The React terminal has no screen for
these routes; the native desk's Automation window makes and changes them.
Without Python the host answers the same routes (`crates/host/src/automation`).
It tells through `automation/notices` in place of the desktop, reads daily bars
without a broker, and adds to each alert what its last run since the host
started came to: `checked`, `matched` and `problem` (null when nothing went
wrong). Bars shorter than a day take at most 50 symbols. A changed alert runs at
the next look, and a run ends when Upstox asks for patience for too long.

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

### Evaluation reads (`/api/v1/backtest/*`, GET only)

Source: `packages/core/core/src/flinttrade_core/backtest_routes.py` and
`evaluation_reads.py`. These read and never write. They take the same check
as `GET /api/v1/backtest/experiments/<identity>`: a loopback caller, an
allowed origin, and a full operator session JWT with `admin.services.read`.
An API key is refused with HTTP 403 `operator_session_required`, and any
other method is HTTP 403 `operation_forbidden`. Responses use
`Cache-Control: no-store`. When the model-run services are not installed
the routes answer HTTP 503 and serve nothing.

Lists take `limit` (default 20, at most 100) and `offset` (default 0) and
return `total`, `limit` and `offset` beside the rows. A `limit` or `offset`
that is not an integer is HTTP 400 `limit must be an integer` or
`offset must be an integer`. Amounts are decimal strings. Times are ISO-8601
in IST with `+05:30`.

| Endpoint | Purpose |
|---|---|
| `backtest/experiments` | Experiments (model runs), newest first, as small summaries: producer, role, strategy, model, run, instrument, interval, dates, `initial_capital`, data source and provenance, trial count, and the newest trial's id and status. A record is listed only when the single-record read would serve it to the same operator: the run's `evaluation.read` access, or the current data scope for a run-less history read. Experiments and trials carry no timestamps, so none is returned. |
| `backtest/adoptions` | Adoptions, newest first: run, role, candidate, kind, expected generation, status, last phase and reason. A record is listed only when the run's `adoption.get` access allows it. With no adoption yet the list is empty, and the adoption database is not created. |
| `backtest/evaluation/retraining` | Signal-model retraining attempts the engine holds in memory since it started (at most `max_history`), newest first: time, instrument, train and test accuracy, accepted, reason, duration and drift. Older attempts are only in `signal_retrain_log.jsonl` beside the models, which this route does not read. HTTP 503 when retraining is not wired. |
| `backtest/evaluation/model-files` | Each saved `*.joblib` model and retrained `signal_model_*.bundle` in the model folders, by file name: whether `<name>.onnx` and `<name>.manifest.json` are beside it, and `manifest_check` `ok`, `missing` or `invalid` with a `reason` (`schema`, `name`, `kind`, `input`, `output`, `onnx_sha256`, `onnx_missing`, `onnx_sha256_mismatch`, `not_json`, `too_large`, `unreadable`). An `ok` manifest also gives the model kind, feature count and labels. Temporary copies, hidden files and links are skipped; no path is returned. |
| `backtest/evaluation/live-qualification` | The Live qualification record the decision model's qualification owner holds: whether a suite is configured, its case count and lifetime, the retained record's revisions, and whether it has expired. It does not re-check the record against the running model, because that check retires stale evidence. Whether Live is admitted now is `decision_model_live_qualified` on `GET /api/v1/ping`. |

Walk-forward results are not listed: `POST /v1/backtest/walkforward` returns
its result and stores nothing.

### Trade journal (`/ft-api/api/v1/trades/*`)

Source: `packages/core/core/src/flinttrade_core/operations_routes.py`. The
journal reads recorded executions from the shared DuckDB store. A successful
order submission is **not** a fill: manual, webhook and autonomous-agent
acknowledgements retain their submission audit events but do not insert the
requested price and quantity as an executed trade. Authoritative native fill
ingestion is not connected to this store yet, so new live submissions do not
populate the execution journal. Existing rows are retained unchanged; older
submission-derived rows are not retroactively verified as fills. Practice fills
remain owned by the local sandbox, and the journal reads them from there on
each request, so fills made since the last reset are all listed. They carry
`mode` `practice` and strategy names as stored; a closing fill also carries its
entry, its exit and its P&L before charges, and an opening fill has no `pnl`. A
session with Live unlocked does not receive them. Live P&L is computed client-side in the MTM
Monitor widget from real positions.

| Endpoint | Purpose |
|---|---|
| `trades/journal` (**GET**) | Recorded trades. No params → today; `start_date`+`end_date` → history window across all strategies; `+strategy` → that strategy only. `limit` defaults to 100 and caps at 1000 (oldest-first). `data.total` is the untruncated match count. Rows are keyed `timestamp` (ISO, IST), with `symbol`, `action`, `quantity`, `price`, `pnl`, `strategy`, `orderid`. Where no Python runs, the engine host answers this: `mode=practice` gives the Practice account's trades and `mode=live` those made at the brokers, each with its `account`; left out, it follows the session. It answers `GET` and `PUT journal/notes/<date>` too, and nothing else of the journal. |
| `journal/charges?account=<adapter/account>&start_date=<day>&end_date=<day>` (**GET**) | Served by `flinttrade-host`: what the broker says it charged on at most 366 days, beside the journal's own estimates. `data.segments` has one row for each of `shares`, `futures_options`, `commodities` and `currency` with a charge or a trade: `charged` (`total`, `brokerage`, `gst`, `stt`, `stamp_duty`, `exchange`, `clearing`, `ipft`, `sebi`, `depository`, `others`), `estimated` for the trades FlintTrade kept of that account (`null` when it has none), how many `trades` that is, and for how many of them no charge could be worked out (`not_estimated`). `data.total` adds them up, and `data.unread` names the segments the broker gave no answer for. Amounts are exact text in rupees. Only Upstox gives this (`404 no_charges` for others). `400 charges_invalid`, `409 charges_sign_in_needed`, `429 charges_busy`, `502 charges_unavailable`. |

### Safety (`/api/v1/safety/*`)

Source: `packages/core/core/src/flinttrade_core/operations_routes.py`.
The operations blueprint mounts at `/api/v1`, so the Vite/dev-proxy form is
`/ft-api/api/v1/safety/…` and a direct backend call is
`http://<host>:5100/api/v1/safety/…`. These are not under `/v1/`.

| Endpoint | Purpose |
|---|---|
| `safety/config` (**GET** / **POST**) | Read or update local safety parameters and the current kill-switch / Layer 4 pause state. |
| `safety/l4` (**DELETE**) | Clear one account's latched Layer 4 daily-loss pause or hard stop. Requires both `broker` and `account_id` (query string or JSON body); the backend builds the exact selector `{broker}:{account_id}`. A PIN-unlocked Live JWT is required, and that selector must be in the operator's account ACL. Missing selector → 400 `"L4 reset requires an exact account selector"`; unauthorised selector → 403. Does not activate or reset Layer 5. |
| `safety/kill-switch` (**GET**) | The kill switch, one for Practice and Live: `is_active`, `readable`, `closing`, `reason`, `pressed_ms`, what `practice` still holds, whether the Live accounts closed with it are flat (`live_closed`: null when Live had no part) and what turning it off needs (`reset_needs`: `pin`, `live` or null). Answered only with the Rust order routes on. |
| `safety/kill-switch` (**POST**) | Latch Layer 5. Body `{ "reason": "…" }`. Cancels open orders and requests supported flatten. With the Rust order routes on, any signed-in session may send it, and `"action": "stop"` only refuses new orders while `"close"` (the default) also closes everything: Live and Practice from a Live session, Practice alone from a Practice one. `207` says something is still open. The Python engine refuses `"stop"` with 400. |
| `safety/kill-switch` (**DELETE**) | Reset Layer 5 after emergency actions complete. Incomplete flatten keeps the latch. With the Rust order routes on, a switch that closed no Live account is turned off with `{ "pin": "…" }` from a signed-in screen, or with none when no PIN is set (`403 reset_screen_only`, `401 pin_wrong`); one that did needs the unlocked Live mode (`reset_needs_live`). An API key is always refused (`reset_screen_only`). |
| `safety/limits` (**GET**) | The order limits in force, what each may be, and the Practice account's day against the two loss steps: `limits`, `changed_ms`, `ranges`, `practice_day`, and `paused_accounts`, the Live accounts that take no new order. Answered only with the Rust order routes on. `503 order_limits_unavailable` when they cannot be read. |
| `safety/limits` (**PUT**) | Change the limits named in `{ "pin": "…", "limits": { "lots_per_order": 4 } }`; answers as the GET does. Only from a signed-in screen (`403 limits_screen_only` for an API key or in-process caller) and only with the PIN: `401 pin_wrong`, `409 pin_not_set`, `429 pin_tries`, `503 pin_unavailable`. `400` names a limit that is unknown or outside its range. |
| `safety/account-pauses` (**PUT**) | Pause new Live orders on one account, `{ "account": "upstox:…", "paused": true }`, or let them in again with `"paused": false` and the `pin`. Answers as `safety/limits` does, with its refusals. Only from a signed-in screen. `400 account_pause_invalid` when the account or the choice is missing. Exits and cancels still go. |
| `safety/ai-permission` (**GET**) | AI's Live permission: `permission` (the `ai`, `codex` or `studio`, the `broker` and `account_id`, the last day `until`, `given_ms` and whether it is `in_force`; null when no AI has one), the `history` of the newest 50 changes (`event` `given`, `stopped` or `kill_switch`, the `ai`, `broker`, `account_id`, `until`, `at_ms` and `by`; `at_ms` null and `by` empty for a kill switch pressed in another program; `history` null when it can't be read), the engine's day `today` and the `latest` last day one may be given for. Answered only with the Rust order routes on. |
| `safety/ai-permission` (**PUT**) | Let one AI trade Live on one account: `{ "pin": "…", "ai": "codex", "broker": "upstox", "account_id": "…", "until": "2026-12-31" }`, in place of any other. Answers as the GET does. Only from a signed-in screen (`403 ai_permission_screen_only`) and only with the PIN, whose refusals are those of `safety/limits`. `400 ai_permission_invalid` names what is wrong; `409 kill_switch_active` while the switch is on. |
| `safety/ai-permission` (**DELETE**) | End it at once. Any signed-in session may, with no PIN. |
| `safety/shadow` (**GET**) | Read the observe-only Rust safety shadow: totals since the first shadowed order, per-mode totals (`live`, `practice`), daily counters (`checked`, `agreed`, `mismatched`, `errored`) for the last `days` days (default 14, at most 60) and the latest `latest` disagreements and errors (default 20, at most 200), each with the IST time, mode, order fingerprint (contract, side, quantity, price; the account selector only as a 12-character hash), both decisions and the inputs the Rust check read. Requires an authenticated session with `admin.observability.read`. 503 when no shadow is bound; 400 for an out-of-range query. Read-only: the shadow never changes an order's outcome. |

### One stop for a group (`/api/v1/group-stops`)

Source: `crates/engine/src/group_stops.rs`. Answered only with the Rust order
routes on. Practice only: a Live session is refused with `403
group_stop_practice_only`, and an API key or an agent with `403 person_only`,
except to read. `503 group_stops_unavailable` when they can't be read or saved.

| Endpoint | Purpose |
|---|---|
| `group-stops` (**GET**) | `groups`, the first set first. Each has its `id`, `name`, `loss` and `profit` (rupees; null when not set), `pnl` (made together, before charges; null while a leg has no price of today or its market is shut), `set_ms`, and its `state`: `watching`, `waiting_for_prices`, `closing`, `not_closed` (still trying after a minute), `closed`, or `ended` (its positions were closed another way). `reason` (`loss` or `profit`), `reached_pnl` and `reached_ms` say when the stop was reached, `finished_ms` when nothing was left. `legs`: `exchange`, `symbol`, `product`, `quantity` (below 0 when sold, 0 once closed), `average`, `price` and `needs_price` (no price young enough to close at). A finished group is forgotten the next day. |
| `group-stops` (**POST**) | Set one on 1 to 20 open positions: `{ "name": "…", "legs": [{ "exchange": "NFO", "symbol": "…", "product": "NRML" }], "loss": "2500", "profit": "4000" }`, with a loss, a profit or both. `201` with the group. `400 group_stop_empty`, `group_stop_amount` or `group_stop_legs`; `409 group_stop_not_held`, `group_stop_in_another` or `group_stop_reached` (it would close at once). |
| `group-stops/{id}` (**PUT**) | Set both amounts again: `{ "loss": "2000", "profit": null }`. `409 group_stop_over` once it is closing. |
| `group-stops/{id}` (**DELETE**) | Take it off, also while it closes; what is still open stays open. `404 group_stop_not_found`. |

### Where a position closes by itself (`/api/v1/position-exits`)

Source: `crates/engine/src/position_exits.rs`. Answered only with the Rust order
routes on. Practice only: a Live session is refused with `403
position_exit_practice_only`, and an API key or an agent with `403 person_only`,
except to read. `503 position_exits_unavailable` when they can't be read or
saved.

| Endpoint | Purpose |
|---|---|
| `position-exits` (**GET**) | `exits`, the first set first. Each has its `id`, `exchange`, `symbol`, `product`, `bought`, `quantity` (units it closes; null for the whole position), `open` (units open now, below 0 when sold), `average`, `price`, `needs_price` (no price young enough to close at), `stop`, `target`, `at_ms` (null when not set), `set_ms`, and its `state`: `waiting_for_entry`, `watching`, `waiting_for_prices`, `closing`, `not_closed` (still trying after a minute), `closed`, or `ended` (the position was closed another way). One sent with an order also has `entry`, the order's id until it fills, and `stop_gap` and `target_gap`. `reason` (`stop`, `target` or `time`), `reached_price` and `reached_ms` say what was reached, `finished_ms` when it was over. A finished exit is forgotten the next day. |
| `position-exits` (**POST**) | Set one on an open position: `{ "exchange": "NFO", "symbol": "…", "product": "NRML", "quantity": 75, "stop": "95", "target": "140", "time": "15:10" }`, with a stop, a target, a time or several. Without `quantity` it is the whole position, which has one such exit; a part has up to 20. `time` is the next moment the clock says so while the contract's market is open, and for an intraday position later today, before its square-off. `201` with the exit. `400 position_exit_empty`, `position_exit_price`, `position_exit_order`, `position_exit_time` or `position_exit_quantity`; `409 position_exit_not_held`, `position_exit_exists`, `position_exit_many` or `position_exit_reached` (it would close at once). |
| `position-exits/{id}` (**PUT**) | Set all three again: `{ "stop": "98", "target": null, "time": null }`. `409 position_exit_over` once it is closing, `position_exit_waiting` while its order has not filled. |
| `position-exits/{id}` (**DELETE**) | Take it off, also while it closes; what is still open stays open. `404 position_exit_not_found`. |

With the Rust order routes on, `POST /api/v1/orders/bracket` works in Practice
too: `{ "entry": { … }, "stoploss": "95", "target": "140" }`. In place of a
price, `stop_gap` and `target_gap` say how far from the entry's own fill each
is. The engine watches both once the entry has filled. The answer is that of
`orders/place` with `exit`, as listed above; `exit` is null for an order that
closes a position, which is placed without them. `400 exit_wrong_side` or
`exit_twice`, `422 trailing_unsupported`.

### Saved strategies (`/api/v1/strategy-files`)

Source: `crates/engine/src/strategies.rs`. Answered only with the Rust order
routes on, for a signed-in session. Saving a strategy never starts it. Every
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

Source: `crates/host/src/strategy_tests.rs`. Tests a strategy on past candles,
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

### Morning brief (`/api/v1/brief`)

Source: `crates/host/src/brief.rs`. An AI model of the user's choice reads the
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

In an install without Python the host answers these itself (see
[AGENT_HARNESS.md](AGENT_HARNESS.md#the-agent-of-an-install-without-python)).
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

Source: `crates/host/src/ai_models.rs`, in an install without Python. The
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

### Strategy runs (`/api/v1/strategy-runs`)

Source: `crates/host/src/strategy_runs.rs`. Starts and stops saved strategies on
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

Source: `crates/host/src/overnight.rs`. While the markets are closed, tests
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

### Cron / Schedules (`/api/v1/cron/*`)

Source: `packages/core/core/src/flinttrade_core/operations_routes.py`.
The operations blueprint mounts at `/api/v1`, so the Vite/dev-proxy form is
`/ft-api/api/v1/cron/…` and a direct backend call is
`http://<host>:5100/api/v1/cron/…`. These are not under `/v1/`.

| Endpoint | Purpose |
|---|---|
| `cron/jobs` (**GET**) | List registered cron jobs with status (`name`, `description`, `trigger_type`, `status`, `last_run`, `run_count`, `error_count`). |
| `cron/jobs/<name>/pause` (**POST**) | Pause a job by name. Sample-data writes (JWT `mode` claim or `X-FlintTrade-Mode: explore`) return HTTP 403 with `code: "mode_blocked"`. Operators see example data, not a Mode in the menu. Practice and Live are not blocked by this gate. CronManager missing → 503 (`CronManager not available`). Unknown name → 404 (`Job '<name>' not found`). |
| `cron/jobs/<name>/resume` (**POST**) | Resume a paused job by name. Same sample-data `mode_blocked` gate, 503, and 404 as pause. |

Without Python the host answers these three itself, with four jobs of its own
(`scan_alert_job`, `post_market_analysis`, `square_off_warning_job`,
`health_check_job`). Each row also has `problem`, what went wrong with the last
run or null, and a pause outlives a restart.

### Automation without Python (`/api/v1/automation`)

Source: `crates/host/src/automation`. Served by the host alone, for a signed-in
session; with Python behind it these paths are Flask's, which has none of them.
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

### Telegram (`/api/v1/telegram`)

| Endpoint | Purpose |
|---|---|
| `telegram` (**POST**) | Send a Telegram test message. Body requires `message`. Optional one-shot `bot_token` and `chat_id` are accepted together and are never persisted. Otherwise the route uses env/workspace bot config; disabled config → 400. Send failure → 502. Sample-data sends (JWT `mode` claim or `X-FlintTrade-Mode: explore`) return HTTP 403 with `code: "mode_blocked"`. The desk helper is `Telegram tests are blocked for Example. Switch to Practice or Live with Telegram configured to send a real test.` |

### Ditto (`/api/v1/ditto/*`)

Source: `packages/core/core/src/flinttrade_core/operations_routes.py`.
The operations blueprint mounts at `/api/v1`, so the Vite/dev-proxy form is
`/ft-api/api/v1/ditto/…` and a direct backend call is
`http://<host>:5100/api/v1/ditto/…`.

Native copy trading is unavailable pending its native safety design. Linking
returns 501; the default factory creates no copy runtime. Runtime operations
return 503 after their authentication, body and mode checks. These routes do
not enable a broker bridge or Live mirroring.

| Endpoint | Contract |
|---|---|
| `ditto/accounts` (**GET**) | Read non-secret native copy-account references, including both `adapter_id` and `account_id`. |
| `ditto/accounts` (**POST**) | Account linking unavailable (501). |
| `ditto/accounts/<adapter_id>/<account_id>/enable` · `…/disable` (**POST**) | Session-authenticated account metadata only. Select the exact native broker/account pair. Disable drains any participating runtime generation before changing metadata; a failed drain returns 503. These routes do not start copying or place orders. |
| `ditto/accounts/<adapter_id>/<account_id>` (**DELETE**) | Requires a session; native account HTTP mutations remain unavailable (503) by default. |
| `ditto/mirror/status` (**GET**) | Runtime unavailable (503). |
| `ditto/mirror/start` (**POST**) | Requires a complete body, Live session and PIN; runtime unavailable (503). Example is refused (403). |
| `ditto/mirror/stop` (**POST**) | Requires a session; runtime unavailable (503). |
| `ditto/risk` (**GET**) | Runtime unavailable (503). |
| `ditto/kill-all` (**POST**) | Requires a Live session; runtime unavailable (503). Example is refused (403). |

Legacy account-only metadata routes accept only an unambiguous account ID.
If two native brokers share that ID, they return HTTP 400
`account_selector_required` and change neither account. An explicit adapter never
falls back to an account at another broker; malformed selectors return HTTP 400
`account_selector_invalid`.

### Auth (`/ft-api/v1/auth/*`)

JWT-based. Source: `packages/core/core/src/flinttrade_core/auth_routes.py`.

| Endpoint | Purpose |
|---|---|
| `GET auth/status` | First-run probe. Returns `is_setup`, `is_locked`, `has_pin`, and `totp_enabled`. `data.migration_blocked` is `two_operators` when more than one operator account is present, and null otherwise. |
| `GET /api/v1/operator/status` | Authenticated operator status document. Session required (or an API key, which does not select an operator). `GET auth/status` stays the public first-run probe. The field list is under Monitoring. |
| `POST auth/setup` | First-run enrolment (Create operator). Body `{ "username", "email", "password", "pin"? }`. The server generates TOTP and returns `totp_uri`, backup codes, and a setup-session JWT (`setup_session`) with `mode` `practice`. That token is a Practice session. It is what `POST auth/setup/vault` accepts. Authenticator enrolment is optional for example data and Practice; Live still needs a confirmed authenticator plus PIN. It does not accept a caller-supplied TOTP secret. A second create, including one that overlaps the first, raises `Account already set up` in the account service. The route answers HTTP 409 with `code: "operator_exists"` and message `Request conflicts with the current state`. The setup screen maps that code to **This machine already has an operator. Sign in to finish setup.** A 409 without `operator_exists` keeps the generic message. |
| `POST auth/setup/resume` | Public. A reload mid-setup drops the setup-session JWT that lived only in the browser tab, so this proves the password and mints a setup-session JWT again. It mints a Practice setup session, the same as `POST /v1/auth/setup` (`setup_session` true, Live not unlocked). Body `{ "password", "totp_code"? }`. Once an authenticator is enrolled, that code is required as well. No operator yet is HTTP 409 `Create an operator before continuing setup.` A finished setup is HTTP 409 `Setup is already complete. Sign in.` A wrong password is HTTP 401 `Invalid credentials.` It does not require a session that is already in the browser. |
| `POST auth/setup/vault` | Open the credential vault during first-run Setup. Requires the account-create setup-session JWT. Daily-login tokens are rejected. Body `{ "master_password" }` (at least 8 characters when the vault file is missing). Persists the secret when it is missing and leaves an existing secret untouched. Success is `{ "opened": true, "already_present": bool }` under `data`. The response never returns the secret. |
| `POST auth/setup/complete` | Session-bound. Records that first-run setup has finished. Requires the operator's session JWT; the setup-session JWT qualifies, and an API key does not. The operator must already exist and the vault must be open. Success is `{ "setup_finished": true }` under `data`. A missing session is HTTP 401 `Sign in to continue setup.` |
| `POST auth/setup/reset` | Wipe local enrolment so Setup can run again. Before authenticator enrolment, the account-create setup JWT can start over with an empty body, and a session plus the password can wipe the account. Once an authenticator is enrolled, recovery requires an active session, the password, and the current authenticator code (`totp_code`). An API key is not a session. A signed-out request on a finished account changes nothing. When an authenticator is enrolled the response is HTTP 403 `Sign in to reset this account. You'll need your password and authenticator code.` Otherwise it is HTTP 401 `Sign in to reset this account. You'll need your password.` The body includes `authenticator_enrolled`. A successful wipe bumps the account epoch, so other session tokens stop working. |
| `POST auth/setup/regenerate-2fa` | Rotate the login TOTP secret and clear `totp_enabled` until a live code is confirmed again. Before enrolment, a session and the password are enough. Once an authenticator is enrolled, the current authenticator code is required as well. A signed-out request on a finished account returns the same sign-in message as reset and changes nothing. |
| `POST auth/login` | Sign in with password (argon2id-hashed). `totp_code` (or a backup code) is required only after authenticator enrolment (`totp_enabled`). Issues a Practice JWT (`mode` `practice`). A fresh login opens Practice. When `migration_blocked` is `two_operators`, this returns HTTP 409 with message `FlintTrade couldn't finish updating.` and does not issue a token. |
| `POST auth/totp/enable` | Confirm optional authenticator enrolment. Session-bound. Body `{ "totp_code" }`. Sets `totp_enabled`; later logins then require a TOTP or backup code. |
| `POST auth/pin` | Quick Unlock with the 6-digit PIN. Requires an existing session JWT. Body `{ "pin" }`. Reopens the Mode already on that session and never changes it. Practice stays Practice. An Example (sample-data) session stays that session. A session that is already Live stays Live and keeps the authenticator enrolment check (403 `totp_required` until enrolled). Connected (read) is a broker status, not a session Mode. A successful unlock revokes the presented session and returns a new token. The previous token stops working. There is no `/auth/me`. |
| `POST auth/live` | Explicit Live switch, and the only route that enters Live. Requires an existing session JWT. Body `{ "pin" }`. Requires authenticator enrolment and mints a Live JWT with `live_mode_unlocked=true`, after revoking the presented session. Refuses 403 `totp_required` until the authenticator is enabled. Where no Python runs it also refuses 409 `risk_notice_needed` until the risk notice is accepted once: send `risk_notice` (the notice's date) and `undertaking_signed` (`true` or `false`) with the PIN. Refuses 403 `mode_switch_screen_only` for the REST API key or in-process automation, before the PIN is read (see [Mode system](#5-mode-system)). |
| `POST auth/pin/set` | Set or change the PIN (password re-confirm). Requires an existing session JWT. Does not change Mode. |
| `POST auth/mode` | **Downgrade only** to `practice`. Requires an existing session JWT. A body of `{ "mode": "practice" }` issues a fresh JWT and revokes the old `jti`. Any other value, including `explore`, `live`, and a missing `mode`, returns HTTP 400 before the current session is revoked. The body is `{ "status": "error", "message": "Only a downgrade to practice is allowed here. Switch to Live via POST /v1/auth/live with PIN verification." }` with no `code`. Live is entered only through `POST /v1/auth/live`. Refuses 403 `mode_switch_screen_only` for the REST API key or in-process automation, before anything is read or revoked. |
| `POST auth/logout` | Revoke the current JWT by `jti`. Requires an existing session JWT. |
| `POST auth/forgot-password` | JWT-token email reset. Body `{ "email" }`. Reads Flask-Mail `MAIL` from the Flask app config. A normal backend start never assigns `MAIL` (only tests inject it), so this returns 503 (`Email service not configured.`) on a stock process. SMTP/SES env vars do not enable this pair. Missing email → 400. When `MAIL` is injected and `email` is present, always returns 200 (`If the email is registered, a reset link has been sent.`) so the address is not enumerated. Rate-limited to 3 requests per hour per client. |
| `POST auth/reset-password` | Consume a reset JWT from `forgot-password`. Body `{ "token", "new_password" }`. The token lasts 1 hour. Password minimum 8 characters. Missing fields or an invalid / expired token → 400. Rate-limited to 5 requests per minute per client. A stock backend never issues these tokens because `forgot-password` stays 503. |
| `POST auth/forgot-password-otp` | Welcome **Forgot your password?** path. Body `{ "email" }`. Sends a 6-digit OTP via `EmailTransport` (Amazon SES is tried first when `AWS_SES_REGION` or `AWS_DEFAULT_REGION` is set, then SMTP). Missing email → 400. When `email` is present, always returns 200 (`If the email is registered, a reset OTP has been sent.`) unless the per-email cap is hit (3 OTP requests per hour → 429). Also limited to 5 requests per minute per client. |
| `POST auth/reset-password-otp` | Welcome path. Body `{ "email", "otp", "new_password" }`. The OTP is 6 digits with a 10-minute TTL. Password minimum 8 characters. Missing fields or an invalid / expired OTP → 400. Rate-limited to 10 requests per minute per client. |

Welcome's **Forgot your password?** uses the OTP pair (`forgot-password-otp` /
`reset-password-otp`). The JWT-token pair (`forgot-password` /
`reset-password`) is present in the handler but is not a working operator
path until something injects Flask-Mail `MAIL`; SMTP/SES configure
`EmailTransport` only.

### Execution sessions (`/api/v1/execution-sessions`)

Loopback only, with an origin check. Responses use `Cache-Control: no-store`.
GET needs `admin.accounts.read`. Other methods need `admin.accounts.write`.

| Route | What it does |
|---|---|
| `GET /api/v1/execution-sessions` | List runs for the caller. |
| `POST /api/v1/execution-sessions` | Body is exactly `run_id`, `kind`, and `config`. Creates account `paper:run:<run_id>` with environment `paper` and returns HTTP 201. A Testing run uses that account id. It is an API identifier, not a Mode name. Any other set of fields is HTTP 400 `exact_session_fields_required`. |
| `GET /api/v1/execution-sessions/<run_id>` | Read that run. |
| `POST /api/v1/execution-sessions/<run_id>/start`, `…/rearm`, `…/close` | Body is exactly `account`, `environment`, and `expected_generation`. HTTP 202. |
| `POST /api/v1/execution-sessions/<run_id>/stop` | Same body. HTTP 200. |

An unknown operation is HTTP 404 `unknown_session_operation`. A control body
with any other fields is HTTP 400 `exact_session_target_required`. A refused
scope or generation is HTTP 409 `execution_scope_or_generation_refused`. A
grant on `…/autonomy/grant` or `…/autonomy-v2/grant` that would outlast the
signed-in session is HTTP 409 `session_expires_soon` with message
`Not started. Session ends at 08:00 IST. Sign in again to continue.` If
the owner cannot be read, the response is HTTP 503
`execution_owner_unavailable` with message
`Read the exact run; never replay an uncertain command.`

### Protection grants (`/api/v1/protection`)

Loopback operator session, with both `admin.accounts.read` and
`admin.accounts.write`. Responses use `Cache-Control: no-store`.

| Route | What it does |
|---|---|
| `POST /api/v1/protection/grants` | Body is exactly `run_id`, `expected_revision`, and `policy`. HTTP 201. |
| `GET /api/v1/protection/grants/<run_id>` | Read that grant. |
| `POST /api/v1/protection/grants/<run_id>/revoke` | Body is exactly `expected_revision`. HTTP 200. |

An invalid body is HTTP 400 `protection_request_invalid`. An operator error
is HTTP 403. Custody that cannot be read is HTTP 503
`protection_custody_unavailable`.

### Practice price feed (`/api/v1/practice/exit-feed`)

Lets the server read live prices for resting Practice orders and Practice exits
while no terminal is open.
Same operator check as protection grants: a loopback full operator session
with `admin.accounts.read` and `admin.accounts.write`. Responses use
`Cache-Control: no-store`. The grant is reads only and never places a broker
order.

| Route | What it does |
|---|---|
| `GET /api/v1/practice/exit-feed` | Read the grant: `revision`, `active`, `policy`, `reads`, `revoked`, `last_read_at`, `last_error`. |
| `POST /api/v1/practice/exit-feed` | Body is exactly `expected_revision` and `policy`. `policy` is exactly `selector` (`adapter:account`), `valid_until` (epoch seconds, at most 24 hours ahead), `max_reads` (1 to 100,000) and `interval_seconds` (1 to 60). HTTP 201. |
| `POST /api/v1/practice/exit-feed/revoke` | Body is exactly `expected_revision`. HTTP 200. |

While the grant is current, the server reads the quote of every instrument an
active Practice exit or resting Practice order watches through an exact read port on that account, during
market hours only. Each read spends one of `max_reads`, is audited as
`PRACTICE_EXIT_QUOTE`, and is revoked before the price is used. The grant ends
at `valid_until`, when the reads run out, when it is revoked, or when the
account's session or credentials change. Errors carry `code` and a `message`
sentence: HTTP 403 `exit_feed_operator_required`, HTTP 400
`exit_feed_policy_invalid` or `exit_feed_revision_changed`, HTTP 503
`exit_feed_unavailable`.

### Diagnostics, incidents, and datasets

| Route | What it does |
|---|---|
| `GET /api/v1/system/diagnostics` | Scope `admin.health.read`. Body is `status: success` and `data` from the diagnostics snapshot. `Cache-Control: no-store`. |
| `GET /api/v1/system/incidents` | Scope `admin.health.read`. Query `limit` (default 50) and optional `before`. |
| `GET /api/v1/system/incidents/deliveries/<delivery>` | Scope `admin.health.read`. |
| `GET /api/v1/system/incidents/channels/<channel>` | Scope `admin.services.read`. |
| `PUT /api/v1/system/incidents/channels/<channel>` | Scope `admin.services.write`. Body has boolean `enabled`. When enabled, it also has `recipient` and `provider`. |
| `POST /api/v1/system/incidents/deliveries/<delivery>/<action>` | Scope `admin.observability.run`. `claim`, `receipt` with body exactly `claim` and `state`, or another delivery action. |
| `GET /api/v1/data/datasets` | Signed-in session. `Cache-Control: no-store`. HTTP 401 `operator_session_required`, HTTP 403 `data_scope_unavailable`, HTTP 503 `history_store_unavailable`. |

An incident conflict is HTTP 409. Incident storage that cannot be read is
HTTP 503 `incident_storage_unavailable`. A bad incident body is HTTP 400
`invalid_incident_request`. An authority change uses
`error: incident_authority_changed`.

### Knowledge and learning (`/v1/knowledge`, `/v1/learning`)

Loopback operator session. Responses use `Cache-Control: no-store`. From
outside the process these are `/ft-api/v1/knowledge` and
`/ft-api/v1/learning`.

| Route | What it does |
|---|---|
| `GET /v1/knowledge/skills` and `GET /v1/knowledge/skills/<name>` | Catalogue, or one skill. |
| `GET /v1/knowledge/versions/<identifier>` | One version. |
| `POST /v1/knowledge/versions/<identifier>/retire` | Body is exactly `reason`. |
| `POST /v1/learning/permissions/preview` | Body is exactly `scope`, `recipient`, `purpose`, `operations`, `valid_from`, `valid_until`, `limits`, `max_rows`, `max_trials`, `retention`, `derivatives`, `objective`, `rights`, and `supersedes`. Returns a confirmation token. `expires_in_seconds` is 300. |
| `POST /v1/learning/permissions/grants` | The preview fields plus `confirmation`. The token is consumed once. |
| `GET /v1/learning/permissions/grants/<id>` | Read a grant. |
| `POST /v1/learning/permissions/grants/<id>/revoke` | Empty body. |
| `GET /v1/learning/permissions/grants/<id>/manifests/<batch_id>` | Manifest for that grant. |
| `GET /v1/learning/permissions/receipts/<attempt_id>` | Receipt. |

### Monitoring And Observability

GET endpoints. Source: `packages/core/core/src/flinttrade_core/monitoring_routes.py`,
`health_routes.py`, `infra_routes.py`, and the scoped audit/activity routes in
`packages/core/data/src/flinttrade_data`.

The terminal has two development proxy namespaces:

- backend `/api/v1/*` routes are requested as `/ft-api/api/v1/*`;
- backend `/v1/admin/*` routes are requested as `/ft-api/v1/admin/*`.

| Endpoint | Purpose |
|---|---|
| `GET /api/v1/versions` | Authenticated (session JWT or API key), read-only version information. Responses use `Cache-Control: no-store`. |
| `GET /api/v1/versions/ollama` | Authenticated (session JWT or API key), read-only. Returns `configured`, `reported`, and `status`. It does not start Ollama or run a model. Responses use `Cache-Control: no-store`. |
| `/api/v1/health` | Aggregated backend health used by the Settings monitoring panel. Where no Python runs, the host answers: it wants a session, says nothing about the DuckDB files, and calls broker accounts to sign in to again `degraded`, never `error`. |
| `/api/v1/traffic/stats` | Request count, request rate, error rate, average latency, and top paths. |
| `/api/v1/traffic/recent` | Recent request records for operator forensics. |
| `/api/v1/latency/stats` | Per-broker order latency percentiles. Fed by the gated order dispatch, which records each order's round-trip latency. |
| `/api/v1/latency/recent` | Recent latency records. |
| `/api/v1/reconciliation/outcomes` | Unresolved broker-write outcomes, including the exact selector, business date, non-secret persisted intent, fresh-snapshot evidence and any retryable `PENDING_AUDIT` or `PENDING_ROUTER_CLEAR` decision. Requires an authenticated session with `admin.observability.read`; results and remaining-outcome counts are filtered through the current router's account ACL. |
| `/api/v1/reconciliation/outcomes/<attempt_id>/resolve` (**POST**) | Record `confirmed_applied`, `confirmed_not_applied`, or basket-only `confirmed_partial` after broker verification. Requires an authenticated, PIN-unlocked Live JWT, session scope `admin.observability.run`, current-router selector ACL, exact `CONFIRM <APPLIED\|NOT_APPLIED\|PARTIAL> <broker>:<account>:<attempt>` confirmation, a newly adopted exact-selector reconciliation generation, and a durable hash-chained audit receipt. Snapshots are monotonic; same-time conflicts and malformed reports fail closed, and historical observations remain evidence. Applied placement IDs must be first observed after invocation and match every persisted material identity field; basket requests map applied IDs to `broker_order_item_indexes` and partition all remaining children in `not_applied_item_indexes`. Modify and cancel recovery require operation-specific evidence. A `PENDING_AUDIT` retry requires newer evidence, archives the prior revision and receives a new resolution ID; a `PENDING_ROUTER_CLEAR` retry resumes the committed decision without another broker read. Success and structured-error responses carry the exact attempt and canonical decision; the terminal runtime-validates identity, status and primitive types before updating state. Ambiguous and unsupported cases remain blocked; this route performs no broker write. |
| `/health`, `/health/detail` | Process health. Not public: a session JWT or `FLINTTRADE_API_KEY` is required. `/health` returns `status` (`healthy`, `degraded`, or `unhealthy`) and `timestamp`. `/health/detail` includes per-check detail. |
| `/healthz`, `/readyz` | Public process probes. The body is status only: `/healthz` is HTTP 200 `{"status": "ok"}`; `/readyz` is HTTP 200 `{"status": "ready"}` or HTTP 503 `{"status": "not_ready"}`. Signed-out probes use these, not `/health`. |
| `GET /api/v1/ping` | Process liveness. The body includes Live-facing `decision_model`, sidecar `decision_model_practice`, and `decision_model_live_qualified`. |
| `GET /api/v1/operator/status` | Authenticated, read-only status for the signed-in operator. `Cache-Control: no-store`. Query `exchange` selects the session (NSE when omitted). Optional `symbol` is passed to that same session decision. Connected (read) is a broker status, not a mode. The document reports `mode` and `live_unlocked` from the session, `connected_read` from broker read status, the decision model (`decision_model.status`, `decision_model.reason_code`, `decision_model.live_qualified`), the kill switch (`active`, `reason`), the session (`exchange`, `phase`, `order_entry`, `order_close`, `square_off`, `reason`), broker account status per selector, dispatch counts (`outcome_unknown`, `non_terminal`), strategy rows (`kind`, `id`, `status`, `reason`, `lifecycle`, `ownership_retained`), and `migration_blocked`. A section whose source cannot be read is `unknown` with reason `unavailable` or `unscoped`. The other sections are still returned. Unknown is never filled in as Ready, unlocked, connected, or an empty healthy count. Account rows and dispatch counts include only that operator's selectors. An API key with no session does not receive account or dispatch detail. The route does not place or cancel an order, latch or reset the kill switch, start or stop a strategy, write the order ledger, or refresh a broker token. Where no Python runs, the host answers with `mode`, `live_unlocked`, the kill switch, `risk_notice` (whether it was accepted as it reads now) and `clock` (`gap`, how far this computer's clock is off once that is worth telling, and `holds`, whether new Live orders wait for it), and says `unknown` to the rest. |
| `/v1/admin/system` | CPU, memory, disk, network, uptime, and process metrics for the Admin system panel. |
| `/v1/audit/*` | Scoped audit trail (`admin.audit.read` where required). Where no Python runs, the engine host answers `events` only; a day that cannot be read is `503`, never an empty list. |
| `/api/v1/admin/activity` | Operator activity feed. |
| `/api/v1/audit/logs` | Audit-log read on the operations blueprint (not `/v1/operations/…`). |

### Errors (`/ft-api/v1/errors`, `/ft-api/v1/changelog`)

| Endpoint | Purpose |
|---|---|
| `errors` | Front-end error reporting sink. The terminal posts unhandled errors here. |
| `changelog` | Read the bundled CHANGELOG.md programmatically (used by the "What's new" widget). |

### Support diagnostics (`/ft-api/v1/support/*`)

Source: `packages/core/core/src/flinttrade_core/support_routes.py`. The route is
covered by the backend's global authentication and additionally requires the
`admin.errors.read` session scope. Responses use `Cache-Control: no-store`.

| Endpoint | Purpose |
|---|---|
| `support/diagnostics` (**GET**) | Return bounded app/runtime metadata plus at most 50 aggregated recent error groups. The DuckDB projection excludes raw bodies, messages, tracebacks, entry/user ids and account identifiers; concrete paths are reduced to registered route patterns or safe client-screen names. |

This page does not list every route. The complete list of registered Flask
blueprints appears in `packages/core/core/src/flinttrade_core/app.py` — search
for `register_blueprint`. The Rust host's own routes are in
`crates/host/src/prices/mod.rs`.

---

## 3. Authentication

### JWT (FlintTrade backend)

`require_auth` accepts a session JWT **or** an API key on every mounted
route that is not on the public allowlist in
`flinttrade_core.public_routes`. That allowlist is the only exemption, and
it is checked before the handler runs, so a new route is protected until
it is added there. `OPTIONS` is always public. `HEAD` follows `GET`. The
SPA shell (`/` and `/<path:path>`) is public only for a non-API path;
unknown `/v1/`, `/api/`, and `/ft-api/` paths that fall through stay
authenticated. Broker account-management writes still require the
operator's session JWT after that check.

A non-public route behaves as follows.

| Credential | Result |
|---|---|
| `Authorization: Bearer` session JWT (`type` `session`) | The global check allows the request. Handlers may still require a mode, a Live unlock, or an operator scope. |
| `X-FlintTrade-Token` session JWT (`type` `session`) | The global check allows the request. An API key in this header does not. Handlers may still require a mode, a Live unlock, or an operator scope. |
| Missing, revoked, or non-matching credential | HTTP 401 `{"status": "error", "message": "Unauthorized"}`. When an API key is configured, a presented credential that fails is recorded as an auth failure. When no key is configured, a missing session is still HTTP 401 and is not recorded as a ban event. |

The public allowlist, method and rule, is exactly:

| Method | Rule |
|---|---|
| GET | `/healthz` |
| GET | `/readyz` |
| GET | `/api/v1/ping` |
| GET | `/v1/auth/status` |
| POST | `/v1/auth/login` |
| POST | `/v1/auth/setup` |
| POST | `/v1/auth/setup/resume` |
| POST | `/v1/auth/setup/vault` |
| POST | `/v1/auth/setup/reset` |
| POST | `/v1/auth/setup/regenerate-2fa` |
| POST | `/v1/auth/forgot-password` |
| POST | `/v1/auth/reset-password` |
| POST | `/v1/auth/forgot-password-otp` |
| POST | `/v1/auth/reset-password-otp` |
| POST | `/v1/errors` |
| POST | `/api/v1/errors` |
| GET | `/v1/changelog` |
| GET | `/v1/docs/search` |
| GET | `/v1/docs/document` |
| GET | `/v1/docs/changelog` |
| POST | `/v1/webhook/<source>` |
| POST | `/v1/webhook/<source>/<path:webhook_id>` |
| POST | `/csp-report` |
| GET | `/api/v1/native/oauth/callback` |
| POST | `/api/v1/native/postbacks/<adapter_id>` |
| GET | `/api/v1/instrument-lots` |

`POST /v1/auth/setup/resume` is on that list. A reload mid-setup proves
the password (and the authenticator code once one is enrolled) and
receives a setup-session JWT. It does not require a session that is
already in the browser. `POST /v1/auth/setup/complete` is not on the
list: it needs the operator's session JWT. `POST /v1/auth/setup/vault`
is on that list so the setup wizard can reach it, and the handler still
requires the setup-session JWT and rejects a daily-login token. `POST /v1/auth/setup/reset` and `POST
/v1/auth/setup/regenerate-2fa` stay reachable during first-run. Once an
authenticator is enrolled, account recovery requires an active session,
the password, and the current authenticator code (`totp_code`). A
signed-out reset or authenticator change on a finished account returns
`Sign in to reset this account. You'll need your password and authenticator code.`
when an authenticator is enrolled, and `Sign in to reset this account. You'll need your password.`
when it is not. The body includes `authenticator_enrolled`.
A successful wipe bumps the account epoch. `POST /v1/auth/totp/enable`,
`/pin`, `/pin/set`, `/mode`, and `/logout` are not on the list: they need
an existing session JWT and return 401 without one. `POST /csp-report` is
public because the browser cannot attach a session. The shared
content-type gate accepts `application/csp-report` and
`application/reports+json` (and any type whose name contains `json`).
The handler reads a legacy `csp-report` object or a Reporting API list
and answers HTTP 204. A non-empty body of any other type is HTTP 415
`Content-Type must be application/json` before the handler runs.

```
Authorization: Bearer <jwt>
```

### Token claims

The JWT carries three claims you care about:

| Claim | Meaning |
|---|---|
| `sub` | User identifier. |
| `exp` | Expiry timestamp. Every token expires at the next 08:00 IST. A sign-in in the hour before that boundary lasts until 08:00 IST the following day. Refresh by signing in again. |
| `mode` | One of `explore` (example data; not a menu Mode), `practice`, `live`. Server-enforced on every order path. Password login and account setup default to `practice`. |
| `live_mode_unlocked` | `true` on a Live session issued by the Live switch `POST /v1/auth/live`. Required for live order paths. Quick Unlock (`POST /v1/auth/pin`) keeps it when that session is already Live, and leaves it false on every other session. Both calls revoke the presented `jti` and return a new token. |
| `oid`, `epoch` | Operator id and account epoch. Reset and operator re-creation bump the epoch, which ends other sessions. |

A `jti` (JWT ID) is included so the server can revoke individual tokens
when the user logs out or switches mode. The revocation blocklist lives
in `packages/core/core/src/flinttrade_core/auth_state.py`.

### Backend API Keys

Set `FLINTTRADE_API_KEY` in the backend environment to accept an API key. Send
the key as `X-API-Key: <key>` or as `Authorization: Bearer <key>`. The backend
checks a session token first and the key second.

| Request carries | Result |
|---|---|
| A session JWT | Authenticated. A narrowed token still needs the route's scope, or the route returns HTTP 403. |
| The correct key and no session token | Authenticated with every scope. |
| A wrong key | HTTP 401 `{"status":"error","message":"Unauthorized"}`. When a key is configured, the failure is recorded for brute-force detection. |
| No credential and no key configured | HTTP 401. Only a session token authenticates. |

Order routes read the Mode from the JWT `mode` claim. A request that carries
only an API key gets HTTP 401 `Authentication required. Provide a valid JWT
with a mode claim` on `POST /api/v1/orders/place`. A `POST`, `PUT` or `PATCH`
with a body must send a JSON content type.

---

## 4. Rate limits

Native broker throttles are applied by `BrokerRouter` using each adapter's
capabilities and workspace overrides. Place, modify and cancel share a cap of
10 per second per broker per exchange, enforced by `BrokerRouter` in Live and by
the Practice order routes (place, modify, cancel). The eleventh in that second
is refused with HTTP 429 `order_rule_blocked`. The first words name the action:

- place: `Regulation · Not placed. Limit is 10 orders per second per exchange. Retry in 1 second.`
- modify: `Regulation · Not modified. Limit is 10 orders per second per exchange. Retry in 1 second.`
- cancel: `Regulation · Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second.`

Practice and Live use the same cap. Practice counts against its own budget, not
a Live broker's. A modify or cancel with no exchange is charged to the exchange
of the order it changes, or to both the NSE and the BSE budget when that order
is not known. A lower value
applies. 0 or a value above 10 is used as 10, with a warning in the log. NFO
and CDS count as NSE. BFO and BCD count as BSE. A data limit of 0 turns off
FlintTrade's own limiter for that category, and broker limits still apply. The
API Rate Limits panel shows "Data requests: 0 turns off this limit. Broker
limits still apply."
Every Live write still needs a one-shot
`SafetyContext` from `gate_order` or `gate_broker_write`.


---

## 5. Mode system

`explore | practice | live` — server-side JWT-claim enforcement. These strings are the claim, not the visible labels. The Mode chip is taken from this claim when the session token has one. An opaque sample session has no claim to apply and stays **Example**.

| Claim `mode` | Visible label |
|---|---|
| `explore` | **Example**. Sample data. Not a menu Mode. The signed-in name is **Guest**. |
| `practice` | **Practice**. Simulated fills. |
| `live` | **Live**. `live_mode_unlocked` is a separate claim, set only by `POST /v1/auth/live`. |

A JWT whose `mode` is missing, or is not one of those three, shows **Unavailable** and never Example. **Connected (read)** is not a claim. A token that carries that string does not select a Mode. Idle lock, broker connectivity, and the decision model are not `mode`. The Status row is labelled **Decision model**. Operators see **Example**, not the claim `explore`. The
guard lives at `packages/services/engine/src/flinttrade_engine/mode_guard.py`. Every order-path
endpoint asks the guard whether the current JWT permits live orders;
the guard returns one of three verdicts:

| Verdict | Behaviour |
|---|---|
| `explore` | Example data. `POST /api/v1/orders/place` and the shared order dispatcher both reject the order with HTTP 403 and `code: "mode_blocked"`. The message on both is `Orders are not available for Example. Switch to Practice or Live to trade.` No broker is contacted. The Terminal Order Pad records a sample fill on the client for that click (`Example order placed`, id starting `SAMPLE-`). This HTTP refusal is what the route returns when a client calls it. |
| `practice` | Admitted orders execute in the local sandbox. Practice never calls a broker adapter. |
| `live` | Requires a PIN-unlocked Live session, an exact native account target, safety admission and `BrokerRouter`. Evidence-gated native availability still applies; choosing this mode does not activate a broker. |

On the desk, choosing **Practice** while signed in as **Guest** opens Setup and does not call `POST /v1/auth/mode`. That route is the downgrade from a session that already has a full login token.

`POST /v1/auth/mode` accepts **only** a downgrade to `practice`. That call
issues a fresh JWT and revokes the previous `jti`. Any other value,
including `explore`, `live`, and a missing `mode`, returns HTTP 400 before
the current session is revoked, with message `Only a downgrade to practice
is allowed here. Switch to Live via POST /v1/auth/live with PIN
verification.` Live is entered only through `POST /v1/auth/live`, with the
6-digit PIN, after the authenticator is enrolled (`totp_enabled`). Without
enrolment that call refuses 403 with `code: "totp_required"`. Quick Unlock
(`POST /v1/auth/pin`) reopens the Mode already on the session. Its body is
`{ "pin" }`. It keeps that Mode.

**The mode changes only from a screen.** `POST /v1/auth/mode` and
`POST /v1/auth/live` are for a person at a FlintTrade screen with the full
session they signed in with. Both refuse, first and with HTTP 403
`mode_switch_screen_only` (`The mode can be changed only from the
FlintTrade screen you signed in on. Nothing was changed.`), a request that
carries the REST API key (`X-API-Key`, whatever its value) and a request
built inside the engine for automation (a Practice agent's order context,
an execution binding or a protection principal). The refusal comes before
the body, the PIN or the session is read: nothing is revoked or minted and
no PIN attempt is spent. Scripts, webhooks, strategies and AI agents can
therefore never change a session's mode. The guard is
`flinttrade_core.mode_switch_guard`.

**A mode that cannot be read sends nothing.** On the order routes a missing
or empty claim is HTTP 401, and a claim that is not one of the three (a
different spelling, a number, a list or an object) is HTTP 400
`Invalid mode`. Neither falls back to Practice or Live, and nothing reaches
the sandbox or a broker.

**The desk's Practice orders.** The native desk sends Practice orders to
`POST /api/v1/orders/place`, the same route Live uses, with
`X-FlintTrade-Mode: practice`. The route decides by the signed claim: a
Practice session places the order in the sandbox, and any other session is
refused by the mode header check before anything is placed. The body is the
contract by FlintTrade's own symbol (`NIFTY29DEC26FUT`,
`NIFTY22DEC2626000CE`), `exchange` `NFO`, `action`, `quantity` (lots times
the lot), `lot_size`, `product` `MIS`, and either `order_type` `MARKET` with
the live `price` and `price_basis` `ltp` (the future) or `order_type`
`LIMIT` at the live `price` (an option). Prices are exact decimal text.

Authoritative coverage: `packages/core/core/tests/test_order_routes.py` asserts
Example-data rejection, Practice routing, and Live gate / fail-closed
behaviour. Engine routes that bypass the core order proxy use
`packages/services/engine/src/flinttrade_engine/mode_guard.py`.

---

## 6. Example request / response

Five endpoints. 6.1 is the Practice order path. It is shown as a `curl` command
for bash/zsh, an `Invoke-RestMethod` equivalent for Windows PowerShell (where
`curl` is an alias for `Invoke-WebRequest`, `\` is not a line continuation, and
environment variables are read as `$env:NAME`), and a Python `requests` version.
6.2, 6.3 and 6.4 need a PIN-unlocked Live session, so they list the request and
response without a runnable command. 6.5 computes Gamma Exposure.

### 6.1 Exercise the practice order path

This example is for a locally issued **Practice-mode** FlintTrade session JWT.

```bash
curl -X POST http://127.0.0.1:5100/api/v1/orders/place \
  -H "Authorization: Bearer $FLINTTRADE_PRACTICE_JWT" \
  -H "Content-Type: application/json" \
  -d '{
    "symbol": "RELIANCE",
    "exchange": "NSE",
    "action": "BUY",
    "quantity": 1,
    "price": 0,
    "product": "MIS",
    "order_type": "MARKET"
  }'
```

```powershell
$params = @{
  Method      = "Post"
  Uri         = "http://127.0.0.1:5100/api/v1/orders/place"
  Headers     = @{ Authorization = "Bearer $env:FLINTTRADE_PRACTICE_JWT" }
  ContentType = "application/json"
  Body        = '{
    "symbol": "RELIANCE",
    "exchange": "NSE",
    "action": "BUY",
    "quantity": 1,
    "price": 0,
    "product": "MIS",
    "order_type": "MARKET"
  }'
}
Invoke-RestMethod @params
```

Request fields:

| Field | Type | Required | Notes |
|---|---|---|---|
| `symbol` | string | yes | Instrument symbol, uppercased by the server. See [Symbol format](SYMBOLS.md). |
| `exchange` | string | yes | Exchange code, for example `NSE`, `BSE`, `NFO` or `BFO`. |
| `action` | string | no | `BUY` (default) or `SELL`. |
| `quantity` | integer | yes | A positive multiple of the contract's lot size. |
| `order_type` | string | no | `MARKET` (default), `LIMIT`, `SL` or `SL-M`. `pricetype` is an alias. When both are sent they must match, or the route returns HTTP 400 `order_type and pricetype must agree`. |
| `price` | number | no | Default 0. The limit price for `LIMIT` and `SL`. A `MARKET` order ignores it unless `price_basis` is `ltp`. |
| `price_basis` | string | no | `ltp` marks `price` as a live price, and a `MARKET` order fills at it. |
| `trigger_price` | number | for `SL` and `SL-M` | Must be above 0. |
| `product` | string | no | `MIS` (default), `NRML` or `CNC`. |
| `strategy` | string | no | Label stored with the order. |
| `variety` | string | no | `gtt` is refused with HTTP 422 `gtt_unsupported`. |

A `MARKET` order with no live price is refused with HTTP 400. `LIMIT`, `SL` and
`SL-M` orders rest in Practice until a live price matches them. That price comes
from the open terminal or the server price feed, so a broker must be connected.

Responses.

| Outcome | HTTP | Body |
|---|---|---|
| Filled at a live price | 200 | `status` `COMPLETE`, `order_id`, `message` `Practice order filled: {action} {quantity} {symbol} @ {price}`. |
| Resting | 200 | `status` `PENDING`, `order_id`, `message` `Practice LIMIT order is pending a matching live tick`. |
| Refused in Practice | 400 | `status` `error`, `message`, `order_outcome` `rejected`, `reason` `broker_rejected`, `retry_safe` `false`. |
| Not a MARKET exit, no live price | 400 | `status` `error`, `message` `No live price for {symbol}. Market orders need a live price from a connected broker.` |
| `price_basis` `ltp`, no broker connected, and not a MARKET exit | 400 | `status` `error`, `message` `No live price for {symbol}. Connect a broker.` |
| MARKET exit with no live price, or a MARKET exit that carries a last price while no broker is connected | 400 | `status` `error`, `code` `practice_exit_no_live_price`, `message` `No live price for {symbol}. Use a limit exit.` |
| Option outside market hours | 400 | `message` `Option prices go stale outside market hours. Try again when the market opens.` |
| LIMIT or stop order, no broker connected | 400 | `status` `error`, `message` `No live price for {symbol}. Connect a broker.` |
| No JWT with a `mode` claim | 401 | `message` `Authentication required. Provide a valid JWT with a mode claim`. |
| Example session | 403 | `code` `mode_blocked`. See [Error responses](#7-error-responses). |

Source: `packages/core/data/src/flinttrade_data/sandbox_engine.py` builds the fill message. `packages/core/core/src/flinttrade_core/order_routes.py` returns the Practice refusals from `crates/core/data/orders/order_rules.json`.

An order that passes Practice can carry `rule_results` (warnings and notes).
A refusal by the decision model is described under [Order submission](#order-submission).

The no-price refusals are HTTP 400 bodies of `status` `error` and `message`, with no `status: "success"` envelope.

#### Python (`requests`)

This example signs in, then places a Practice order. Sign-in returns a Practice
session token (`data.mode` is `practice`). Add `totp_code` to the sign-in body
after the authenticator is enrolled. Sign-in is limited to 5 requests per
minute, and the token expires at the next 08:00 IST.

```python
import os

import requests

BASE_URL = "http://127.0.0.1:5100"

login = requests.post(
    f"{BASE_URL}/v1/auth/login",
    json={"password": os.environ["FLINTTRADE_PASSWORD"]},
    timeout=10,
)
login.raise_for_status()
token = login.json()["data"]["token"]

order = requests.post(
    f"{BASE_URL}/api/v1/orders/place",
    headers={"Authorization": f"Bearer {token}"},
    json={
        "symbol": "RELIANCE",
        "exchange": "NSE",
        "action": "BUY",
        "quantity": 1,
        "product": "MIS",
        "order_type": "MARKET",
    },
    timeout=10,
)
print(order.status_code, order.json())
```

The symbol and quantity are illustrative. A filled order prints HTTP 200 with
`status` `COMPLETE`. A refused order prints HTTP 400 or 403 with `status`
`error` and a `message`.

### 6.2 Place a bracket order

`POST /api/v1/orders/bracket` places an entry and exactly one protective exit
leg. It needs a PIN-unlocked Live session, so this section has no runnable
command. The route is limited per signed-in user.

Request body:

| Field | Type | Required | Notes |
|---|---|---|---|
| `entry` | object | yes | The entry order. `symbol`, `exchange`, `action` (`BUY` or `SELL`) and `quantity` are required. `price` is optional. With no `order_type`, 0 sends `MARKET` and any other value sends `LIMIT`. `product`, `strategy`, `order_type` and `variety` are optional. |
| `stoploss` | number | one of `stoploss` or `target` | Absolute price above 0. The exit leg is an `SL` order on the opposite side, with this value as its trigger. |
| `target` | number | one of `stoploss` or `target` | Absolute price above 0. The exit leg is a `LIMIT` order on the opposite side. |
| `trailing_sl` | number | no | Refused with HTTP 422 `trailing_unsupported`. |
| `variety` | string | no | Read from the body, else from `entry`. `gtt` is refused with HTTP 422 `gtt_unsupported`. `super` and `forever` are refused with HTTP 422 `broker_held_unsupported`. |
| `broker` | string | no | Adapter id. Without it, the configured `brokers.execution.default` selector is used. |
| `account_id` | string | no | Defaults to `default` when `broker` is set. |

```json
{
  "entry": {
    "symbol": "<symbol>",
    "exchange": "NFO",
    "action": "BUY",
    "quantity": 50,
    "price": 0,
    "product": "MIS"
  },
  "stoploss": 22000.0
}
```

Each leg is admitted through the decision model, then placed through
SafetySystem, `gate_order` and `BrokerRouter`. The exit leg is on the opposite side, with the same
quantity and product as the entry.

Success is HTTP 201:

```json
{
  "status": "success",
  "message": "Bracket placed: entry + stoploss exit leg",
  "data": {
    "bracket_id": "<bracket-id>",
    "entry_order_id": "<order-id>",
    "sl_order_id": "<order-id>",
    "target_order_id": null,
    "symbol": "<symbol>",
    "exchange": "NFO",
    "action": "BUY",
    "quantity": 50,
    "entry_price": 0.0,
    "stoploss": 22000.0,
    "target": null,
    "trailing_sl": null,
    "strategy": "",
    "product": "MIS",
    "broker": "<adapter-id>",
    "status": "active",
    "cancel_warnings": [],
    "created_at": "<timestamp>",
    "updated_at": "<timestamp>"
  },
  "leg_outcomes": { "entry": "confirmed", "stop_loss": "confirmed" }
}
```

A target bracket reports `target_order_id` and `leg_outcomes` `target` instead.
`GET /api/v1/orders/brackets` lists active brackets. `DELETE /api/v1/orders/bracket/<bracket_id>`
cancels one and also needs a PIN-unlocked Live session.

Errors:

| HTTP | `code` | Meaning |
|---|---|---|
| 400 | none | `'entry' object is required`, `'<key>' must be a number`, `Entry price must be a number`, `order_type and pricetype must agree`, or `Provide exactly one of 'stoploss' or 'target' — a bracket needs one protective exit leg.` |
| 400 | `mode_invalid` | The JWT `mode` claim is not `explore` (Example), `practice` or `live`. |
| 401 | `auth_required` | No valid JWT with a `mode` claim. |
| 403 | `mode_blocked` | Example session. `Order placement disabled for Example.` |
| 403 | `practice_unsupported` | Practice session on the Python engine; the Rust one takes it ([Where a position closes by itself](#where-a-position-closes-by-itself-apiv1position-exits)). `Advanced orders (basket, split, options-strategy, bracket) are not yet available in Practice mode. Switch to Live with PIN verified, or use single-leg orders which support practice.` |
| 403 | `live_locked` | Live session without the PIN unlock. `Live mode not unlocked. Verify PIN first.` |
| 503 | `clock_wrong` | This computer's clock is more than 5 seconds off, so a Live order that opens or adds to a position waits. One that closes, makes smaller or cancels always goes. |
| 503 | `held_by_safety_notice` | A signed safety notice holds new Live orders at this broker; `message` says why. One that closes, makes smaller or cancels always goes. |
| 403 | `account_paused` | The person paused this account. Exits, smaller orders and cancels still go. |
| 403 | `loss_all_accounts` | The Live accounts together lost what `loss_all_rupees` allows for a day. New Live orders wait until the next day; exits, smaller orders and cancels still go. |
| 422 | `oco_unsupported` | `stoploss` and `target` were both sent. Send one. |
| 422 | `trailing_unsupported` | `trailing_sl` was sent. |
| 422 | `gtt_unsupported` or `broker_held_unsupported` | See the `variety` field. |
| 422 | none | `Bracket parameter validation failed` with the reasons in `error`, or a leg failed. When the entry fills and the exit leg fails, `message` says the position is unprotected and `data` holds the bracket. `Stop-loss limit price could not be set` means the stop-loss leg could not be priced, and nothing was sent. |
| 502 | none | A leg's reply was lost. `order_outcome` is `unknown`, `retry_safe` is `false` and `message` is `Order status unknown. Check Orders before trying again.` Do not send the request again. |
| 503 | none | `Bracket service not configured` or `Native execution account not configured`. |

A refusal by the decision model uses the codes under [Order submission](#order-submission).

The Rust engine sends `stoploss` and `target` together, with or without
`trailing_sl`, where the broker takes them in one order with the entry: today
that is Dhan (`can.with_entry` in the answer of `POST
/api/v1/orders/kept-exits`). `trailing_sl` is the step in rupees in which the
stop follows the price. The broker then holds both for what fills of the entry
and cancels one when the other fills, also while FlintTrade is closed. The
answer has the entry's `order_id` and `legs` `["entry", "stop_loss", "target"]`;
the pair is listed by `kept-exits` under `super-<order_id>`, with `entry_left`
for the units still to fill, and `kept-exit-cancel` ends it. It has these codes
of its own, all HTTP 400 and before anything is sent:

| `code` | Meaning |
|---|---|
| `trailing_needs_both` | `trailing_sl` without both a stop-loss and a target. |
| `exit_wrong_side` | The stop-loss or the target is on the wrong side of the entry's price. |
| `trail_too_wide` | The step is wider than the stop lies from the entry (or 1, if that is more). |

### 6.3 Validate an options strategy

`POST /api/v1/orders/options-strategy` builds the legs of a named strategy and
checks them. It never places an order. After the checks pass it returns HTTP 501
with `Orders are placed through /api/v1/orders/place.`. Post each leg to
`/api/v1/orders/place`. The route needs a PIN-unlocked Live session, so this
section has no runnable command. Practice and Example sessions get the same
403 responses as the bracket route.

Request body:

| Field | Type | Required | Notes |
|---|---|---|---|
| `strategy_name` | string | yes | `short_straddle`, `long_strangle`, `iron_condor`, `iron_butterfly`, `bull_call_spread` or `bear_put_spread`. |
| `underlying` | string | yes | For example `NIFTY`. |
| `expiry` | string | yes | Expiry of every leg. |
| `lots` | integer | no | Default 1. |
| `lot_size` | integer | no | Must equal the lot size in the instrument master, or the route returns 422 `lot_size_mismatch`. |
| `exchange` | string | no | Default `NFO`. |
| `product` | string | no | Default `NRML`. |
| `strategy` | string | no | Label for the legs. Defaults to `strategy_name`. |
| `broker`, `account_id` | string | no | Execution target. Without them, the configured default is used. |

Strike fields by strategy. Each is a number.

| `strategy_name` | Strike fields |
|---|---|
| `short_straddle` | `strike` |
| `long_strangle` | `call_strike`, `put_strike` |
| `iron_condor` | `put_short`, `put_long`, `call_short`, `call_long` |
| `iron_butterfly` | `atm`, `wing` |
| `bull_call_spread` | `long_strike`, `short_strike` |
| `bear_put_spread` | `long_strike`, `short_strike` |

Responses:

| HTTP | Meaning |
|---|---|
| 501 | The strategy is valid. `message` is `Orders are placed through /api/v1/orders/place.` No order was sent. |
| 400 | `Unknown strategy_name '<name>'. Must be one of: [...]`, `'underlying' is required`, `'expiry' is required`, `Parameter parse error`, `Strategy build error` (a strike field is missing or invalid) or `Strategy validation failed`. |
| 422 | `lot_size_unknown` or `lot_size_mismatch`. See [Error responses](#7-error-responses). |
| 503 | `Basket executor not configured` or `Choose a native execution account`. |
| other | A SafetySystem refusal of a leg returns before the 501, with its own status and `message`. |

### 6.4 Exit all positions

`POST /api/v1/positions/exit-all` squares off every open position at market. It
needs a PIN-unlocked Live session, so this section has no runnable command.

Request body:

| Field | Type | Required | Notes |
|---|---|---|---|
| `confirm` | boolean | yes | Must be `true`. Any other value returns HTTP 400. |
| `tag` | string | no | Narrows the exit. A broker that does not take it never receives it. |
| `segment` | string | no | Narrows the exit. A broker that does not take it never receives it. |
| `broker`, `account_id` | string | no | Execution target. Without them, the configured default is used. |
| `variety` | string | no | `gtt` is refused with HTTP 422 `gtt_unsupported` before any other check. |

```json
{ "confirm": true }
```

The server reads the position book and the order book, proves each close is
reduce-only, then sends the gated `exit_all_positions` request. On success the
route returns HTTP 200 with `status` `success` and the broker summary in `data`.

Errors:

| HTTP | `message` |
|---|---|
| 400 | `Exit-all requires explicit operator confirmation. Send {"confirm": true}. This squares off EVERY open position at market.` |
| 401 | `Authentication required. Provide a valid JWT` |
| 403 | `This endpoint serves live mode only. Forever (GTT), super orders, conditional triggers, and position writes are live-broker constructs. Switch to Live mode first.` for a Practice or Example session. `Live mode not unlocked. Verify PIN first` without the PIN unlock. `Order blocked by safety system [<layer>]: <reason>` when SafetySystem blocks the write. |
| 409 | `Position evidence is ambiguous; no square-off was sent.` or `Square-off stopped because a position is not a reduce-only exit.` |
| 422 | `gtt_unsupported` |
| 503 | `Position evidence unavailable; no square-off was sent.` or `Order routing unavailable. Choose a native execution account`. Live orders can't be sent to a broker from the terminal today, so a Live write returns 503. |

The route has no `code` field on these refusals. A second exit while one is
still pending is described under [Order submission](#order-submission).

### 6.5 Compute Gamma Exposure (FlintTrade-side)

```bash
curl -X POST http://127.0.0.1:5100/api/v1/gex \
  -H "Authorization: Bearer $FLINTTRADE_JWT" \
  -H "Content-Type: application/json" \
  -d '{"symbol":"NIFTY","exchange":"NFO","expiry":"28MAY26"}'
```

```powershell
$params = @{
  Method      = "Post"
  Uri         = "http://127.0.0.1:5100/api/v1/gex"
  Headers     = @{ Authorization = "Bearer $env:FLINTTRADE_JWT" }
  ContentType = "application/json"
  Body        = '{"symbol":"NIFTY","exchange":"NFO","expiry":"28MAY26"}'
}
Invoke-RestMethod @params
```

Successful responses include `status`, `symbol`, `exchange`, `expiry`,
`spot`, `lot_size`, `is_sample_data`, and a `data` object with
`underlying`, `spot_price`, `atm_strike`, `strikes`, `net_gex`,
`total_call_gex`, `total_put_gex`, `dealer_zone`, and
`gamma_flip_strike` (the last is `null` unless a true flip level was
computed). Via the Vite proxy the same route is
`POST /ft-api/api/v1/gex`.

---

## 7. Error responses

Every endpoint returns one of two shapes.

**Success:**

```json
{ "status": "success", "data": { … } }
```

**Error:**

```json
{ "status": "error", "message": "Human-readable explanation.", "code": "optional_code" }
```

Most handlers return only `status` + `message`. The core
`/api/v1/orders/*` proxy rejects a sample-data session (`/orders/place`, modify,
cancel, `cancel-all`, and the other verbs that share that mode gate)
with HTTP 403 and `code: "mode_blocked"`. The message is
`Orders are not available for Example. Switch to Practice or Live to trade.`
That refusal runs before `Laya.admit`.
Core operator place, after the mode guard, admits before SafetySystem
and before the Practice sandbox. A client `source` field is ignored, so
the request cannot present itself as chat or as automate. A refusal is
HTTP 403 `decision_model_denied`. A quantity clamp is HTTP 409 `decision_model_clamp` and
places neither size. It applies only when the requested quantity is
greater than the allowed one. A decision with no proof, while the chip
can stay Ready, is HTTP 409 `decision_model_unverified`.
`http_status` is not part of the JSON body. A Live JWT without PIN unlock
on that same proxy is still message-only: HTTP 403 with "Live mode not unlocked.
Verify PIN first". A `code` field is also emitted on
`mode_guard`-decorated engine routes (brackets and other
executor-direct paths), on `POST /api/v1/telegram` sample-data refusals,
on `POST /api/v1/ditto/mirror/start` and
`POST /api/v1/ditto/kill-all` sample-data refusals, and on
`POST /api/v1/cron/jobs/<name>/pause` and `…/resume` sample-data refusals.
Not every endpoint emits `code`:

| Code or status | Meaning |
|---|---|
| `quantity_admission` | A quantity that is not a positive multiple of the lot is refused before the decision model, with HTTP 400. For a lot multiple, `message` is `Quantity must be a multiple of the lot size (N).` The Order Pad shows that sentence once, inline. NIFTY 1,800, BANKNIFTY 600, FINNIFTY 1,200, MIDCPNIFTY 2,800, NIFTYNXT50 600, and NIFTYFPI 8,500 each refuse an order above the cap with the same HTTP 400 and code `quantity_admission`. A broker `freeze_qty` refuses the same way and is used ahead of that table. `message` is `Max {cap} per order for {symbol}. Place smaller orders.` `{cap}` is the limit rounded down to a whole number of lots when `lot_size` is set, and the limit itself when it is not. `{symbol}` is the underlying, or `this contract` when the symbol is empty. The order is not split. SENSEX options 1,000, SENSEX futures 500, BANKEX options 900, BANKEX futures 600, and SENSEX50 options and futures 1,800, from BSE notices 20230621-48, 20230526-54 and 20231201-16, refuse the same way when the body has no `freeze_qty`, in units. When the lot is known but no per-order limit is, an index, commodity or unreadable contract is refused with `Not placed. The per-order limit for {symbol} isn't verified.` An unverified Practice lot is a separate HTTP 400 with the message `Not placed. The lot size for <name> isn't verified.` and no `code` field. |
| `lot_size_unknown` | `POST /api/v1/orders/options-strategy`, after the Live unlock check, when the instrument master has no lot for the underlying. HTTP 422. `message` is `Not placed. The lot size for <name> isn't verified.` |
| `lot_size_mismatch` | `POST /api/v1/orders/options-strategy`, when the body's `lot_size` differs from the instrument master. HTTP 422. `message` is `Lot size <N> doesn't match <UNDERLYING>. Use <lot>.`, for example `Lot size 50 doesn't match NIFTY. Use 65.` |
| Mode header mismatch | `X-FlintTrade-Mode` is present and differs from the JWT `mode` claim — HTTP 403. Body is `{"status":"error","message":"X-FlintTrade-Mode does not match the authenticated mode"}` and has no `code` field. |
| `mode_blocked` | A sample-data session (or another blocked session) tried a blocked action — HTTP 403. Covers the core `/api/v1/orders/*` proxy refusals, `mode_guard` order-capable engine routes, FlintTrade `POST /api/v1/telegram` when JWT `mode` or `X-FlintTrade-Mode` is `explore`, `POST /api/v1/ditto/mirror/start` and `POST /api/v1/ditto/kill-all` sample-data refusals, and `POST /api/v1/cron/jobs/<name>/pause` plus `…/resume` sample-data refusals (same header/claim gate). Example-data place stays on this code, with message `Orders are not available for Example. Switch to Practice or Live to trade.` |
| `decision_model_denied` | Operator place was refused by `Laya.admit` before SafetySystem or the Practice sandbox, HTTP 403. Body: `status: "error"`, `code: "decision_model_denied"`, `message` and `reason` (the same server text). Order Pad, Positions and Quick Trade show that `reason` as one line inside one alert (`role="alert"`), the only live region, then ` Max quantity N.` when the body includes a quantity limit. When no reason comes back, the line is `Not placed. Decision model denied this order.` There is no headline. Down is "Not placed. Decision model is down. Start it from Status." and omits `limits`. Unqualified Live, while Ready or Degraded, is "Decision model not qualified for Live. Use Practice." An empty Live note is "Decision model uncertain. Live stays closed." Other denials include `limits.max_quantity`. There is no `applied_quantity`. |
| `decision_model_unverified` | One decision carried no proof. The chip can stay Ready. This is not a chip reason, HTTP 409. Body: `status: "error"`, `code: "decision_model_unverified"`, `message` and `reason` both "Not placed. Decision model not verified. Try again." The decision log records `identity_absent` and does not store `proof`. There is no `limits` field. |
| `decision_model_clamp` | Operator place was not placed, HTTP 409. The requested quantity is greater than the allowed quantity. Body: `status: "error"`, `code: "decision_model_clamp"`, `message` (`Not placed. Decision model allows up to <applied_quantity>.`), `reason`, `limits.max_quantity`, and `applied_quantity`. An empty Practice note that reduces the quantity sets `reason` to "Decision model uncertain. Quantity held to the tighter limit." A ceiling clamp can leave `reason` empty. Nothing is placed until the desk sends that quantity through admit again. Place 1 on "Not placed. Decision model allows up to 1." is admitted, because that request is already at the allowed quantity. An allow then continues into SafetySystem and gate_order. A request already at the allowed quantity is an allow, including when an uncertain note tightened the ceiling without shrinking the number. Live uncertain, including an empty note, is `decision_model_denied`, not this code. |
| `exit_pending` | A second reduce-only exit on the same broker account while one of this desk's exits on that contract is still unfilled — HTTP 409. Practice uses this code on the Practice book. On Live it is the code when the broker order book can be read. The Live hold is for that broker account. `message` and `reason` are `Not placed. An exit for <symbol> is already pending. Wait for it to fill, or cancel it and try again.` The Positions row shows **Exit pending**. The label is the symbol, or `this contract` when the symbol is empty. |
| `exit_orders_unreadable` | On Live, a retained exit exists and the broker order book cannot be read — HTTP 409. `message` and `reason` are `Not placed. Broker orders for SYMBOL are unavailable. Reconcile them before another exit.` The label is the symbol, or `this contract` when the symbol is empty. |
| `order_rule_blocked` (HTTP 400) | A block-level row in [Broker and Exchange Order Rules](BROKER_AND_EXCHANGE_RULES.md) applies. `POST /api/v1/orders/place` (Practice and Live) and `POST /api/v1/orders/<broker>/place` refuse it before admission and before any broker call. Body: `status: "error"`, `code: "order_rule_blocked"`, `message`, `dispatch_outcome: "refused_before_dispatch"`, `retry_safe: false`, and `rule_results`, a list of `{level, source, rule_id, message}`. `message` is `<source> · <rule message>` for the most serious block, for example `FlintTrade · Market orders aren't accepted on options. Use a limit price.` An exit ticket (`exit_only: true`) on a flat or same-side position is refused the same way with `FlintTrade · Position is closed. Order not sent.` When that position cannot be read, see `exit_position_unreadable`. An order the rules cannot read is refused with `rule_id` `order-not-readable`, for example `FlintTrade · RELIANCE on NFO is neither an option nor a future. Order not sent.` A Practice place that carries a `stop_loss_price` or `target_price` above 0 is refused this way with `Practice · Not placed. Remove SL and Target for Practice orders.`; `POST /api/v1/orders/bracket` in Practice stays HTTP 403 `practice_unsupported`. A Live order is checked again in the broker router before the adapter call and returns the same code. A successful place lists warn and info results in `rule_results`. |
| `gtt_unsupported` | `"variety": "gtt"` (any case or separator spelling) on place, routed place, exit-all, or a bracket, HTTP 422. `message` is `Not placed. GTT orders aren't supported right now.` The refusal is before the decision model, SafetySystem, and any broker call. |
| `practice_unsupported` | Practice JWT hit an executor-direct route with no sandbox parity — HTTP 403. |
| `live_locked` | A `mode_guard` Live path requires `live_mode_unlocked=true`, issued by the Live switch `POST /v1/auth/live`. |
| `api_key_practice_only` | Placing, changing or cancelling an order with the REST API key (`X-API-Key`) and a Live session, with the Rust order routes on — HTTP 403. A key trades in Practice only. |
| `mode_switch_screen_only` | `POST /v1/auth/mode` or `POST /v1/auth/live` from the REST API key or in-process automation — HTTP 403, before anything is read. The mode changes only from a screen. |
| `exit_position_unreadable` | An exit ticket (`exit_only: true`) on `POST /api/v1/orders/place` or `POST /api/v1/orders/<broker>/place` when the open position cannot be read just before sending, in Practice or Live. HTTP 409. Body: `status: "error"`, `code: "exit_position_unreadable"`, `message` `Open position could not be read. Order not sent.` Nothing is sent. |
| `order_rule_blocked` (HTTP 429) | A place, modify or cancel would exceed 10 orders per second per exchange, or a broker order budget. The body has the same fields as the HTTP 400 row. A Live refusal also includes `affected_item`. When the per-exchange cap is hit, on Practice and Live, `message` names the action: `Regulation · Not placed. Limit is 10 orders per second per exchange. Retry in 1 second.`, `Regulation · Not modified. Limit is 10 orders per second per exchange. Retry in 1 second.` or `Regulation · Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second.` The cap is enforced by FlintTrade's order rate limiter, not by evaluating the row per order. A Live place or modify that would exceed Dhan's budget is checked in the broker router after the safety layers and before the adapter call: 10 orders per second, 250 per minute, 1,000 per hour, 7,000 per day, and 25 modifications per order. That `message` is `Dhan · Not placed. Limit is {limit} orders per {window}. Retry in {wait}.`, or `Dhan · Not modified. …` for a modify, where `{window}` is `second`, `minute`, `hour` or `day` and `{wait}` reads like `1 second` or `35 seconds`. A 26th change to one order is `Dhan · This order has been modified 25 times. Place a new order.` The rows are listed in [Broker and Exchange Order Rules](BROKER_AND_EXCHANGE_RULES.md). This is not the `Rate limit exceeded` row below: that is FlintTrade's own per-route HTTP backstop, with `retry_after_ms` and no `code`. |
| `overtrading_cooldown` | A new entry on a symbol less than 60 seconds after the last one. HTTP 403, Live and Practice. |
| `overtrading_daily_limit` | More than 10 entries on one symbol on one IST date. HTTP 403, Live and Practice. |
| `overtrading_paused` | New entries on every symbol are paused for 300 seconds after 3 losing trades in a row. HTTP 403. Only Practice fills feed this count today, so Live never starts the pause. |
| `overtrading_unavailable` | The overtrading guard itself failed, so the entry was refused. HTTP 403. |
| HTTP 429, message `Rate limit exceeded` | FlintTrade `@rate_limit` on the order proxy. No `RATE_LIMIT_EXCEEDED` enum. |
| Safety `message` | A safety layer rejected the order; the message names the layer. There is no `SAFETY_LAYER_BLOCK` code; only the overtrading guard adds a `code`. Operator and automate place reach this only after `Laya.admit` allows the requested quantity. |

Automate place admits before SafetySystem with the same verdict. A webhook
place puts `code`, `reason`, `limits`, and (on a clamp) `applied_quantity`
on the dispatcher result; the webhook HTTP receiver wraps a dispatcher
error as HTTP 422 with that result under `data`. A strategy dispatch
raises the server `message` and does not place the reduced quantity.
Modify, cancel, and cancel-all are not admitted as place. Forever,
basket, split, and conditional-trigger place do not submit.
`POST /api/v1/orders/forever` returns HTTP 501
`Orders are placed through /api/v1/orders/place.` and does not call a
broker. A Live bracket with exactly one stop-loss or one target does
submit on `POST /api/v1/orders/bracket`. A GTT body on place, routed
place, exit-all, or that bracket is HTTP 422 `gtt_unsupported` before
that admission.
Chat is not an admission source.
Details of the place path are in [ORDER_SAFETY.md](ORDER_SAFETY.md).

---

## 8. Versioning

The HTTP surface uses URL-segment versioning (`/api/v1/`, `/ft-api/v1/`).
Breaking changes go to `/v2/` and the `/v1/` surface stays alive for at
least one minor release.

See [releases/](releases/) for per-version change notes.
