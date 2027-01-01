# Desk Journal: what moves from the React tool

Phase 7 moved the panels the keep and merge list leaves into the native desk, one
at a time. The Journal followed Settings. This page lists every feature of the
React Trade Journal tool (`packages/apps/terminal/src/tools/TradeJournal/`, shown
in the terminal as Trade Review: the Log, Session, Performance, Calendar, Deep
Analytics, Notes and Coach tabs), with what happens to each.

**Keep:** the feature stays and has a native home. **Merge:** it joins
something the Journal already has. **Cut:** it is not rebuilt. The reasons
quote the approved plan, whose rows for the journal read "A Journal screen
outside the desk, so the Orders widget stays as it is" and "journal into
flinttrade-core and flinttrade-store". Anything that uses AI is cut here
because the Studio replaces AI in Phase 8.

## Where the data comes from

The Journal reads the engine on this computer through the desk's engine link
(see [The desk's link to the engine](RUST.md#the-desks-link-to-the-engine)),
signed in with the same session as Settings > System:

- `GET /api/v1/trades/journal?start_date&end_date&strategy&limit=1000`: the
  fills of a range of IST days, the same route and cap the React tool reads.
- `GET /api/v1/journal/notes/<YYYY-MM-DD>` and `PUT` on the same route with
  `{"content": ...}`: the day's note, as the React Notes tab reads and saves it.
- `GET /api/v1/journal/charges` for each Upstox account, when the Charges tab is
  opened: what the broker says it charged. The React tool has nothing like it.

The first two already existed and take the session the desk signs in with, so
the Journal needs no new route, scope or sign-in change in the engine. The note
is the only thing it writes, and it is not an order. The answers are recorded
from the real Flask handlers into `crates/view/tests/vectors/engine/journal_*`
by `scripts/record_view_vectors/engine_routes.py`, and the tests replay them.

The engine link was chosen over reading the journal store directly because the
engine holds the workspace lock and its DuckDB file until Phase 10, so the desk
must not open it (the same reason Settings > System reads over the link).

The review maths (win rate, profit factor, expectancy, streaks, drawdown, the
calendar's days, holding time, win rate by week and month, the reward spread)
is ported from the React tool's `lib/journalAnalytics.ts` and the tab files into
`flinttrade_core::journal::review`, with every amount read exactly into a
decimal. The screen's words and figures are in `flinttrade_view::journal`.

**Times.** The trade store keeps fill times as UTC with no offset, and the
route sends them that way. The desk reads them as UTC and shows them in IST.
The React tool reads the same text as the browser's local time, so on an IST
computer it shows each fill 5 hours 30 minutes early, and a fill after 18:30
IST can land on the wrong calendar day. The desk does not copy that.

**No session.** With no engine session (signed out, engine not running,
session ended) the Journal says so in plain words, offers **Open System
settings** to sign in, and shows no fill at all. It never makes one up.

## The React tool is frozen

From this change on, the React Trade Journal tool takes fixes only. New journal
features go to the native Journal in `apps/desk` (see the desk's
[README](../apps/desk/README.md#journal)). The React tool keeps working as it
does until Phase 10 removes the React terminal.

## The native screen

The Journal is its own window, like Settings, so the dock and its Orders widget
stay as they are. It opens from the Tools menu, the profile menu (**Journal**,
under Settings) or Ctrl+Shift+J (Cmd+Shift+J on a Mac); Escape closes it. Over
the tabs are **Practice** and **At your brokers** (whose fills are shown; it opens
on the brokers' only in Live), the **From** and **To** boxes (IST days as YYYY-MM-DD), the
**Strategy** box, **Show** (or Enter) and **Refresh**, and the quick ranges
**Today**, **7 days** (the default, as in the React tool), **This month**,
**90 days** and **This year**.

At your brokers shows what the engine read from each signed-in account
(`mode=live`; see [RUST.md](RUST.md)). No broker says which strategy a trade came
from, so the account stands where the strategy does and there is no Strategy box.
A closing trade whose cost is not known shows no result and is left out of the
totals, and the window says so. The two are never shown together.

Its tabs:

| Tab | What it shows |
|---|---|
| Performance | Net P&L (gross under it, and the charges on every fill, opening ones too, saying how many are not known), closed fills (won and lost), win rate, profit factor, expectancy, average win and loss, reward to risk, best and worst fill, largest drawdown; the equity curve; current streak and the longest runs; P&L by strategy, with restored fills left out of the scores; P&L by month, by weekday and by symbol |
| Calendar | Trading, green and red days and the net over three months; three months ending with the chosen one, Monday first, each day shaded by its share of the largest day, today ringed, later days greyed, month totals, a legend, and each day's P&L and fill count on hover; previous, this and next month |
| Breakdown | Average per closed fill, trading, green and red days; holding time (average, median, shortest, longest); win rate by week and by month; the five best and worst days; the eight instruments with the largest P&L either way; wins by multiple of the average loss |
| Fills | Every fill, newest first, in IST: time, symbol, exchange, side, quantity, price, value, P&L, charges, strategy; All, Buy and Sell with counts; a symbol search; **Copy as CSV**; a footer with the count, realised P&L and charges of the rows shown |
| Charges | Only for trades at your brokers: what Upstox says it charged on the days shown, by kind of trading and by what it was for, beside the estimates for the trades kept and the gap between them; read when the tab is opened, at most a year at once |
| Notes | Today's note (IST), saved 0.8 seconds after typing stops, with Saving, Saved at, Not saved yet and Not saved; a note that could not be read cannot be changed until **Try again** reads it; word count and **Clear** |

When the range holds more than 1,000 fills the engine sends the first 1,000
and every tab says so above its figures, so no score reads as the whole range.

## Inventory

| React tab | Feature | Call | Where it goes | Reason |
|---|---|---|---|---|
| (header) | From and To dates, applied on Search or Enter | Keep | From and To boxes, Show or Enter | A Journal screen outside the desk |
| (header) | Strategy filter | Keep | Strategy box | A Journal screen outside the desk |
| (header) | Seven days by default | Keep | 7 days quick range, the default | A Journal screen outside the desk |
| (header) | Refresh | Keep | Refresh | A Journal screen outside the desk |
| (header) | The 1,000-fill cap and the note when the range is cut | Keep | The same cap and note on every tab | Journal into flinttrade-core |
| (header) | Explore mode's sample fills | Cut | Not rebuilt: a plain empty state, no made-up fills | The desk has no example mode and shows no fake trades |
| Log | Fills table with its columns | Keep | Fills | A Journal screen outside the desk |
| Log | Side filter with counts | Keep | Fills: All, Buy, Sell with counts | A Journal screen outside the desk |
| Log | Symbol search | Keep | Fills: symbol search | A Journal screen outside the desk |
| Log | CSV download | Merge | Fills: Copy as CSV, to the clipboard | A Journal screen outside the desk |
| Log | Stats footer | Keep | Fills: footer | A Journal screen outside the desk |
| Log | Screenshot on a fill | Cut | Not rebuilt: the pictures live in the browser's storage, which the desk cannot read, and the engine has no route for them | The engine side is not changed here |
| Session | Today's scores | Merge | Today quick range, then Performance | One set of scores over the engine's journal |
| Session | Today's equity curve | Merge | Today quick range, then Performance's equity curve | One set of scores over the engine's journal |
| Session | Today's trade log | Merge | Today quick range, then Fills | One set of scores over the engine's journal |
| Session | Largest drawdown | Merge | Performance: Largest drawdown | One set of scores over the engine's journal |
| Session | Round trips matched from the broker's tradebook | Cut | Not rebuilt: the Journal reads the engine's journal, not the broker | A Journal screen outside the desk, so the Orders widget stays as it is |
| Session | Orders placed, filled and rejected | Cut | Not rebuilt: the Orders widget shows orders | The Orders widget stays as it is |
| Session | Active and idle time bar | Cut | Not rebuilt | It is read from the broker's tradebook, which the Journal does not read |
| Performance | Review range or year to date | Merge | The quick ranges, This year among them | A Journal screen outside the desk |
| Performance | Net P&L, trades, win rate, profit factor, expectancy | Keep | Performance tiles | Journal into flinttrade-core |
| Performance | Average win and loss, reward to risk, best and worst trade | Keep | Performance tiles | Journal into flinttrade-core |
| Performance | Equity curve | Keep | Performance: Equity curve | Journal into flinttrade-core |
| Performance | Strategy track record and the restored-fills line | Keep | Performance: By strategy | Journal into flinttrade-core |
| Performance | Streak tracker | Keep | Performance: Streaks | Journal into flinttrade-core |
| Performance | Monthly returns | Keep | Performance: By month | Journal into flinttrade-core |
| Performance | P&L by weekday | Keep | Performance: By weekday | Journal into flinttrade-core |
| Performance | P&L by symbol, largest ten | Keep | Performance: By symbol | Journal into flinttrade-core |
| Calendar | Three months, shaded by P&L | Keep | Calendar | A Journal screen outside the desk |
| Calendar | Month navigation | Keep | Previous month, This month, Next month | A Journal screen outside the desk |
| Calendar | Trading, green and red days, net | Keep | Calendar summary | Journal into flinttrade-core |
| Calendar | Month totals, today, later days, legend, day detail | Keep | Calendar | A Journal screen outside the desk |
| Deep Analytics | Average per trade, trading, green and red days | Keep | Breakdown tiles | Journal into flinttrade-core |
| Deep Analytics | Win rate over time, weekly or monthly | Keep | Breakdown: Win rate by week and by month | Journal into flinttrade-core |
| Deep Analytics | Best and worst days | Keep | Breakdown: Best days, Worst days | Journal into flinttrade-core |
| Deep Analytics | Instrument performance | Keep | Breakdown: Instruments | Journal into flinttrade-core |
| Deep Analytics | Streak history | Merge | Performance: current streak and longest runs | Journal into flinttrade-core |
| Deep Analytics | Risk-reward distribution | Keep | Breakdown: Wins by multiple of the average loss | Journal into flinttrade-core |
| Deep Analytics | Holding time | Keep | Breakdown: Holding time | Journal into flinttrade-core |
| Notes | Today's note, saved after a pause | Keep | Notes | Journal into flinttrade-store |
| Notes | Save state | Keep | Notes: Saving, Saved at, Not saved yet, Not saved | Journal into flinttrade-store |
| Notes | A note that failed to load cannot be overwritten; Retry | Keep | Notes: locked until Try again reads it | Journal into flinttrade-store |
| Notes | Word count and Clear | Keep | Notes | Journal into flinttrade-store |
| Notes | One-time import of notes kept in the browser | Cut | Not rebuilt: the desk cannot read the browser's storage, and the React tool already moved them to the engine | Browser storage is not the desk's |
| Coach | Behavioural state (tilt) | Keep | Coach: a warning when three, or four and more, of the last five closed trades lost money | Worked out with no AI |
| Coach | Pattern summary | Merge | Coach: What keeps costing you | Part of the AI's answer |
| Coach | AI coaching from a language model | Keep | Coach: the user's own AI, which is asked only after the whole question and where it goes were shown | The engine's AI providers |

## Counts

Rows in the table: 47. **Keep:** 33, all built. **Merge:** 8, all built.
**Cut:** 6, none rebuilt: Explore's sample fills, because the desk has no example mode
and shows no made-up fills; the Session tab's three rows read from the broker's tradebook and order
book; and the two that live in the browser's storage.

## Open items

- **Fill times.** The journal route sends UTC times with no offset. Sending
  them with `+00:00` (or in IST with `+05:30`) would let every reader agree;
  the desk already reads both. That is an engine change, so it is not made here.
- **Screenshots on fills.** Moving them would need an engine route to keep
  them; until then they stay in the React Fills widget.
