# Order Safety Notes

FlintTrade is single-operator, self-hosted software. It is not a broker, an
investment adviser, a managed strategy product, a compliance product, or a
service that accepts funds or account access from other people. Nothing in this
repository is financial, investment, tax, legal, or regulatory advice.

## Contents

- [Modes](#modes)
- [Order-Gating Model](#order-gating-model)
- [Decision model admission](#decision-model-admission)
- [Unknown Broker Outcomes](#unknown-broker-outcomes)
- [Safety Layers](#safety-layers)
- [Kill Switch](#kill-switch)
- [AI Orders](#ai-orders)
- [Rust Order Path](#rust-order-path)
- [Audit Logging](#audit-logging)
- [Rate Limits](#rate-limits)
- [Sessions And Credentials](#sessions-and-credentials)
- [Remote Devices](#remote-devices)
- [Market Metadata](#market-metadata)
- [Operator Checklist](#operator-checklist)

This page describes the technical safety controls FlintTrade applies when an
operator enables an order-capable integration. Broker, exchange, tax, and
regulatory responsibilities remain with the operator and their broker.

## Modes

FlintTrade has two modes, **Practice** and **Live**, and both need a broker
connection. There is no Example or Demo mode, and the desk makes up no
market data: with no broker connected it has no mode and its market widgets
show "No market data. Connect a broker." The desk opens Practice only when the
engine's answer, read in the last 30 seconds, is Practice with Live locked
and at least one broker connected.

- **Practice** fills simulated orders against live prices from the
  connected broker. No real money moves. At the configured square-off time
  on a trading day, Practice closes open intraday (MIS) positions at their
  live price and cancels resting MIS orders, as a broker would (#626).
  Shares, futures and options, and MCX each have their own time, Upstox's
  by default. The price must be a tick no older than 120 seconds; a position with
  no fresh price stays open, is logged and is tried again on the next
  check. NRML and CNC positions and orders are not touched.
- **Live** places real orders. It stays locked until the Rust order path
  meets the unlock criteria in [Rust Order Path](#rust-order-path). The desk
  shows Live locked and has no control to choose it.

The mode changes only from a screen. `POST /v1/auth/mode` and
`POST /v1/auth/live` refuse the REST API key (`X-API-Key`) and in-process
automation with HTTP 403 `mode_switch_screen_only` before they read the
body, the PIN or the session, so a refused call changes nothing. A mode that
cannot be read sends nothing: the engine refuses a missing claim with
HTTP 401 and an unknown or non-text claim with HTTP 400, and the desk sends no
order without a fresh Practice reading.

## Order-Gating Model

Exchange, broker, and product order rules (option market and stop-market
orders, stop-loss gaps, price ranges, broker order-rate windows) are listed
in [Broker and Exchange Order Rules](BROKER_AND_EXCHANGE_RULES.md).

**Placement.** Every order FlintTrade submits goes through admission
when it's placed. The HTTP routes that submit an order are
`POST /api/v1/orders/place`, `POST /api/v1/orders/<broker>/place`,
`POST /api/v1/positions/exit-all`, and `POST /api/v1/orders/bracket`
when the body has exactly one stop-loss or one target. Each bracket leg
is admitted, then placed through SafetySystem, `gate_order`, and
`BrokerRouter`. Practice on that route is HTTP 403 `practice_unsupported`
with the Python engine; the Rust one takes it and watches the exits itself.
GTT, a broker-held variety, a stop-loss and a target together, and a
trailing stop are refused before that admission. Operator and automate
place (core `/orders/place`, strategy dispatch, and webhook place) share
the admission below. `place-smart`, `open-position`, and `close-position`
are not mounted. The Practice sandbox has no place or square-off route.
Settings → Practice does not place.

1. The mode guard runs first. The mode is the session's signed claim; a
   missing claim is HTTP 401 and an unreadable or unknown one HTTP 400, and
   neither falls back to Practice or Live. A `X-FlintTrade-Mode` header that
   disagrees with the claim is HTTP 403; the desk sends `practice` on every
   Practice order, so a Live session is refused there. The claim changes
   only from a screen: `POST /v1/auth/mode` and `POST /v1/auth/live` refuse
   the REST API key and in-process automation with HTTP 403
   `mode_switch_screen_only`. There is no Example mode. A session that still
   carries the retired `explore` claim is HTTP 403 `mode_blocked`
   (`Orders are not available for Example. Switch to Practice or Live to trade.`)
   and does not enter `Laya.admit`. This guard is the server path. The desk
   makes up no fill and no order id.
2. `Laya.admit` then admits or refuses the proposal. A refusal
   (`decision_model_denied`) or a quantity clamp (`decision_model_clamp`) stops before
   SafetySystem on Live and before the native sandbox on Practice.
   Neither quantity is placed.
3. An allowed Live place runs `SafetySystem.check_order` in runtime order
   L5 → L4 → L1 → L2 → L3 (kill switch, daily P&L, field validation,
   position limits, portfolio risk), then, for a new entry that is not a
   strict reduction, the [overtrading guard](#overtrading-guard).
4. `gate_order` then mints the `SafetyContext` bound to that order and the
   selector-bound principal. It does not re-run the layer checks.
   `gate_order` remains the only mint after an allowed Live place.
5. `BrokerRouter.place_order` runs, in this order: the session provider
   applies the account ACL and a read-only broker session is refused;
   `_verify_safety` re-HMACs the `SafetyContext`, matches it field by field
   against this order, mode, caller, actor and resolved broker account, and
   consumes the one-shot gate; the order rules and the broker's order budget
   (`OrderRuleRefused`, `OrderBudgetExceeded`); the exit cap, which reads
   the broker's net position for the contract just before dispatch, cuts an
   exit to it and refuses an exit when the position is flat or on the same
   side (a position that cannot be read refuses the order); the algo tag;
   and the order rate cap in [Rate Limits](#rate-limits). Only then is the
   attempt written to the lifecycle ledger and the adapter called.

An allowed Practice place is admitted, then, for a new entry, passes the
[overtrading guard](#overtrading-guard), then goes to the native sandbox. It
does not enter SafetySystem, `gate_order`, or `BrokerRouter`. Before the decision model,
a quantity that is not a positive multiple of the lot is refused with
HTTP 400 `quantity_admission`. The Order Pad shows the lot sentence
once, inline:
`Quantity must be a multiple of the lot size (N).`
`N` is that contract's lot. It is not a published constant. A missing
verified lot is a different sentence, also shown once, inline:
`Not placed. The lot size for <name> isn't verified.`
`<name>` is the underlying, for example NIFTY for NIFTY 24500 CE. The Practice sandbox returns
that sentence as HTTP 400 with `status: error` and no `code` field, and
it does not fill the order. NIFTY 1,800, BANKNIFTY 600, FINNIFTY 1,200,
MIDCPNIFTY 2,800, NIFTYNXT50 600, and NIFTYFPI 8,500 each refuse an order
above the cap, with HTTP 400 and code `quantity_admission`. A broker
`freeze_qty` on the order refuses the same way and is used ahead of that
table. `message` is `Max {cap} per order for {symbol}. Place smaller orders.`
`{cap}` is the limit rounded down to a whole number of lots when the lot
size is known, and the limit itself when it is not. `{symbol}` is the
underlying, or `this contract` when the symbol is empty. The order is
not split. SENSEX options 1,000, SENSEX futures 500, BANKEX options 900, BANKEX futures 600, and SENSEX50 options and futures 1,800, from BSE notices 20230621-48, 20230526-54 and 20231201-16, refuse the
same way when the broker sends no `freeze_qty`, in Live and Practice.
The values are compared with the quantity in units. The routed place route is Live only and uses the same
Live admission. Modify and cancel are not this admission. `POST /api/v1/orders/cancel-all` only
cancels. A body with `"variety": "gtt"` is HTTP 422 `gtt_unsupported`
before the decision model, SafetySystem, and any broker call, on place, routed place,
exit-all, and a bracket. The message is `Not placed. GTT orders aren't supported right now.`
No submit route reaches a broker forever or super-order endpoint. The
Kotak Neo adapter refuses a `gtt` place. `POST /api/v1/orders/forever` returns
HTTP 501 `Orders are placed through /api/v1/orders/place.` and does not
call a broker. Practice and Live both refuse that variety before the
sandbox or a broker. The Order Pad GTT option stays visible and disabled,
with the tooltip `GTT orders aren't supported right now.`

**Regular modify and cancel:**

1. Ordinary modify and cancel are blocked while Layer 5 is latched. A
   cancellation can remove a protective exit, so it is not exempt. On the
   Rust order routes your own cancels and exits still go (see the kill
   switch below).
2. A risk-increasing modify also runs `SafetySystem.check_order` on the
   proposed order. A proven no-increase modify and a cancel skip that chain.
3. `gate_order` mints the `SafetyContext` over the canonical fingerprint
   (`_op` is `modify` or `cancel`).
4. `BrokerRouter.modify_order` / `cancel_order` re-verify and consume the
   gate.

**Extended verbs** (forever modify/cancel, super-order, conditional
trigger modify/cancel, convert, exit-all, reducing, multi, cancel-all,
smart-cancel). Exit-all is a submit route: the server records a
reduce-only proof for each open contract before `exit_all_positions`.
Forever, basket, split, and trigger *place* are not submit routes.

1. Risk-increasing legs still run `SafetySystem.check_order` where the
   route admits exposure.
2. `gate_broker_write` mints the `SafetyContext` (it delegates to
   `gate_order`, which remains the sole mint). The verb must be listed in
   `GATED_WRITE_VERBS` and `payload["_op"]` must equal the verb.
3. `BrokerRouter.execute_gated` re-verifies and dispatches.

New integrations must preserve this split. Do not invent a third path, and
do not send an extended verb through `gate_order` alone.

<a id="decision-model-admission"></a>

## Decision model admission

An operator or automate proposal is admitted or refused as a typed verdict
with `allow`, `reason`, and `limits`. The decision model does not place an order and does
not mint the one-shot write ticket. `gate_order` remains the only mint.
Chat may suggest and explain only. Cloud AI runs only through the
operator's ChatGPT sign-in with Codex, and local AI runs in Unsloth Studio,
connected by its address and an API key. FlintTrade runs no MCP server for
outside agents. Chat is not an admission source, and Chat downtime does not
close Live. AI that places orders follows [AI Orders](#ai-orders).

Operator and automate place run the mode guard, then `Laya.admit`.
**Live** place then runs SafetySystem L1–L5, `gate_order`, and
`BrokerRouter`. The decision model does not replace those layers, and `gate_order`
remains the only mint after an allowed Live place. **Practice** place is
admitted before the sandbox and does not enter SafetySystem, `gate_order`,
or `BrokerRouter`. A retired `explore` claim stays `mode_blocked` before admit. A refusal
(`decision_model_denied`) or a quantity clamp (`decision_model_clamp`) stops before
SafetySystem on Live and before the sandbox on Practice. A clamp names
the reduced quantity. Neither size is placed. Order Pad and Quick Trade
require the operator to place that reduced quantity. An automate clamp is
a dispatcher error and does not place the reduced quantity on its own.
Chat is not an admission source. Modify, cancel, and cancel-all are not
admitted as place. Forever place, basket, split, and conditional-trigger
place do not submit. A Live bracket with exactly one stop-loss or one
target does submit. A GTT body is refused on every submit route
before decision-model admission and SafetySystem. No submit route reaches a broker
forever or super-order endpoint. The Kotak Neo adapter refuses a `gtt` place.

Admission order is fixed. Down is checked first. The existing hard rules
then run unchanged (source, mode, symbol, side, quantity, price, trigger).
Only after those rules pass does the decision model ask typed A/B questions about free
text: whether a note states a reason, whether it shows tilt or revenge, and
whether the stated plan contradicts the order side. Expiry, quantity, price,
and symbol are not sent to the model. Thresholds sit on option probabilities
in the versioned `laya_policy.toml`. There is no confidence field in the
gate. The model can deny or clamp. It cannot raise a quantity or overturn a
rule refusal. An unreachable host, a timeout, a malformed response, or a
revision or digest mismatch is Down. Down refuses Practice as well as Live.
Down copy is the same in every mode: the Status line is "Decision model is down. New orders are paused until it's ready. Closing positions still works." and a refused new order is "Not placed. Decision model is down. Start it from Status." A non-exit order is HTTP 403. That refusal carries no quantity ceiling. A Practice
refusal never says Live. When the decision model is Ready
or Degraded and a Live place is refused only because Live is not qualified,
the reason is "Decision model not qualified for Live. Use Practice." An uncertain answer, including an empty note, clamps in
Practice and denies in Live. It is not a hard reject. The Practice server
reason is "Decision model uncertain. Quantity held to the tighter limit."
The Live server reason is "Decision model uncertain. Live stays closed." On a
denial, Order Pad, Positions and Quick Trade show that server reason as one line inside one
alert (`role="alert"`), the only live region, then ` Max quantity N.` when the server sends a quantity limit. There is no headline. The desk
does not auto-place. A clamp is only when the requested quantity is
greater than the allowed one. Order Pad and Quick Trade show "Not placed. Decision model allows up to N." with Place N and Cancel. Place N sends that
quantity. On Order Pad, "Review Practice order" then shows the placed
quantity. Place 1 on "Not placed. Decision model allows up to 1." places, because
that request is already at the allowed quantity.

Chip reason codes are `not_started` (Not started), `stopped` (Stopped),
`port_in_use` (`Port <n> in use`), `still_loading` (Still loading),
`downloading` (`Downloading the model · X of Y GB`), `download_failed`
(Can't download the model), `unreachable` (Unreachable), `unverified`
(Can't verify the model), `wrong_revision` (Wrong model version),
`key_rejected` (Can't reach the decision model), and `key_missing` (API key file missing. Set `FLINTTRADE_DECISION_MODEL_API_KEY_FILE`.). A health check does not replace `key_missing` with Not started. `<n>` is the managed decision-model port. For
`not_started`, `stopped`, `port_in_use`, `still_loading`, and
`unreachable`, the tooltip is the label followed by
`. Next: python -m flinttrade_core.laya_runtime start`. `downloading`
has no tooltip and no Next line, and it is not Still loading. The
`download_failed` tooltip is "Check your connection, then start the decision model again."
`downloading` and `download_failed` use the status word Down. Orders are
refused with "Not placed. Decision model is down. Start it from Status."
The `unverified` tooltip is "Installed model doesn't match the pinned version. Restart the decision model. If it repeats, reinstall the model." That code applies when this start did not download. A failed download,
including one over an older unverified snapshot, is `download_failed`
("Can't download the model"). The `wrong_revision` tooltip is `Wrong model loaded. Expected {pinned id}.` That code is only a real mismatch: a complete
download whose files do not match the pin, a snapshot already on disk
that this start is not replacing, or a running managed decision-model process that reports
another revision or digest. A dropped connection, a partial download, or
a failed download or swap, including one that puts the previous
checkpoint back, is not this code. The
`key_rejected` tooltip is "Decision model restarted with a new key. Reconnecting…"
The chip stays Down and orders are refused. When a place is refused
because the decision model cannot be reached, or because it rejects the key, the chip
updates on that same order: Unreachable, or Can't reach the decision model. The
refusal text stays "Not placed. Decision model is down. Start it from Status."
Every chip-Down refusal reads that sentence.

`identity_absent` is not a chip code. When the chip is Ready and a single
decision carries no proof, the refusal code is `decision_model_unverified` and the
refusal reads "Not placed. Decision model not verified. Try again."

On each managed decision-model start FlintTrade hashes `model.safetensors` and every
file in `[checkpoint.manifest]` before launch. The runtime record holds
the sha256, pid, and start token, and the inode, size, and modification
time of the weights file and of each pinned file
(`<workspace>/runtime/laya/verification.json`, with the token and pid
also in `run.json`). Every `stop` deletes that record, as does a start
that fails after it was written. A record from an earlier run is
rejected. A decision without `revision` or `sha256` is checked against
that record for both admitted and clamped orders. The decision log is
`<workspace>/runtime/laya/decisions.jsonl`. It records `proof=decision`
or `proof=runtime`. An admitted Practice place with an empty note skips
the model and writes one line, `effect=clamp` with `failure=note_absent`
and no proof, including when the quantity already fits. When this run's
record stood in, each model allow keeps its own `effect=allow`
`proof=runtime` line. There is no dedupe. A model decision with no proof is refused with "Not placed. Decision model not verified. Try again." A health document that
omits the digest is Ready when that record matches the pin. If the
record cannot be checked, the chip reason is `unverified`. Stopping the
managed decision-model process records Down before an in-flight probe can publish Ready. Desk
place surfaces go through this admission. The decision model is not Ready by default.

The pins live in
`packages/services/engine/src/flinttrade_engine/laya_policy.toml`.
`[checkpoint]` names `revision` beside `sha256`, and the weights file `model.safetensors`.
`[checkpoint.manifest]` pins these files by sha256: `rl_agent_config.json`,
`encoder/config.json`, `tokenizer/tokenizer_config.json`, and
`tokenizer/tokenizer.json`. FlintTrade hashes each of them before launch.
When the files are already on disk and this start is not replacing them,
a missing pinned file, a shard index (`model.safetensors.index.json`),
or any extra weights file or other file the launcher could read shows
Can't verify the model (`unverified`) and the managed decision-model process does not start. A
changed byte in a snapshot that this start is not replacing shows Wrong
model version (`wrong_revision`) and the managed decision-model process does not start. A changed
byte in the runtime checkpoint starts the download below; the managed decision-model process does
not start on that tree. The decision model does not reach Ready in these cases. `start`
downloads the commit in `[checkpoint] revision`, not the model repository's
default branch, into `<workspace>/runtime/laya/staging` when the weights
file or a manifest file is not on disk, and when the runtime checkpoint
is on disk but its hashes are not the pin. The download does not start
the managed decision-model process. That download sets `HF_HOME` to
`<workspace>/runtime/laya/hf-home` and `HF_HUB_DISABLE_XET=1`, so transfer
logs stay out of the shared cache. The model is about 2.37 GB, and that
size is reported once. While it runs, including a pin change, the chip is
`Downloading the model · X of Y GB` (for example `Downloading the model · 1.2 of 3.4 GB`) and the status word is Down. There
is no Updating label. When no checkpoint is already there, a full match
renames staging onto `<workspace>/runtime/laya/checkpoint`. When a
checkpoint is already there, the current copy stays in place until the
new files match. On a full match that checkpoint is renamed aside to
`checkpoint.old-<random>` in the same runtime directory, staging is
renamed onto `checkpoint`, then the old copy is deleted. Hub access stays
off for that launch. If that second rename fails, the old checkpoint is
renamed back and the chip is `download_failed` ("Can't download the
model"), not `wrong_revision`. A complete download whose files do not
match the pin is `wrong_revision`, staging is deleted, and the checkpoint
already on disk stays. An extra loadable file in a complete download is
`unverified`. A dropped connection, a partial or missing file, or a read
error is also `download_failed`. The managed decision-model process does not start on files that
do not match the pin. If the download does not finish, the chip is `download_failed`, not
`wrong_revision` and not `unverified`, whatever older snapshot is on
disk. `unverified` stays when this start did not download. A snapshot
already on disk is `wrong_revision` only when this start did not
download. Those failures delete the staging directory and leave the shared
model cache alone. Leftover staging directories and `checkpoint.old-*`
copies are removed at the start of `start` once a checkpoint is in place,
with no chip change and no message. If `checkpoint` is missing and one or
more `checkpoint.old-*` copies remain, the last `checkpoint.old-*` name
is restored onto `checkpoint` and any other aside copies are removed. If that restore
fails, the aside copy stays where it is and that cleanup is skipped. A
copy that was restored is then checked against the pin. If it does not
match, the managed decision-model process does not start on it; the pinned download runs
instead, and a failed download leaves `download_failed` with that copy
still on disk.
A verified boot
sets `FLINTTRADE_DECISION_MODEL_WEIGHTS_PATH` to that hashed weights file. A model already in
the standard Hugging Face cache is accepted. When that file is the cache
symlink (`snapshots/<revision>/model.safetensors` into `blobs/`), the
launch path is the snapshot file, not the blob. A blob path is still
refused. The boot runs offline
(`HF_HUB_OFFLINE=1`, `TRANSFORMERS_OFFLINE=1`). It does not pass a repo
id or a revision. When the managed decision-model process health document leaves the revision
empty, FlintTrade fills the pinned revision from the verified manifest, so
the chip leaves Still loading. The launch log line is
`laya weights path=<path> sha256=<digest>`. The recorded inode, size,
and modification time are rechecked, without hashing again, when the decision model
reports Ready and on each watch tick, about every 1.5 seconds. If one
changes, the chip shows Can't verify the model and the log line is
`laya weights path=<path> changed=<field>`, where `<field>` is `inode`,
`size`, `mtime`, or a comma-separated list of those. The same watch
reads the pid file (the process id file under `runtime/laya`), the key file
(`runtime/laya/api.key`), and the runtime record, so a command-line
stop or start, or a key rotation, is reconciled by that watch. The desk
polls `GET /api/v1/ping` every 1.5 seconds. That ping reconciles the
pid, the key, and the runtime record the same way an order does, so the
chip and the order gate read the same state. A stop or a start shows on
the chip by the next 1.5-second check. After Start decision model, until the ping confirms
the new state, the chip says Checking in the neutral colour and the
popover says Checking decision model…. It does not show a stale Ready during that
wait. An admitted place while the chip is not Ready or Degraded also
shows Checking until the next ping. A confirmed first load still says Still loading. A place refused
with exactly "Not placed. Decision model is down. Start it from Status." sets
the chip to Down on that response. The refusal line stays that sentence.
New orders stay paused. A reduce-only close is unchanged.

When decision status is Down, the desk opens incident class `decision_model` ("Decision model is down. New orders are paused until it's ready. Closing positions still works.").
That class closes a new Live place on the shared
client place path. The server decides reduce-only. A client flag is ignored.
A close qualifies inside either place route when it reduces the same contract without changing its sign. Its opposite-side quantity cannot exceed the open quantity minus pending exits. On Live, available position and broker-order books must establish that bound; this desk’s pending exits also count. Missing, malformed or contradictory books cannot establish a reduce-only close or known flatness. There is no unreadable-book fallback.

The decision model records a qualifying close with proof kind `reduce_only` and does not deny or clamp it. Down and Degraded do not block that verified close. Live still runs SafetySystem after the record. A second exit on the same exact broker account and contract, while this desk’s earlier exit remains unfilled, returns HTTP 409 `exit_pending`: `"Not placed. An exit for <symbol> is already pending. Wait for it to fill, or cancel it and try again."`

Practice uses that code on the Practice book. On Live, readable broker evidence and this desk’s retained reservations determine the refusal. If a retained exit exists but broker orders are unavailable, the response is HTTP 409 `exit_orders_unreadable`: `"Not placed. Broker orders for <symbol> are unavailable. Reconcile them before another exit."` The response’s `message` and `reason` contain the same text. The label is the symbol, or `this contract` when the symbol is empty.
The Positions row shows **Exit pending** for the unfilled-exit case. A position whose sign flips after the broker book has
loaded keeps that row, tagged **Unexpected**, and the book shows
`Position changed after your broker's orders loaded. You're now <long or short> <quantity> <symbol>. Close it if that wasn't intended.`
until dismissed.
Anything that would flip or add to a position takes the full admit.
`POST /api/v1/positions/exit-all` requires a server-side reducing proof before requesting exits. Unavailable position evidence returns HTTP 503; ambiguous evidence returns HTTP 409. Neither response sends a square-off. An accepted exit-all or reducing place means requested, not filled or flat: check broker positions and orders for the outcome.

`POST /api/v1/orders/cancel-all` requests cancellation only. Cancellation acknowledgement does not establish terminal cancellation or closed exposure. Layer 5 also requests exits after resting-order cancellation; those emergency paths remain reachable while the decision model is Down. Only independently confirmed reducing execution may be described as closed.
Broker may stay **Connected** or **Connected (read)**. The decision model starts Down.
`GET /health` records Ready, Degraded, or Down from the opt-in managed decision-model process when
one is registered. The desk polls `GET /api/v1/ping` every 1.5 seconds. That ping reconciles the watched pid, key, and runtime record the same way an order does, then
publishes Live-facing `decision_model`, sidecar `decision_model_practice`,
`decision_model_live_qualified`, `decision_model_reason`, and `decision_model_port`. It does not invent Ready. The decision-model chip label follows
the current mode, so Practice shows the managed decision-model process and does not read Down while
Practice orders are being admitted. During the first load the chip says
Still loading. "Not qualified for Live" is the chip tooltip and the popover
line when the managed decision-model process is up and Live is not qualified. A base checkpoint is not
qualified for Live, so Live stays Down until a qualification record exists
for the exact model revision, weight digest, and policy version
(`EvidenceUseScope.LIVE_DECISION`). Practice can be Ready or Degraded from
the same probe. Degraded does not open that class and does not mute Live.
Degraded enforces the tighter quantity ceiling and the desk says so. Down
does not add a second deny under a Live control that is already muted.
Other Live write verbs still reach SafetySystem without this admission.
Other Practice verbs go straight to the sandbox. The managed decision-model process install is in
[DEVELOPER_GUIDE.md](DEVELOPER_GUIDE.md#decision-model-process).
Operator steps are in [Start the decision model](USER_GUIDE.md#start-the-decision-model).

| Concern | Automate risk note | SafetySystem | Ticket guards | Decision model |
| --- | --- | --- | --- | --- |
| Allow or deny | `allowed` and `reason` | L1–L5 pass or fail | refusal string | verdict `allow` and `reason` |
| Size | `position_qty` | L1 quantity, L2 limits | lot multiple | `limits.max_quantity` |
| Price | stop and target | L1 price band | limit and trigger present | price and trigger present |
| Mode | not modelled | mode guard | no mode, no order | a retired `explore` claim stays `mode_blocked` before admit; Down refuses the proposal |
| Book, margin, Greeks, daily loss, kill | daily loss is agent config | L2–L5 | not present | not owned |

The automate risk note is not this admission. Lot size, the price band,
margin, Greeks, daily loss, and the kill switch stay where they are.

## Unknown Broker Outcomes

If adapter entry occurred but FlintTrade could not persist or receive the
broker acknowledgement, the lifecycle ledger records `OUTCOME_UNKNOWN` and
blocks later normal writes. A clean broker snapshot never clears that state:
the order may have filled and disappeared or may use an identifier FlintTrade
did not receive.

Recovery is an operator decision in the Reconciliation widget. The operator
must inspect the broker, use an authenticated PIN-unlocked Live session, own
the exact broker/account selector, and type the decision, selector and attempt
ID exactly. Before accepting a new decision, FlintTrade forces reconciliation
for only that selector and requires the resulting snapshot generation to be
durably adopted. Finalisation revalidates the same evidence under the outcome
lease so a newer conflicting snapshot cannot be ignored. Snapshot timestamps
are monotonic: older snapshots and same-time snapshots with different content
fail closed. Every broker-observed material order identity is retained as an
immutable, generation-scoped observation, so a later changed or empty snapshot
cannot erase earlier matching evidence. The public diff is cryptographically
bound to recursively frozen private broker/local snapshots and rebuilt before
persistence and again before adoption. Malformed, mutated, or mismatched
reconciliation reports are rejected rather than interpreted as clean.

For applied placements, every supplied broker ID must have been first observed
after the attempt was invoked and must match all material persisted identity
fields. Basket IDs are bound to explicit child indexes rather than inferred
from list order; a partial decision must partition every child into applied and
not-applied sets. Modify and cancel decisions use operation-specific state
evidence. A cancel-pending state, a mixed modify state, missing broker fields,
an `UNKNOWN` material marker, or an operation for which the ledger did not
persist enough evidence remains blocked. Broker normalisers do not substitute
zero for an omitted numeric order field; an explicit zero remains valid and an
omitted or malformed value remains unavailable.

FlintTrade first persists the immutable decision as `PENDING_AUDIT`, fsyncs a
hash-chained audit event and independently verifies its receipt. The ledger
then commits `CONFIRMED_APPLIED`, `CONFIRMED_NOT_APPLIED`, or
`CONFIRMED_PARTIAL` together with the local order-state update, but retains a
durable `PENDING_ROUTER_CLEAR` record until the current router removes only
that attempt's fault. Completion requires a verifiable receipt bound to the
resolution, attempt, selector, and exact current-router generation; a boolean,
missing, stale, or mismatched proof fails closed. A `PENDING_AUDIT` retry must
obtain a newer exact-selector
generation; the ledger archives the prior pending revision and creates a new
resolution ID. A `PENDING_ROUTER_CLEAR` retry resumes the already committed
decision without another broker read. Other
unknown attempts and unrelated critical ledger health, including conservatively
migrated legacy faults, continue to block normal writes. Recovery performs no
broker mutation and emergency reducing writes remain on the gated path.

The terminal rejects malformed or contradictory status, report, success and
structured-error envelopes before changing cached state or showing a healthy
result. Attempt identity, canonical outcome, status, booleans and authorised
remaining-outcome counts are runtime-validated. Authentication transitions
retire the entire QueryClient generation, so callbacks from an older principal
can finish only against the retired client and cannot repopulate the next
principal's cache.

If task cancellation or another `BaseException` crosses a broker-write boundary
after adapter invocation, the attempt is durably marked `OUTCOME_UNKNOWN` before
the exception is re-raised. Audit appends repair and fsync a torn tail in the
newest plain chain segment, including across a date rollover, before extending
the chain; archive compression uses a same-directory,
fsynced atomic replacement so a crash preserves either the source or a complete
archive.

## Safety Layers

`SafetySystem.check_order` runs the layers in this order and stops at the
first refusal: L5, L4, L1, L2, L3. The defaults below are `SafetyConfig`'s.

| Layer | Purpose | Examples |
|---|---|---|
| L5 Kill switch | Stop order-capable workflows, cancel open orders, and request position flattening where supported. | Explicit screen control or API endpoint. Checked first. |
| L4 Daily P&L | Pause or hard-stop subsequent new orders when daily loss thresholds are hit. | Default pause at 3 % and hard stop at 15 % of the frozen opening capital; no broker-side cancel or flatten. A strict reduction passes, so a position can always be closed on a losing day. |
| L1 Order validation | Reject malformed or disallowed orders before routing. | Tradeable exchange, market hours, market and stop-market orders refused while entry is limit only, symbol, positive quantity within the exchange cap (NSE and BSE 50,000; NFO and BFO 5,000; CDS and BCD 10,000; NCDEX and NCO 5,000; MCX 1,000), the same cap on a second leg, validity (`DAY`, `IOC`, `GTC`, `GTD`, `EOS`), and a LIMIT or SL price within 5 % of the last price. |
| L2 Position limits | Prevent local workflows from exceeding configured exposure. | Default max five open positions and 60 % margin-use guard; a strict reduction passes. |
| L3 Portfolio risk | Cap book-level Greek exposure. | Net delta within ±500 and net vega within ±10,000. A strict reduction passes. |

The Rust app's L1 holds a price only on the side that fills badly (a buy above
the last price, or a sell below it), by 5 % or ₹2, whichever is larger.

Beside the layers, the account-level MTM circuit breaker
(`MTMCircuitBreaker`) latches for the trading day and flattens through the
gated emergency path. `flinttrade_core.live_loss_watch` gives it its numbers:
while a market is open, it measures the day of every account FlintTrade has
sent a Live order to, every 30 seconds, from the same fills, positions and
prices as L4.

- The limit is the second loss step saved in the order limits: by default 5 %
  of the day's opening money or ₹50,000, whichever is lower. A step set to 0 is
  off, and with both off nothing is closed.
- If the saved limits stop reading, the last ones read still hold. If they
  have not been read since start-up, nothing is closed and the log says so.
- A day that cannot be measured closes nothing and is logged, then measured
  again on the next round. Without a holiday calendar the usual weekday hours
  apply, so a missing calendar does not disarm the exit.
- A close that did not finish is asked for again, at growing intervals up to
  10 minutes.

An account that never sent a Live order from FlintTrade is not read or closed.
Live stays locked: no build sends a Live order yet, so this protects a path
that is not open.

`safety.py` also defines an intraday (MIS) block list, empty by default; no
order route calls it. Its Rust port is `flinttrade_core::safety::intraday`.

### Overtrading guard

The overtrading guard (`OvertradingGuard`) is on for new entries in Live
and in Practice. Its defaults are `OvertradingConfig`'s; they are not read
from settings, and nothing on a screen changes them:

| Rule | Default | Refusal code |
|---|---|---|
| Pause every symbol after losing trades in a row | 3 losses pause new entries for 300 seconds | `overtrading_paused` |
| Cooldown between entries on the same symbol | 60 seconds | `overtrading_cooldown` |
| Entries per symbol per IST date | 10 (0 is no limit) | `overtrading_daily_limit` |
| Hold warning | logged after 6 hours, never refuses | none |

The pause is checked first, then the cooldown, then the daily count. A
trade that does not lose ends the streak but not a pause already running.
The count starts again on each IST date.

- **Live.** `SafetySystem.check_order` runs the guard after L5, L4, L1, L2
  and L3 have passed, as `OVERTRADE`, with one guard per account selector
  (`adapter:account`). It runs on the entries of the core place route
  (`/api/v1/orders/place`, the routed place, native autonomy and approved
  agent orders), a webhook place, strategy dispatch, each live agent order
  and a bracket's entry leg. The smart-route start places nothing and does
  not run it. An order another layer refuses is not counted. An
  entry the guard allows starts its cooldown and counts at once, so two
  entries racing for one symbol cannot both pass. When the router refuses
  the entry before the broker is called, or the gate cannot be minted, the
  entry is given back. A refusal is HTTP 403 with `code` and the message
  `Order blocked by safety system [OVERTRADE]: <reason>`.
- **Practice.** The place route runs the same guard after the decision
  model and before the sandbox, one guard per Practice book, with the same
  403, code and message. An entry the sandbox rejects, or one cancelled
  because its tick subscription failed, is given back. The Rust order routes
  refuse a resting order that has no live price before the guard counts it
  (HTTP 503, `practice_prices_unavailable`).
- **Exits are never checked or counted.** Blocking an exit adds risk. On
  Live an order that is a strict reduction of the broker's position for
  that contract (the classification L1 and L2 already use) skips the guard;
  a flip through flat is an entry. On Practice an order the reduce-only
  check proves is an exit skips it. A bracket's protective exit leg, the
  exit-all and kill-switch reductions, emergency writes, the Practice MIS
  square-off, Practice exits and expiry settlement never reach the guard.
- **Loss streak.** Practice feeds the streak from every fill that closes
  quantity in its book (orders, resting fills, exits, square-off and
  settlement), with that fill's gross realised P&L. The Rust order routes
  work a Live account's streak out again before each entry, from the
  positions the day began with and every fill since, one result for each
  order that closed something. A contract whose fills don't add up to what
  the account holds is left out, such as one moved from intraday to
  delivery. No broker's fills are read yet, so on Live the pause does not
  start until they are; the Python engine never feeds it.
- If the guard itself fails, the entry is refused with
  `overtrading_unavailable` and nothing is sent. The guard keeps its state in
  memory: a restart clears every cooldown, count and pause.
- The desk shows the engine's message as sent; there is no separate desk
  word for these codes.

## Kill Switch

Kill switch triggers for the engine's Layer 5:

- API: `POST /api/v1/safety/kill-switch` to latch Layer 5 (JSON body
  `{ "reason": "…" }`). `DELETE /api/v1/safety/kill-switch` resets it after
  emergency actions complete. There is no `/activate` suffix.
- Desk: **Kill switch** in the top bar, the Safety widget and
  Ctrl+Shift+K (Cmd on a Mac), which only stops new orders.
- Screen: the Kill Switch control on the frozen web terminal (Live mode
  only), and Activate / Reset on `/automate` → Settings, until the desk
  takes them over.

There is no Telegram trigger. The owner dropped Telegram, and the phone app
replaces it. The Python engine still carries the old Telegram bot and its
`/kill` command until the Python engine is retired; it is not carried into
the Rust app.

With the Rust order routes on there is one kill switch, for Practice and Live,
with two buttons:

- **Stop new orders** refuses every new order. Open positions and resting
  orders stay as they are, so a resting order can still fill.
- **Stop and close everything** also cancels what rests and closes what is
  open, in the account the press was made in: a Practice press closes the
  Practice account only and says so; a Live press closes Live and Practice.
  In Practice, what has no live price, or whose market is closed, is closed as
  soon as it can be, and stopping again meanwhile does not call that off. Live
  accounts get one run for each press: what is left open is reported, and
  closed by pressing it again or at the broker.

Any signed-in session can press it, in either mode, from any device. It is
saved, so it stays on through a restart. Turning it off takes the PIN on a
signed-in screen (with no PIN set, none is asked) or, when Live accounts were
closed with it or that isn't known, the unlocked Live mode. While it is on you
can still cancel your own orders and close your own positions, in Practice and
in Live: an order goes only when the account proves it closes a position. An
AI can do neither. While the second button is closing Live accounts, your own
orders wait until it has finished (HTTP 409, `kill_switch_closing`), so that
nothing is closed twice. The Python engine has only
the second button: it refuses `"action": "stop"` with 400 rather than closing
anything.

The desk's switch is the engine's when the engine shares it. A press stops this
desk's new orders at once, before the engine answers. A stop is sent again
every few seconds until the engine has it, also after signing in again; the
desk signs out when it locks, so the shortcut then stops this desk only. A
close is sent once: if it can't be sent or its answer is lost, the desk says
so and keeps only the stop. The desk closes Practice only. With an engine on its older routes, the desk's
switch is its own and does not latch the engine's Layer 5. The desk's MTM
breaker (₹25,000 day loss on the Practice account's MTM, checked each time the
account is read and before every order) runs only while the engine keeps no
order limits; otherwise the two loss steps of the limits take its place.
Whichever stops the desk, an order that only closes an open Practice position
still goes.

The percentage-based Layer 4 daily-loss thresholds do not activate this kill
switch. They latch new-order admission until manually reset. Automatic
account-level flattening, when enabled, is owned separately by the authoritative
rupee MTM circuit breaker.

The kill switch applies to every order, AI orders included. It is a local
software control. It should be paired with broker-side limits, broker-side
position checks, and manual review of live-mode settings.

## AI Orders

AI is off by default. On the Rust order routes it may place orders without
waiting for your approval on each one, and Live also needs
[a permission given on the desk](#ai-trading-in-live). Live is still locked,
and no AI is connected to these routes yet. These limits always apply:

- Every AI order passes the same checks as yours: the lots limit, the
  decision model, the five safety layers, the overtrading guard, the order
  gate and the broker write router. No step can be skipped.
- Where the decision model only warns you, it stops an AI's order. It also
  stops one when it can't answer.
- The kill switch stops AI completely, closing and cancelling included.
- AI keeps to your account's limits. One you have switched off holds AI at
  its starting value: entries paused at a day's loss of 3%, and 10 entries a
  day in one contract. A day's profit or loss that can't be read refuses the
  order.
- One lot per AI order unless you raise it, in whole lots, and never above
  your own limit. The Practice agent keeps to the same limit for a new order;
  closing a position has none.
- Every Live order is a LIMIT, or a stop with a limit, within the price band.
  MARKET is refused.
- The order says which AI sent it: `ai:codex` (cloud AI through your ChatGPT
  sign-in with Codex) or `ai:studio` (local AI in Unsloth Studio). That is
  signed into the gate.

A stricter policy, `flinttrade_core::ai_orders::AiOrderPolicy` with the AI
order tools in `flinttrade_brokers::ai_tools`, is built and tested, but
nothing calls it.

The Python agent (`autonomous_agent.py`) places nothing without a gated order
executor (L1–L5, `gate_order`, `BrokerRouter`), queues new entries for the
operator's approval when an approval queue is set, stops new entries at a
fixed −₹10,000 daily P&L, sizes one unit and allows 5 trades per symbol.

## Rust Order Path

Phase 9 moves the order path to Rust. Each part is ported from the Python
and pinned by golden vectors recorded from it, and nothing changes a decision
until it is wired in. [RUST.md](RUST.md) has the details.

Merged on main, with nothing calling them yet:

- **Five safety layers** (`flinttrade_core::safety`): L5, L4, L1, L2 and L3
  with `check_order`, matched to `flinttrade_engine.safety` by 405 vectors.
  7 carry the exact-decimal Rust answer (register: `safety-exact-ratio`).
  `check_entry` runs the overtrading guard after them for a new entry that is
  not a strict reduction, as `SafetySystem.check_order` does.
- **Pre-trade guards** (#618): the per-second order cap, a broker's order
  budget and modification cap, the algo tag, the overtrading guard, the MTM
  circuit breaker's latch and the intraday block list. 776 vectors.
- **Gate** (#620): `gate_order`, `gate_broker_write`, the HMAC-SHA256 signed
  `SafetyContext` (10-second expiry), the one-shot gate and the router's
  verification, 511 vectors. Only the gate can make a `SafetyContext`, and a
  context is spent even when its check is refused.
- **Upstox writes** (#622, `flinttrade_brokers`): place, modify and cancel
  behind the gate, with every other broker locked. On Live, MARKET and SL-M
  are refused for every instrument and actor, AI included. A LIMIT needs a
  positive last price and an SL a positive trigger. A buy priced above that,
  or a sell priced below it, by more than 5 % or ₹2, whichever is larger, is
  refused; an exit ticket's SL is held only by the exchange's own gap. A
  market order is refused, not converted. The write router runs: the kill switch and the account's MTM
  latch (an ordinary place, modify or cancel is refused while either holds),
  broker lock, read-only session, gate verification, Practice refused, the
  Live LIMIT-with-band rule, order rules and budget, exit cap, algo tag, rate
  cap, then the write. 194 vectors.
- **Practice fills** (`flinttrade_core::practice`): the Practice book,
  matched to the sandbox over 25 sequences of 178 steps (19,033 values).
- **Order rules** (`flinttrade_core::orders`): rules, freeze limits, lots,
  ticks, expiry and charges.

Merged and running, observe-only:

- **Shadow** (#621): a Rust check beside `SafetySystem.check_order` on every
  Live check and every Practice place. It records whether the Rust check
  would decide the same and changes no decision. The counts are at
  `GET /api/v1/safety/shadow`.

The desk's own `order_gate` sends Practice orders only, of at most the user's
lots limit (5 unless changed or switched off).

The Rust order routes serve every order on Linux and macOS.
`FLINTTRADE_RUST_ORDER_ROUTES=false` goes back to the Python ones, which
Windows still uses. On the Rust routes every Live order stops with
`live_path_locked`, and Practice takes its prices from a signed-in Upstox
account, so someone whose only prices come from Kotak Neo needs the Python
routes for now. They differ from the rules above in how they size an order. An F&O order that adds risk is
at most 5 lots from the user, unless they change that or switch it off, and 1
lot from AI, and never above the exchange's freeze quantity. The lot and the freeze come from the broker's contract file
for the day, not from the request, and an entry whose lot is not in it is
refused. MCX, NCDEX and NCO orders are refused at every broker until the unit
each one counts in is proven.

There, the decision model stops AI orders only. On the user's own order it
warns: the order goes on, and the answer carries the reason as
`decision_model.warning`. It is not asked about an order of theirs with no
note, or about an exit the open position proves.

These limits are settings there, changed on the desk under Settings, Risk and
safety, with the PIN (`PUT /api/v1/safety/limits`). An API key, an AI caller or
an in-process caller cannot change them. They are kept in `order_limits.sqlite`
in the workspace, with each account's day of loss and its overtrading guard, so
a restart changes none of them. While that file cannot be read, no new entry is
placed and a losing day closes nothing; exits go on, and the desk warns. A
backup leaves the file out, so on a new machine the limits start again at the
values below.

| Limit | Starts at | May be |
|---|---|---|
| Lots per order | 5 | 0 (off) to 500, and never above the exchange's freeze |
| Lots per AI order | 1 | 1 to 500, never more than the user's while theirs is on |
| Daily loss that pauses entries | 3% of the day's opening money | 0 (off) to 50% |
| Daily loss that closes everything | 5% of it, or ₹50,000 if that is lower | 0 to 50%, and ₹0 or more; both 0 is off |
| Open positions | 10 | 0 (off) to 100 |
| Margin in use, with the order's own | 60% | 0 (off) to 100% |
| Wait between entries in one contract | 60 seconds | 0 (off) to 3,600 |
| Entries in one contract a day | 10 | 0 (off) to 1,000 |
| Losses in a row that pause entries | 3 | 0 (off) to 100 |
| How long that pause lasts | 300 seconds | 0 (off) to 86,400 |
| Price past the market, on the side that fills badly | 5%, or ₹2 if that is more | 0 to 100%, and ₹0 to ₹1,00,000; both 0 is off |

These are FlintTrade's own limits, so the user may switch any of them off for
their own orders. What the exchange, SEBI or the broker sets is not here and no
setting changes it: the freeze, lots and ticks, the price range, market hours,
the F&O ban, intraday lists, margin the broker asks for, and the order rate.

AI, and anything that trades with an API key, is never without a limit. A limit
the user switches off holds AI at its starting value, AI's price guard is never
wider than the starting one, and its share orders stay at most 50,000 shares.
A day's loss that reaches AI's steps before the user's own stops only AI, and
closes nothing. Switching a loss step off also lifts what it stopped that day
for the user's own orders, and switched on again it starts afresh; AI stays
stopped until the next day. A changed step that stays on holds until the next
day. A close already under way is finished.

A day's loss is measured on the money the day began with. A pause leaves
resting orders in place. At the second step Practice cancels every resting
order and closes every position at its live price; closing a Live account waits
for the broker's own order path. A position with no live price yet, or whose
market is shut, keeps its own exit orders and is closed as soon as it can be,
the next day too, and nothing new opens before that. Otherwise both last until
the next day, and neither ever stops an exit. In Practice there, an order on the
other side of a position and no larger than it is an exit whatever else rests
to close it: it is cut to what is still open when it fills, so it never opens a
position. When a 1% move against the user could lose more than the pause,
the order goes on and the answer says so in `one_percent_move.warning`; this
replaces the net delta and net vega limits there.

A group of Practice positions can have one stop (`/api/v1/group-stops`). The
engine adds up what its positions have made, before charges, and once that
reaches the loss or the profit a person set, it closes them all at their live
prices, whatever prices do next. What was sold closes first, then shares and
futures bought, then bought options, which may be the hedge; each waits for the
ones before it. Nothing is judged while a leg's market is shut or it has given
no price that day. A leg with no live price is tried again until it closes, and
after a minute the group says so. The stop is kept in `order_limits.sqlite`, so
it goes on after a restart. AI can't set, change or remove one, and Live has
none yet.

One Practice position, or a part of it, can also close by itself
(`/api/v1/position-exits`): at a stop-loss price, a target price, a time of day,
or whichever of them comes first. A stop and a target can go with the entry
(`POST /api/v1/orders/bracket`), at a price or a distance from its fill; they
are saved before the entry is placed, start once it has filled, and are dropped
if it never does. A price is judged only while the market is open and has given
one in the last two minutes. Once anything is reached the position closes at its
live price, whatever prices do next, and is tried again until it has. No check
on a new entry can stop it. A time that passed while FlintTrade was not running
closes the position as soon as it has a price in an open market. An exit ends
with its position, so it never closes one opened later. AI can't set, change or
remove one on an open position, and Live has none yet.

Decided another way:

- **Reconciliation**: Rust keeps no copy of an account to compare with the
  broker's. It reads the account at each order, says what changed there since
  the last look, and holds back an account with an unclear order until it is
  settled or the next day comes.
- **AI order policy**: see [AI Orders](#ai-orders).

Every rule on this page is checked against the Rust code, with the function
that enforces it, the test that proves it and what is still missing, in
[ORDER_SAFETY_RUST.md](ORDER_SAFETY_RUST.md).

**Live unlock.** Live stays locked until both of these hold:

1. The Rust order path passes: the parts above are merged, wired in and
   passing their checks.
2. One full expiry week of Rust checks shadowing Practice orders shows no
   unexplained mismatch.

Upstox Live comes first. Every other broker stays locked until its own
write path passes. Every Live order, AI's included, is a LIMIT with a price
band, and MARKET is refused on Live.

### AI trading in Live

With the Rust order routes on, an AI places no Live order without a permission
given on the desk, under Settings, Risk and safety, with the PIN. It names one
AI (ChatGPT through Codex, or Unsloth Studio), one broker account and a last
day, at most 30 days ahead; giving another replaces it. An API key, an AI or an
in-process caller cannot give one.

- It stands in for the sign-in and the morning's Live unlock, so the AI can
  trade on a day nobody signed in. Everything else still runs on each order:
  the lots limit, the decision model, the five layers and the overtrading
  guard.
- The AI can place, change and cancel single orders. Brackets, cancel-all,
  exit-all and the smart routes are closed to it (`ai_route_closed`).
- It can change the quantity, type and prices of a resting order, and nothing
  else about it (`ai_change_refused`). Unless a change only takes units off,
  the whole order as it would rest passes every check a new one does, your own
  resting orders included. A change therefore counts as an entry, with the
  overtrading guard's wait.
- After the last day it can still close or cancel what is open on that
  account, and nothing else (`ai_live_permission_ended`).
- **Stop** ends it at once, with no PIN, and so does either kill switch
  button. The AI can then do nothing on that account
  (`ai_live_not_permitted`), closing included, and turning the switch off does
  not bring the permission back. A press counts wherever it was made, even one
  that was turned off again while this engine was not running, and a stop made
  while the file cannot be read holds once it can.
- It is kept in `order_limits.sqlite`, so a restart keeps it. One that cannot
  be read is none.

Practice needs no permission. Live orders are still locked in this version, so
a permission changes nothing yet.

An API key cannot trade Live, not even with a person's own unlocked session:
placing, changing and cancelling are refused with HTTP 403
`api_key_practice_only` before anything is looked at. The unlock was the
person's, for their own orders, and a permission names an AI of FlintTrade's
own, never a key. Nor can it turn the kill switch off (`reset_screen_only`);
it can always turn it on.

## Audit Logging

FlintTrade writes local audit events for order and safety activity. The audit
directory is resolved by `audit_log_dir()`: `AUDIT_LOG_DIR` (direct directory),
then `<storage.archive>/audit` when `workspace.json` sets `storage.archive`,
then `archive/audit/` inside the workspace directory
(`FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`, then the OS default):

| Platform | Default audit archive |
|---|---|
| Linux | `~/.flinttrade/archive/audit/` |
| macOS | `~/Library/Application Support/flinttrade/archive/audit/` |
| Windows | `%APPDATA%\flinttrade\archive\audit\` |
| Override | `AUDIT_LOG_DIR`, then `<storage.archive>/audit`, then the workspace `archive/audit/` path above |

| Event | Fields |
|---|---|
| `ORDER_PLACED` | Strategy, symbol, exchange, action, quantity, price, price type, product, order id. |
| `ORDER_MODIFIED` | Strategy, symbol, exchange, order id, action, quantity, price. |
| `ORDER_CANCELLED` | Strategy, order id, symbol, exchange. |
| `SAFETY_CHECK` | Layer, verdict, reason, symbol, exchange, strategy. |
| `LOGIN` / `LOGOUT` | User, IP address and method; user and reason. |
| `KILL_SWITCH_ACTIVATED` / `KILL_SWITCH_RESET` | Reason. |

Every event also carries its time, event id, sequence number and the hash
chain (`prev_hash`, `hash`).

Audit retention is a local configuration choice. These logs are useful for
debugging and personal records; they are not a legal or regulatory attestation.

## Rate Limits

| Category | Default local limit | Enforced by |
|---|---|---|
| Orders | 10 per second per broker per exchange | `BrokerRouter` in Live, and the Practice order routes (place, modify, cancel). Place, modify and cancel share one budget. The eleventh in that second is refused with HTTP 429 `order_rule_blocked`, and the first words name the action: `Regulation · Not placed. Limit is 10 orders per second per exchange. Retry in 1 second.`, `Regulation · Not modified. Limit is 10 orders per second per exchange. Retry in 1 second.` or `Regulation · Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second.` Practice and Live use the same cap; Practice counts against its own budget. A lower value applies. 0 or a value above 10 is used as 10, with a warning in the log. |
| Data | Per broker | A data limit of 0 turns off FlintTrade's own limiter for that category. "Data requests: 0 turns off this limit. Broker limits still apply." |
| Smart orders | 2 per second per signed-in user | HTTP 429 from `@rate_limit` on smart-route start. The process limit is 20 per second. Each child order uses the Orders budget. |

NFO and CDS count as NSE. BFO and BCD count as BSE. MCX has its own budget. The order budget is per broker and per exchange. A modify or cancel whose exchange is unknown spends from both the NSE and the BSE budget of that broker. The cap can be lowered but never raised or switched off. Operators should also configure any limits available in their broker dashboard.

## Sessions And Credentials

- Broker login, OAuth, TOTP, and exchange access remain broker-side concerns.

- Native-adapter broker credentials live in the encrypted gateway vault.

- The account transaction foundation retains unknown authentication outcomes
  rather than retrying them. Its vault and workspace evidence must remain
  coherent before a read generation can be exposed. Redacted terminal audit
  events have durable pending delivery and stable IDs; audit export never
  repeats authentication or order work. Production native account HTTP
  mutations remain `503`, and native HTTP reads remain `409` until their
  separate cutovers land.

- Secrets should be file-backed under your platform workspace directory
  (`~/.flinttrade/` on Linux, `~/Library/Application Support/flinttrade/` on
  macOS, `%APPDATA%\flinttrade\` on Windows; overridden by
  `FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`). The Python engine's
  AI credentials live as hardened files under `<workspace>/secrets/` with a
  `secret://` reference in `workspace.json`. The desk holds the Unsloth
  Studio API key in memory only and never writes it to disk or a log. Do not
  commit credentials or personal network details.

## Remote Devices

Other devices reach FlintTrade only through the remote-access gateway
(`crates/remote`), over Tailscale, after pairing and a normal sign-in. Until
an outside security review, every Live write from a remote device is refused
(`remote_live_refused`): Live orders, modifies and cancels, Live-only order
routes, position exits, the switch to Live, the kill switch reset and safety
changes, whatever the request says. Practice orders pass only when the
session and every mode in the request say Practice. The kill switch (stop
everything) works from a remote device, since it only lowers risk. Broker
tokens and the vault never leave the engine. [REMOTE.md](REMOTE.md) has the
full rules.

## Market Metadata

FlintTrade includes market-hours, expiry, fee, and cost-model metadata so local
screens, calculators, and backtests can behave consistently. Treat this metadata
as software configuration, not advice or a guarantee that an order is suitable,
permitted, or profitable.

## Operator Checklist

Live stays locked until the criteria in [Rust Order Path](#rust-order-path)
are met. Before enabling live-mode order routing:

1. Review the source code for the order path you plan to use.
2. Run in Practice first, with a broker connected, and inspect the audit log
   output.
3. Configure broker-side safeguards such as order limits, account limits, and
   manual approval controls where available.
4. Keep broker credentials, API keys, and personal network details out of Git.
5. Confirm that every enabled automation, AI included, still routes through
   `gate_order` or `gate_broker_write`, and that AI stays off until you turn
   it on.
6. Treat FlintTrade as local software for your own account, not as an investment
   service for others.
