# Desk Data: what moves from the React screens

Phase 7 moved the panels the keep and merge list leaves into the native desk, one
at a time. Data followed Settings, the Journal and Brokers. The plan keeps the
data layer in the engine "with a small Data panel in Settings". This page lists
every feature of the React terminal's data screens, with what happens to each:

- the **Data** settings page (`tools/Settings/DataSection.tsx`, Settings under
  Data paths), with the storage folders, the dataset controls
  (`components/data/CanonicalDataControls.tsx`) and the download list
  (`tools/Settings/WatchlistManagerPanel.tsx`);
- the Testing app's **Data** tab, which holds the history downloads
  (`tools/Settings/HistoricalDownloadPanel.tsx`), the local data panel
  (`tools/Settings/LocalDataPanel.tsx`: tick capture, the local price store and
  the Bhavcopy fetch) and the expired option chains
  (`widgets/analysis/HistoricalChain/HistoricalChainWidget.tsx`).

**Keep:** the feature stays and has a native home. **Merge:** it joins
something the section already has. **Cut:** it is not rebuilt. A kept feature
marked **Later** writes data, or waits on a decision or a later phase; it stays
in the React terminal for now, because this step is read only. The reasons
quote the approved plan, whose rows read "History downloads and store: Engine,
with a small Data panel in Settings", "Tick retention: Engine", "free price
downloads: cut" and "Updates, backups and rollback" (Phase 10). Historify, the
historical data import, waits on an open owner decision, so every feature that
belongs to it is Later and nothing of it is built here.

## Where it lives

Settings > Data, under Data and system, next to System and Brokers. The
section already listed the desk's own files; the engine's half now sits under
them. Without a session it shows the empty state the Journal and Brokers use,
with the settings the engine holds listed as kept by the engine while signed out.

## Where the data comes from

The section reads the engine on this computer through the desk's engine link
(see [The desk's link to the engine](RUST.md#the-desks-link-to-the-engine)),
signed in with the same session as Settings > System, every 30 seconds while it
is open and on **Refresh**:

- `GET /api/v1/health`: the engine's health, of which the section shows the
  stores and the disk, worded as System words them.
- `GET /api/v1/data/ticks/status`: tick capture's state, its counts (received,
  written, waiting, dropped and refused for their timestamps), the symbols it
  captures, and which part reported a fault. The engine's own English (its
  hint and error text) is not shown: the desk words each fault from which field
  is set.
- `GET /api/v1/data/recorder`: the price recorder of the Rust engine, shown in
  place of tick capture: its state, the room and days it takes, what it records
  and any fault. `PUT` turns it on or off or changes the room it may take. A
  limit smaller than what is kept deletes the oldest days, so it asks first.
- `GET /v1/historify/bars/summary`: the local price store, by bar length: bars
  kept, symbols, and the first and last bar. It answers 500 when the store
  cannot be read; the section says it could not read it just now.
- `GET /api/v1/data/datasets`: the recorded histories, each with its
  instrument, venue, bar length, status and coverage, and FlintTrade's own
  feeds, which are not open yet. The answer also carries the session's scope;
  the desk does not read it.

The other four routes already existed and take the session the desk signs in with,
so the section needs no new route, scope or sign-in change in the engine. The
data routes also check that the session is the engine's current one and holds
the account-reading scope; a session that may not read them shows "This engine
session may not read this part". The section sends no body and writes nothing.
The answers are recorded from the real Flask handlers, with a stand-in tick
recorder, bars written into an empty store and two recorded histories (one
complete, one with a bar missing), into
`crates/view/tests/vectors/engine/data_*.json` by
`scripts/record_view_vectors/engine_routes.py`, and the tests replay them. The
words and states are in `flinttrade_view::data` and
`flinttrade_view::words::data`.

**No session.** With no engine session (signed out, engine not running,
session ended) the section says so in plain words, offers **Open System
settings** to sign in, and shows no figure at all. The section never makes any
up.

**Orders.** Nothing in the section downloads, records, compacts or deletes
data, and nothing sends, changes or cancels an order. Live stays locked.

## The React screens are frozen

From this change on, the React Data settings page, the dataset controls, the
download list, the history downloads and the local data panel take fixes only.
New data features go to Settings > Data in `apps/desk` (see the desk's
[README](../apps/desk/README.md#data)). The writes listed as Later keep working
there until they move into the desk, and the screens keep working as they do
until Phase 10 removes the React terminal. The expired option chains widget is
not frozen by this change: it is a terminal widget, and its future goes with
the Historify decision.

## The native section

From the top:

| Part | What it shows |
|---|---|
| Desk files | Where each of the desk's own files is kept (unchanged) |
| Note | The section is read only: nothing here downloads, records, changes or deletes data, or sends an order |
| Refresh | Reads again; the time it last read, in IST |
| Figures | Bars in the price store, ticks kept, recorded histories, in Indian grouping (1,47,900) |
| Storage | The engine's stores and the disk its data folder is on, as System shows them |
| Tick capture | Its state (Not available, Recording, Recording with a fault, Reconnecting, Connecting, Stopped by a fault, Stopped) in colour, why it is off, the counts, the symbols captured (NIFTY (NSE) and so on), and each fault in plain words |
| Local price store | Bars kept, symbols and first to last bar, by bar length (1 minute, 5 minutes, 15 minutes, 1 hour, daily), with the note that these bars carry no record of their source |
| Recorded datasets | Each recorded history (instrument, venue, bar length; Complete or Bars missing; 3 of 4 bars, 1 bar missing), then FlintTrade's own feeds (Live quotes, Broker history, Ticks: not open yet), with the note that recorded history is not a live feed |
| Not in the desk yet | The storage folders, dataset leases, the download list, history downloads and the expired option chains |

## Inventory

| React screen | Feature | Call | Where it goes | Reason |
|---|---|---|---|---|
| Data settings | Fast storage folder | Keep | Later: still in the terminal | History downloads and store: Engine; a setting the engine owns, and no engine route reads or serves it yet |
| Data settings | Archive storage folder | Keep | Later: still in the terminal | History downloads and store: Engine; as above |
| Data settings | Note that the folders apply after a restart | Keep | Later: goes with the folders | History downloads and store: Engine |
| Data settings | Link to downloads and datasets in the Testing app | Cut | Not rebuilt: the section holds them | A small Data panel in Settings |
| Datasets | Read the dataset catalogue | Keep | Recorded datasets, read every 30 seconds and on Refresh | History downloads and store: Engine |
| Datasets | Each dataset: id, kind and status | Keep | Recorded datasets: title, detail and state, in colour | History downloads and store: Engine |
| Datasets | Note that recorded history is not a live feed and changes no account, mode or broker | Keep | Recorded datasets: the note under the heading | History downloads and store: Engine |
| Datasets | Inspect a history's manifest by its snapshot id: source, identity, coverage | Merge | Recorded datasets: instrument, venue, bar length and coverage on each row | One list instead of a lookup by id |
| Datasets | Legacy history label | Merge | Local price store: the note that its bars carry no record of their source | One place for what the store's bars count as |
| Datasets | Operator session required, and the public preview notice | Merge | The section's empty state | One empty state, as the Journal and Brokers |
| Datasets | Offline and retiring notices | Merge | The section's not-running and session-ended states | One empty state |
| Datasets | The session's scope, as JSON | Cut | Not rebuilt | It shows the session's principal; the desk shows no ids it does not need |
| Datasets | Acquire a dataset lease | Keep | Later: still in the terminal | A write; this step is read only |
| Datasets | Read a lease's updates or full snapshot | Keep | Later: still in the terminal | Needs a lease, which is a write |
| Datasets | Release a lease, and retry an unconfirmed release | Keep | Later: still in the terminal | A write; this step is read only |
| Download list | The symbols on the list | Keep | Later: still in the terminal | Historify waits on an owner decision |
| Download list | Add and remove symbols | Keep | Later: still in the terminal | Historify waits on an owner decision; a write |
| History downloads | Download 30 days of history | Keep | Later: still in the terminal | Historify waits on an owner decision; a write |
| History downloads | Progress, time left and disk safety | Keep | Later: still in the terminal | Historify waits on an owner decision |
| Local data | Tick capture state | Keep | Tick capture: state, in colour, with why it is off | Tick retention: Engine |
| Local data | Tick counts: written, received, waiting, dropped | Keep | Tick capture: counts, in Indian grouping, with ticks refused for their timestamps | Tick retention: Engine |
| Local data | Symbols captured, by feed | Keep | Tick capture: symbols captured, each once | Tick retention: Engine |
| Local data | The engine's hint and error text | Merge | Tick capture: each fault in plain words, and the note that the engine's log has the detail | The desk words engine states; engine text is not shown |
| Local data | Local price store: rows, symbols and last bar, by bar length | Keep | Local price store, with the first bar too | History downloads and store: Engine |
| Local data | Bhavcopy fetch: full-market daily archives for a range of days | Cut | Not rebuilt | Free price downloads: cut |
| Testing app | The Data tab holding the downloads, local data and expired chains | Merge | Settings > Data | A small Data panel in Settings |
| Expired chains | Browse an expired chain and capture one | Keep | Later: still in its widget | Historical data import waits on the Historify decision |
| (no screen) | Backups and restore | Keep | Settings, Backup | Updates, backups and rollback |

## Counts

Rows in the table: 28. **Keep:** 19, of which 7 are built and 12 are
**Later** (the two storage folders and their restart note; acquiring, reading
and releasing a dataset lease; the download list and adding to it; history
downloads and their progress; and the expired option chains).
**Merge:** 6, all built. **Cut:** 3, none rebuilt: the Testing link, because the
section holds what it pointed to; the session's scope, because the desk shows
no ids it does not need; and the Bhavcopy fetch, because free price downloads
are cut.

Not in the table, because no React screen shows them: the tick capture list's
own write (`POST /api/v1/data/ticks/watchlist`), the tick query, the master
contract status, and exporting or compacting the store. The scheduled jobs
"Workspace backup" and "Tick data cleanup" are listed in the terminal's
scheduler, which is Automate's, not this panel's.

## Open items

- **The price store's route.** The store summary is served under
  `/v1/historify/`. The section reads it as a plain read of the store, because
  the store is the engine's own and the React local data panel showed it; it
  starts no download. If the Historify decision removes that route, the store
  needs a route of its own.
- **Storage folders.** The React page saves the two folders in the terminal's
  own settings, and no engine route reads or serves them, so the desk cannot
  show where the engine keeps its data yet. The section shows the stores and
  the disk from the engine's health instead.
- **Expired option chains.** The widget browses and captures expired chains
  through the engine's historical routes. It waits on the Historify decision,
  with the rest of historical import.
- **Backups.** No React screen uses the engine's backup routes. The desk's own
  section, Settings, Backup, makes, checks and restores them.
