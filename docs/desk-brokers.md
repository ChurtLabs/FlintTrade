# Desk Brokers: what moves from the React screens

Phase 7 moved the panels the keep and merge list leaves into the native desk, one
at a time. Brokers followed Settings and the Journal. This page lists every
feature of the React terminal's broker and account screens, with what happens to
each:

- the **Brokers** page (`components/account/BrokerConnect.tsx`, shown in
  Settings under Brokers, as the Broker connections panel, and in setup), with
  its summary (`tools/Settings/BrokerSummary.tsx`);
- the **Accounts** screen that took over from Ditto (`routes/DittoRoute.tsx`,
  titled "Account roles and copying"), made of the account status list
  (`components/account/AccountStatusPanel.tsx`) and the rate limits
  (`components/account/BrokerRateLimitsPanel.tsx`);
- the Trade Copier widget (`widgets/trading/TradeCopier/TradeCopierWidget.tsx`)
  and the routing suggestions (`components/account/BrokerRecommendations.tsx`).

**Keep:** the feature stays and has a native home. **Merge:** it joins
something the section already has. **Cut:** it is not rebuilt. A kept feature
marked **Later** changes accounts, credentials or limits; it stays in the
React Brokers page for now, because this step is read only. The reasons quote
the approved plan, whose rows read "Brokers: Dhan, Kotak Neo, Upstox, Groww,
INDmoney, Delta Exchange", "Accounts replaces Ditto", "Ditto itself is cut",
"broker sign-ins move into flinttrade-brokers" and, in the Settings inventory,
"Broker adapters, rate limits, credential rotation: kept". Anything that uses AI
is cut, because the Studio replaces AI in Phase 8.

## Where it lives

Settings > Brokers, under Trading, like Settings > System: the React Brokers
page was already a Settings section, and the Accounts screen holds no more than
one more list and a table, so one section holds both instead of a window of its
own. Without a session the section shows the Journal's empty state.

## Where the data comes from

The section reads the engine on this computer through the desk's engine link
(see [The desk's link to the engine](RUST.md#the-desks-link-to-the-engine)),
signed in with the same session as Settings > System, every 30 seconds while it
is open and on **Refresh**:

- `GET /api/v1/native/brokers`: the brokers FlintTrade has adapters for, which
  are open for sign-in, what keeps the rest closed, how each signs in, its
  exchanges and its SDK's state. The answer also lists each login method's form
  fields and the broker's redirect addresses; the desk does not read them.
- `GET /api/v1/native/accounts`: the accounts in the engine's credential vault,
  with their label, primary and read-only flags, whether a session is held and
  when it ends. It carries no credential: the route lists accounts, not secrets.
  When the vault is closed it answers 503 and the section says so.
- `GET /api/v1/accounts/status`: each account's sign-in state and the counts
  over the list, as the Accounts screen read them.
- `GET /v1/rate-limits`: the order, data and quote limits in force, by broker.

All four routes already existed and take the session the desk signs in with, so
the section needs no new route, scope or sign-in change in the engine. It sends
no body and writes nothing. The answers are recorded from the real Flask
handlers, with stand-in accounts (`DH-SAMPLE-4821` and the like), into
`crates/view/tests/vectors/engine/{broker_*,account_status*,rate_limits*}.json`
by `scripts/record_view_vectors/engine_routes.py`, and the tests replay them.
The words and states are in `flinttrade_view::brokers` and
`flinttrade_view::words::brokers`.

**Account ids.** The React screens show each account id in full. The desk shows
the last four characters only (`••••4821`), the last two of an id of eight or
fewer, and none of one of four or fewer; wherever the engine's own text could
hold the id (an account's name in the status list, a label) it is masked there
too. The engine's English reasons for a failed sign-in are not shown: the state
is worded from the answer's flags, as the desk words every engine state.

**No session.** With no engine session (signed out, engine not running,
session ended) the section says so in plain words, offers **Open System
settings** to sign in, and shows no account at all. It never makes one up.
Practice and Live both need a connected broker: the desk offers Practice
only while `/api/v1/accounts/status` counts at least one connected account.

**Orders.** Nothing in the section sends, changes or cancels an order, and
signing in to a broker does not open Live: the section says so at the top.

## The React screens are frozen

From this change on, the React Brokers page, the Accounts screen, the account
status list and the rate limits panel take fixes only. New broker features go
to Settings > Brokers in `apps/desk` (see the desk's
[README](../apps/desk/README.md#brokers)). The writes listed as Later keep
working there until they move into the desk, and the screens keep working as
they do until Phase 10 removes the React terminal.

## The native section

From the top:

| Part | What it shows |
|---|---|
| Notes | Signing in does not turn on live orders, and Live stays locked; the section is read only, and what stays in the terminal |
| Refresh | Reads again; the time it last read, in IST |
| Figures | Accounts; signed in, as 2 of 5; needing a fresh sign-in; brokers open for sign-in, as 3 of 6 |
| Broker accounts | Every account in the vault, in its order: its label (or the broker's name), Primary and Read only tags, the broker, the masked id; its state (Connected (read), Connected, Sign-in rejected, Sign-in unconfirmed, Needs a fresh sign-in, Retry later, Coming soon, No live session) in colour, a line on what it means or when the session ends, and what to do where something needs doing |
| Brokers | Each broker in the catalogue (Dhan, Upstox, Kotak Neo, Groww, INDmoney, Delta Exchange): Sign-in open or Coming soon, the static IP tag, how many accounts it holds, what keeps sign-in closed, the ways to sign in, its exchanges and its SDK (ready, not installed, another version installed, not pinned, not needed) |
| API rate limits | Orders, data and quotes a second, by broker; no FlintTrade limit where 0; the 10-a-second order cap and what a data limit of 0 means |
| Still in the FlintTrade terminal | Connecting an account, signing in again, the primary account, removing an account, changing rate limits |

## Inventory

| React screen | Feature | Call | Where it goes | Reason |
|---|---|---|---|---|
| Brokers | Heading and intro | Keep | Settings > Brokers, with its read-only note | Broker adapters: kept |
| Brokers | Summary: how many accounts are connected, and that connecting does not enable live orders | Merge | Figures (Accounts, Signed in) and the live-orders note | Accounts replaces Ditto: one list, one set of figures |
| Brokers | Operator incident wording over each account (kill switch, broker down) | Merge | System: the engine's health, brokers line | One place for the engine's state; not repeated on each account |
| Brokers | Broker MCP assistants: URL, command and JSON config to copy, docs link | Cut | Not rebuilt | AI: the Studio replaces it in Phase 8 |
| Brokers | Connected accounts: label, broker and account id | Keep | Broker accounts, id masked to its last characters | Broker adapters: kept |
| Brokers | State of each account: Connected, Connected (read), needs a fresh login, retry later, no live session | Keep | Broker accounts: state, in colour | Broker adapters: kept |
| Brokers | Primary and Read only tags | Keep | Broker accounts: tags | Broker adapters: kept |
| Brokers | Kotak Neo's read-only line | Keep | Broker accounts: the line under a Kotak Neo session | Broker adapters: kept |
| Brokers | Session expiry | Keep | Broker accounts: Session until, in IST | Broker adapters: kept |
| Brokers | Sign-in rejected and sign-in unconfirmed notices | Keep | Broker accounts: state and line | Broker sign-ins: kept |
| Brokers | The engine's error text under an account that needs signing in | Merge | Broker accounts: the state's own line, worded from the flags | The desk words engine states; engine text can quote a broker's reply |
| Brokers | No accounts yet | Keep | Broker accounts: the empty line | Broker adapters: kept |
| Brokers | Refresh while a broker's own sign-in page is open | Merge | The 30-second read and Refresh | Read only here |
| Brokers | Set as primary | Keep | Later: still in the terminal | A write; this step is read only |
| Brokers | Reconnect, with its cool-down | Keep | Later: still in the terminal | Broker sign-ins move into flinttrade-brokers |
| Brokers | Connect again and re-authenticate | Keep | Later: still in the terminal | Broker sign-ins move into flinttrade-brokers |
| Brokers | Disconnect, with its confirmation | Keep | Later: still in the terminal | A write; this step is read only |
| Brokers | Connect form: pick a broker | Keep | Later: still in the terminal; Brokers lists which are open | Broker sign-ins move into flinttrade-brokers |
| Brokers | Connect form: pick a login method | Keep | Later: still in the terminal; Brokers lists the ways to sign in | Broker sign-ins move into flinttrade-brokers |
| Brokers | Connect form: account id, label and credential fields, Connect and Continue with the broker | Keep | Later: still in the terminal | Credential rotation: kept; the desk never handles credentials in this step |
| Brokers | Connect form: redirect and postback addresses to copy | Keep | Later: still in the terminal | Broker sign-ins move into flinttrade-brokers |
| Brokers | SDK readiness | Keep | Brokers: SDK | Broker adapters: kept |
| Brokers | Static IP warning | Keep | Brokers: Static IP tag | Broker adapters: kept |
| Brokers | Why a broker cannot be connected yet | Keep | Brokers: Coming soon and Waiting on | Brokers: Dhan, Kotak Neo, Upstox, Groww, INDmoney, Delta Exchange |
| Accounts | Online and Offline for each account | Merge | Broker accounts: state | Accounts replaces Ditto |
| Accounts | Re-auth, Retry later, Authed, Unavailable, Not authed | Merge | Broker accounts: state, and what to do | Accounts replaces Ditto |
| Accounts | Re-auth link to the Brokers page | Merge | Broker accounts: Sign in again from the terminal's Brokers page | Accounts replaces Ditto; signing in is Later |
| Accounts | Counts over the list | Merge | Figures | Accounts replaces Ditto |
| Accounts | The engine's error text under an account | Merge | Broker accounts: the state's own line | The desk words engine states |
| Accounts | Read every 30 seconds | Keep | The 30-second read while the section is open | Accounts replaces Ditto |
| Accounts | Rate limits: order and data a second, by broker | Keep | API rate limits | Rate limits: kept |
| Accounts | Rate limits: the 10-a-second order cap and the data-at-0 note | Keep | API rate limits: notes | Rate limits: kept |
| Accounts | Rate limits: change and save | Keep | Later: still in the terminal | A write; this step is read only |
| Accounts | Title "Account roles and copying" and the note that mirroring is unavailable | Cut | Not rebuilt | Ditto itself is cut |
| Trade Copier | The unavailable copier widget | Cut | Not rebuilt | Ditto itself is cut |
| Routing suggestions | Brokers ranked for a job from their declared capabilities | Cut | Not rebuilt: no React screen shows it | Nothing uses it |

## Counts

Rows in the table: 36. **Keep:** 23, of which 14 are built and 9 are **Later**
(set primary, reconnect, connect again, disconnect, the four parts of the
connect form, and changing rate limits). **Merge:** 9, all built. **Cut:** 4,
none rebuilt: the Broker MCP assistants, because the Studio replaces AI in Phase
8; the Accounts screen's copying title and note and the Trade Copier, because
Ditto itself is cut; and the routing suggestions, which no React screen shows.

## Open items

- **flinttrade-brokers.** The plan moves broker sign-ins into the
  `flinttrade-brokers` crate (`crates/brokers`). That crate holds only broker
  order writes so far (Upstox's place, modify and cancel, not wired into the
  engine yet) and no sign-in, so the sign-in writes stay in the React Brokers
  page and the engine until it does.
- **Funds, holdings and positions.** The React broker screens do not show them
  (they are terminal widgets), so this section does not either.
- **Explore.** The React Brokers page has no Explore sample accounts, so there
  is nothing to cut there; without a session the desk shows the plain empty
  state.
