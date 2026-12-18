# Desk

FlintTrade's native desk, built with GPUI Kit 1.0 on GPUI Fast (Longbridge's GPUI, which NSH screens need), in Demo,
with a read-only Practice mode (see [Practice](#practice)). Phase 6
built the window, the top bar, the dock and the first panels; Phase 7 adds
layout templates, saved layouts, the widgets panel, link colours, the Scalper
widget with its hotkeys, sounds, the open interest, straddle and depth
widgets, the tracking widgets (positions, orders, watchlists with scan
views, the heatmap and news), and the options tools: the full option chain,
the basket, the payoff, the strategy builder and the P&L dashboard, the
notice history behind a bell in the top bar and the futures basis on the
straddle widget. It grew out of the Phase 0 toolkit spike, which has since
been removed.

One window holds, inside a dock layout:

- **Top bar:** the Mode chip (Demo or Practice; its menu switches between
  them and shows Live locked, see [Practice](#practice)), Live locked, whether the NSE F&O market is
  open now, the feed status (simulated prices) and an IST clock.
  **Notices** (the bell) shows how many notices are unread and opens the
  notice history; see [Notices](#notices). The **View** menu has a quick
  theme list, Settings, Lock and Quit. The round initial at the right end is
  the **profile menu**; see [Profile menu](#profile-menu).
- **Layout bar:** a tab for each saved layout (up to five), **+** for a new
  one, the **Layouts** menu and the **Widgets** menu. See
  [Layouts and widgets](#layouts-and-widgets).
- **Chart:** candles and volume painted on a canvas, a crosshair, pan (drag
  or sideways scroll), zoom (scroll), and trend-line and horizontal-line
  drawings. **Latest** jumps back to the newest candle. It shows the made-up
  future, or the at-the-money call or put.
- **Option chain:** the strikes around the money on four expiries, priced
  by `flinttrade-core`'s Black-76 on the synthetic future, with IV, the
  Greeks, open interest, an IV smile and a Greeks heatmap. Clicking a price
  adds a leg to the basket. See [Option chain and tools](#option-chain-and-tools).
- **Basket, Payoff, Strategy builder and P&L dashboard:** the legs to place
  together, their payoff at expiry and before it, ten ready-made strategies
  built around the money, and the day's P&L by position and through the
  session. See [Option chain and tools](#option-chain-and-tools).
- **Scalper:** the call, the future and the put side by side, each with its
  own chart, and a two-sided order panel. See [Scalper](#scalper).
- **Open interest, Straddle and Depth:** open interest by strike with PCR,
  max pain, GEX and the gamma flip; the straddle's premium, IV and the
  futures basis through the session with the IV smile; and a five-level
  order book. See
  [Options widgets](#options-widgets).
- **Positions, Orders, Watchlists, Heatmap and News:** the Demo book's
  positions with their P&L and Exit buttons, today's Demo orders with the
  gate's reasons, editable watchlists and scan views, a heatmap of the
  change from the previous close, and an empty news frame (Demo has no news
  source). See [Tracking widgets](#tracking-widgets).

When the workspace has a PIN, the desk opens behind a **lock screen** and
shows no panel until FlintTrade's own PIN is entered. See [PIN lock](#pin-lock).

Panels can be dragged, split, tabbed and closed. The layouts, each widget's
link colour, the chart's zoom and its drawings, the Scalper's lots, the
theme, the text size, the typefaces and the default link colour are saved and
restored on the next start.

The desk ships its own typefaces: Barlow for interface text and Geist Mono
for numbers. See [Typefaces](#typefaces).

A separate **Settings** window (profile menu, View menu, Ctrl+, or Cmd+, on
a Mac) has 14 sections in four groups. See [Settings](#settings). Closing the
main window hides the desk to the system tray rather than quitting it, unless
Settings > Window says to ask instead. See [Tray and quitting](#tray-and-quitting).
A **Journal** window (View menu, profile menu, Ctrl+Shift+J or Cmd+Shift+J)
shows the engine's trade journal once the desk is signed in to the engine,
and says so plainly in Demo. See [Journal](#journal). An **Automation**
window (View menu, profile menu, the Automation widget, Ctrl+Shift+A or
Cmd+Shift+A) shows the engine's strategies, scheduled jobs, scan alerts and
order audit once signed in, read only. See [Automation](#automation).
An **Unsloth Studio** window (View menu, profile menu, Ctrl+Shift+U or Cmd+Shift+U)
connects to the Unsloth Studio you run yourself, by its address and an API
key made in Unsloth Studio. See [Unsloth Studio](#unsloth-studio). An **Evaluation** window (View menu, profile menu,
Ctrl+Shift+E or Cmd+Shift+E) reads the decision model's state and the Live
qualification record, lists the engine's model runs and adoptions, shows a
model run's backtest and forward test side by side and an adoption with its
qualification evidence, and says whether each saved model's ONNX copy and
manifest are ready and how signal retraining went, once signed in, read
only. See
[docs/desk-studio.md](../../docs/desk-studio.md#evaluation).

## Demo only

- **No real data.** A seeded random walk stands in for a NIFTY future
  ("NIFTY FUT (made-up)"). One tick is one market second, so with the default
  50 ms tick a one-minute candle closes every three seconds. The made-up
  session starts on the weekday before today, so its candle times are not
  the real clock; the top bar's clock and market status are.
- **Made-up open interest and depth.** Open interest per strike is seeded
  from the market's seed and moves through the session (out-of-the-money
  strikes build up, in-the-money ones unwind, with noise), carried from one
  session to the next and started afresh on a new expiry; it is declared in
  contracts. The five-level book of each instrument is made up from the seed,
  the instrument and the market second, around its made-up price. Neither
  comes from an exchange, and each widget says so.
- **No orders.** The desk starts in Demo, nothing switches it to Live, and
  Practice can be chosen only as [Practice](#practice) says, where orders
  are refused before anything is sent. Buy, Sell, Close position and Exit all fill at once,
  in memory, at the made-up price. There is no broker and no link to
  FlintTrade's order path. The one connection the desk makes is to the
  engine on this computer, to read it for Settings > System (see
  [System and the engine](#system-and-the-engine)); Demo never waits on it.
- **One order function.** Every order, from a button or a hotkey, goes
  through `demo_order_gate` in `desk/src/order_gate.rs`. It refuses any mode
  but Demo, lots outside 1 to 500 and an instrument with no price, fills
  only in memory, and is the one place Phase 9's `gate_order` will replace.
  In Practice, `order_gate::submit` takes the gate's Practice branch,
  `practice_order_gate`, which refuses every order and sends nothing.
  While the Safety widget's kill switch is on, or its MTM breaker has
  tripped, it refuses every new trade; closing a position and Exit all
  still go through.
- **Shared rules.** Words come from `flinttrade-view`'s word list, and every
  price, quantity, amount, percentage, date and time goes through its en-IN
  formatter (lakh and crore, ₹, 24-hour IST). Colours, text sizes, corner
  radii and typefaces come from its themes. Option prices come from
  `flinttrade-core`.

## PIN lock

The desk uses the 6-digit quick-unlock PIN you set in FlintTrade. It never
creates, changes or stores a PIN, a password or a hash; set or change the
PIN in FlintTrade itself.

- **On start**, if the workspace's account has a PIN, the desk shows only the
  lock screen: six masked boxes that take digits only, **Unlock** (or Enter)
  and one line of status. Backspace removes a digit, Escape clears them.
- **Lock again** with **Lock** in the top bar, **Lock** in the View menu, or
  Ctrl+Shift+L (Cmd+Shift+L on a Mac), or **Lock** in the tray menu. The
  desk also locks itself after a time without a key press, click, scroll or
  pointer move: 15 minutes unless changed in Settings, from 1 to 120. The
  made-up market keeps running while the desk is locked.
- **No workspace or no PIN:** the desk opens unlocked, in Demo, and the top
  bar says "No PIN lock".
- **A PIN that cannot be read** (a damaged file, a missing table, a stored
  value not in FlintTrade's format): the desk stays locked and says so.

### What is shared with the Python app

The PIN lives in the workspace's account database, `auth.db`, owned by the
Python app's `AuthService`. The desk checks a PIN exactly as it does:
PBKDF2-HMAC-SHA256 with the stored salt and 390,000 iterations, compared in
constant time, against `account.pin_hash` (`<salt hex>:<hash hex>`).

Every try is appended to `login_attempts` with the statement Python uses, so
the lockout is one lockout: five failed tries within 15 minutes, wrong
passwords in FlintTrade included, lock both the desk and the Python app
until the fifth-newest failure is 15 minutes old. A right PIN does not
clear earlier failures, as in Python. While locked out the desk checks
nothing, records nothing, and shows when it can be tried again in IST.

The desk opens `auth.db` the way `flinttrade-store` opens a SQLite file
(read and write, never created, WAL, `synchronous = FULL`, a five-second
busy timeout), with a short-lived connection per read or try. It changes no
schema, runs no migration and writes only `login_attempts` rows. It does
not take the workspace lease, which the running backend holds, so the desk
works beside a running FlintTrade. The code is in `desk/src/pin`, separate
from `flinttrade-store`, which would also bring DuckDB's C++ build into the
desk.

The digits are kept in one fixed buffer that is wiped when they are sent
for checking, cleared or dropped, and they are never logged or saved.

### Which workspace

`--workspace <dir>` names it. Otherwise the desk finds it as FlintTrade and
`flinttrade-store` do: `FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`,
then `~/.flinttrade` on Linux, `~/Library/Application Support/flinttrade`
on macOS or `%APPDATA%\flinttrade` on Windows. The desk never creates the
folder. It prints which file locks it, or why it is not locked, when it
starts.

## Settings

One window, opened from the profile menu, the View menu, the tray menu or
Ctrl+, (Cmd+, on a Mac). Escape closes it. Every change applies at once and is
saved; there is no Save button, except for the display name. A list on the
left holds 14 sections in four groups, and the window opens on the section
shown last (Appearance the first time).

This is the first panel moved from the React terminal; the React Settings
page is frozen and takes fixes only. [Desk Settings](../../docs/desk-settings.md)
lists every React setting as kept, merged or cut. What the engine owns is
listed read only, marked **Set in the engine for now**, until the Rust host
serves it; System reads the engine itself once signed in. Nothing in Settings
changes how or whether an order is sent.

**Account**

- **Profile:** the display name shown in the profile menu (up to 40
  characters; spaces are tidied, and an empty name shows "Trader"), with
  **Save name** or Enter. The mode, Demo only, and **Live orders**, shown as
  locked with no control to unlock it. **Lock** (greyed out, with a note,
  when the workspace has no PIN).
- **PIN lock:** the idle-lock time, in minutes, from 1 to 120 (default 15).
  With no PIN in the workspace the time is still kept, and the section
  says the desk does not lock.
- **Security:** the account password, the 6-digit PIN, the authenticator
  (TOTP) and deleting the account, all set in the engine for now.

**Preferences**

- **Appearance:** theme, text size, typefaces and the default link colour.
  **Interface text** is Barlow or the system font; **Numbers and tables** is
  Geist Mono or the system monospace font. The default link colour is the
  one a new widget takes; each widget's own colour is set from its tab menu
  (see [Link colours](#link-colours)).
- **Shortcuts:** every shortcut, read only, and the **Scalper hotkeys**
  switch (off by default). The list comes from one table in
  `desk/src/shortcuts.rs`, which also binds the keys; a test fails if an
  action has a key but is missing from the table, or the other way round.
- **Sounds:** sound effects on or off (on by default), and a button to play
  each one, with the rule for the safety alert.
- **Window:** when the main window is closed, **Keep running in the tray**
  (the default) or **Ask to quit**. With no tray icon on the system, closing
  always asks, and the section says so.

**Trading**

- **Risk and safety:** the Demo order gate's own limits, read only (1 to 500
  lots in one order; the MTM breaker trips at a ₹25,000 day loss), and the
  engine's limits: the daily-loss pause and hard stop, MTM stop-loss and
  target, opening risk capital, and the most open positions, margin in use,
  net delta and net vega. The kill switch is in the Safety widget.
- **Practice:** Practice capital, reset, export and import, and the price
  feed for Practice exits, set in the engine for now.
- **Brokers:** read from the engine on this computer once signed in: the
  broker accounts and whether each is signed in, the brokers FlintTrade has
  adapters for and their API rate limits (see [Brokers](#brokers)).
  Connecting and signing in stay in the terminal for now.

**Data and system**

- **Data:** where each of the desk's own files is kept (see
  [Where the settings live](#where-the-settings-live)), and, read from the
  engine on this computer once signed in, its stores and disk, tick capture,
  the local price store and the recorded datasets (see [Data](#data)).
  Storage folders, dataset leases and history downloads stay in the terminal
  for now.
- **System:** the graphics adapter the desk is drawn with, and, read from the
  engine on this computer once signed in, the engine's health, order latency
  by broker, recent actions and today's order and safety audit (see
  [System and the engine](#system-and-the-engine)).
- **Logs:** where the desk writes its log, with **Copy path** and **Open
  folder** (the system's file manager), and the idle-lock time.
- **About:** the version, the licence (GNU AGPL, version 3 only) and the
  typefaces' licence.

### System and the engine

Settings > System reads the engine running on this computer (`ft.py start`,
the host on `http://127.0.0.1:5100`) over its HTTP API, the way the React
terminal does. It never opens the engine's files, which the engine holds
locked.

- **Signing in.** When the engine runs, System asks for the FlintTrade
  account password, and the authenticator code when one is set up, and
  signs in with them exactly as the terminal does. The password is typed into
  a masked box that keeps it in a buffer wiped after the request; pasting is
  not taken. The session is held in memory only, never saved or logged, and
  is ended in the engine and forgotten when the desk locks, quits or signs out,
  and at 08:00 IST, when the engine ends it anyway.
- **What it shows.** The engine's health (overall, broker sessions, storage,
  disk, memory, the engine's own memory, processor, graphics memory and
  network; "Not measured" where the engine measured nothing), order latency by
  broker (average, p50, p95 and p99, with p99 above 200 ms marked slow and
  above 500 ms too slow), the newest ten actions in the action log, and the
  newest ten events of today's order and safety audit, all in IST. It reads
  them every 30 seconds while System is open, and **Read now** reads them at
  once.
- **Read only.** Signing in and out are the only requests that are not reads,
  and no request is ever sent twice. Nothing here sends an order or changes a
  setting.
- **When the engine is not running** System says so, and lists what it would
  show as "Set in the engine for now"; the rest of the desk carries on in Demo.
- **The address** is `engine_url` in `desk-settings.json`. Only a loopback
  `http://host:port` is used; any other address is replaced by the default.

### Brokers

Settings > Brokers replaces the React terminal's Brokers page and its Accounts
screen (the one that took over from Ditto), which are frozen and take fixes
only. [Desk Brokers](../../docs/desk-brokers.md) lists every React feature as
kept, merged or cut, and which writes stay in the terminal for now.

- **Where it reads.** The engine on this computer, through the same link and
  session as System: `GET /api/v1/native/brokers`, `/api/v1/native/accounts`,
  `/api/v1/accounts/status` and `/v1/rate-limits`, every 30 seconds while the
  section is open and on **Refresh**. None of these answers carries a
  credential, a broker session or a secret, and nothing is written.
- **What it shows.** The number of accounts, how many are signed in and how
  many need a fresh sign-in, and how many brokers are open for sign-in; every
  account in the vault with its label, Primary and Read only tags, broker,
  id (its last four characters only) and state, in the order the terminal
  checked it (Sign-in rejected, Sign-in unconfirmed, Connected (read),
  Connected, Coming soon, Needs a fresh sign-in, Retry later, No live
  session), with when the session ends; each broker, open or coming soon,
  with what keeps it closed, how it signs in, its exchanges and its SDK; and
  the order, data and quote limits by broker.
- **What stays in the terminal.** Connecting an account, signing in again,
  setting the primary account, removing an account and changing rate limits.
  The section lists them so nobody looks for them here.
- **Without the engine.** In Demo, signed out, with the engine stopped or the
  session ended, it says so and offers **Open System settings**. It shows no
  account at all, and never a made-up one.
- **Orders.** Nothing here sends, changes or cancels an order. Signing in to a
  broker does not open Live, and the section says so.

### Data

Settings > Data replaces the React terminal's Data settings page, its local
data panel and the read half of its dataset controls, which are frozen and take
fixes only. [Desk Data](../../docs/desk-data.md) lists every React feature as
kept, merged or cut, and which writes stay in the terminal for now.

- **Where it reads.** The engine on this computer, through the same link and
  session as System: `GET /api/v1/health`, `/api/v1/data/ticks/status`,
  `/v1/historify/bars/summary` and `/api/v1/data/datasets`, every 30 seconds
  while the section is open and on **Refresh**. Nothing is written.
- **What it shows.** Bars in the price store, ticks kept and recorded
  histories, in Indian grouping; the engine's stores and disk, as System words
  them; tick capture's state, its counts, the symbols it captures and each
  fault in plain words; the local price store by bar length, with its first and
  last bar; and each recorded history with its instrument, venue, bar length
  and coverage (3 of 4 bars, 1 bar missing), then FlintTrade's own feeds, not
  open yet.
- **What stays in the terminal.** The fast and archive storage folders,
  acquiring, reading and releasing a dataset, the download list, history
  downloads, the expired option chains, and backups (Phase 10). The section
  lists them so nobody looks for them here. The Bhavcopy fetch is cut.
- **Without the engine.** In Demo, signed out, with the engine stopped or the
  session ended, it says so and offers **Open System settings**. It shows no
  figure at all: Demo keeps no market data.
- **Orders.** Nothing here downloads, records or deletes data, or sends,
  changes or cancels an order.

### Profile menu

The round initial at the right end of the top bar opens the profile menu,
in the look of the reference desk: the display name with "Demo · Live
locked", a **Theme** tile and a **Size** tile that open the theme list (each
with its swatch) and the text-size list in place, a **Sound effects** switch,
then **Profile** (Settings at the Profile section), **Settings**,
**Journal**, **Automation**, **Evaluation**, **Lock** (with a PIN) and **Quit**, which asks
first as everywhere else.

### The log file

The desk appends what it prints at start (which workspace, the PIN status,
the graphics adapter, the layout, the tray) and GPUI's own warnings and
errors to `desk.log`, each line stamped in IST. PINs, passwords and secrets
are never written. Before the file would pass 1 MB it is renamed to
`desk.log.1` (replacing the older one) and a new file is started, so the
log never takes more than about 2 MB.

- Linux: `$XDG_STATE_HOME/FlintTrade/logs/desk.log`, or
  `~/.local/state/FlintTrade/logs/desk.log`
- macOS: `~/Library/Logs/FlintTrade/desk.log`
- Windows: `%LOCALAPPDATA%\FlintTrade\logs\desk.log`

`--log <file>` writes elsewhere. If the file cannot be opened the desk runs
without one and Settings says so.

## Journal

A window of its own, like Settings, opened from the View menu, the profile
menu or Ctrl+Shift+J (Cmd+Shift+J on a Mac); Escape closes it. It replaces
the React terminal's Trade Journal tool, which is frozen and takes fixes only.
[Desk Journal](../../docs/desk-journal.md) lists every React feature as kept,
merged or cut, and why the Coach tab and everything else that uses AI is cut.

- **Where it reads.** The engine on this computer, through the same link and
  session as Settings > System (see [System and the engine](#system-and-the-engine)):
  the fills of a range of IST days from `GET /api/v1/trades/journal` (at most
  1,000, and every tab says so when the range holds more), and today's note
  from `GET /api/v1/journal/notes/<day>`. Each request is sent once and never
  retried.
- **What it writes.** Only today's note, with `PUT` on the same route, 0.8
  seconds after typing stops, as the React tool did. Nothing in the Journal
  sends, changes or cancels an order.
- **Without the engine.** In Demo, signed out, with the engine stopped or the
  session ended, it says so in plain words and offers **Open System settings**
  to sign in. It shows no fill at all, and never a made-up one. Locking the
  desk signs the engine out, and the Journal forgets what it read.
- **The range.** From and To (IST days, YYYY-MM-DD), Strategy, **Show** (or
  Enter) and **Refresh**, and the quick ranges Today, 7 days (the default), This
  month, 90 days and This year.
- **Performance:** net P&L with gross and charges, closed fills won and lost,
  win rate, profit factor, expectancy, average win and loss, reward to risk,
  best and worst fill and largest drawdown; the equity curve; the current
  streak and the longest runs; P&L by strategy (fills restored from a backup
  count in the P&L but not in the scores, and a line says how many), by month,
  by weekday and by symbol.
- **Calendar:** three months ending with the chosen one, Monday first, each
  day shaded by its share of the largest day, today ringed, later days greyed,
  with month totals, a legend and each day's detail on hover; trading, green
  and red days and the net over the three months.
- **Breakdown:** average per closed fill, trading, green and red days, holding
  time, win rate by week and by month, the five best and worst days, the eight
  instruments with the largest P&L either way, and wins by multiple of the
  average loss.
- **Fills:** every fill, newest first, with its IST time; All, Buy and Sell
  with counts, a symbol search, **Copy as CSV** and a footer of the rows shown.
- **Notes:** today's note in IST, with its save state and word count, and
  **Clear**. A note that could not be read cannot be changed until **Try
  again** reads it, so a saved note is never overwritten by an empty box.

Fill times arrive as UTC with no offset, as the trade store keeps them; the
Journal reads them as UTC and shows them in IST.

## Automation

A window of its own, like the Journal, opened from the View menu, the profile
menu, the Automation widget's **Open Automation** or Ctrl+Shift+A
(Cmd+Shift+A on a Mac); Escape closes it. It replaces the React terminal's
Automate page and its Strategy Monitor widget, which are frozen with the
Conditional Triggers and Alerts widgets and take fixes only.
[Desk Automation](../../docs/desk-automation.md) lists every React feature as
kept, merged, cut or left for later, and why webhooks, Telegram and anything
that uses AI are cut.

- **Where it reads.** The engine on this computer, through the same link and
  session as Settings > System: `GET /api/v1/strategies`,
  `/api/v1/backtest/strategies/running`, `/api/v1/cron/jobs` and
  `/v1/scan-alerts` every 30 seconds while the window is open and on
  **Refresh**; a strategy's log from `/api/v1/strategies/<id>/logs` on **Show
  log**; and a day's order audit from `/v1/audit/events`, 50 events a page.
  Each request is sent once and never retried.
- **What it writes.** Nothing. It starts, stops, pauses, resumes, arms or
  changes no strategy, job, trigger or alert, and sends, changes or cancels
  no order.
- **Strategies:** the uploaded strategies, each with its process (Running,
  Stopped, Crashed, Not readable) and why, its memory and time up, and its log
  split into time, level and message; then the strategies running inside the
  engine, with their lifecycle, exchange, ticks processed and a warning when
  one was set aside after a fault.
- **Schedules:** each job by the terminal's name for it, its description, On
  schedule, Paused or Off, its kind of schedule, last run in IST, runs and
  failures, with the engine's housekeeping jobs behind **Show system jobs**.
- **Scan alerts:** each alert, On or Off, what it scans (Nifty 50 · NSE ·
  Daily bars), each condition (RSI (period 14) above 70), how often it runs,
  how long it stays quiet after a match, and its last run in IST.
- **Execution log:** one IST day's order and safety audit, newest first, as
  System words it, with Previous day, Next day, Today and **Load more**.
- **What stays in the terminal.** Uploading, starting, stopping and deleting a
  strategy; stopping a strategy running inside the engine; pausing and
  resuming a job; making and changing scan alerts; conditional triggers; price
  alerts; the post-market report; strategy schedules; and the overnight
  optimisation, which waits on a decision. The window lists them so nobody
  looks for them here.
- **Without the engine.** In Demo, signed out, with the engine stopped or the
  session ended, it says so and offers **Open System settings**. It shows
  nothing read, and never a made-up strategy, job or alert; Demo's examples
  stay in the Automation widget.

## Unsloth Studio

A window of its own, opened from the View menu, the profile menu or
Ctrl+Shift+U (Cmd+Shift+U on a Mac); Escape closes it. It has three tabs:
**Connection**, **Assistant** and **Train**.

Install and run Unsloth Studio with Unsloth Studio's own installer, and make an API
key in Unsloth Studio's own settings. Then, in the **Connection** tab:

1. Type Unsloth Studio's address. It starts as `http://127.0.0.1:8888`, Unsloth Studio's own
   default on this computer, or the address saved last time.
2. Paste the API key. The box is masked and emptied when you press Connect.
3. Press **Connect**. The desk checks the address, asks the server whether
   it is Unsloth Studio, and then whether Unsloth Studio takes the key.

The status line says **Not connected**, **Connecting**, **Connected**,
**Address refused** with why, **Key refused** or **Unsloth Studio not reachable**.
**Disconnect** drops the key from memory. **Open Unsloth Studio in browser** opens
Unsloth Studio's own interface while connected.

Plain `http` is taken only for this computer and private networks
(`127.0.0.0/8`, `::1`, `localhost`, `10/8`, `172.16/12`, `192.168/16`,
`fc00::/7` and Tailscale's `100.64.0.0/10`); `https` is taken for any host.
For Unsloth Studio on another machine, start it there with its own `--host` on a
private network such as Tailscale. The key is held in memory only: never
written to disk or to a log. It moves to FlintTrade's vault once the desk
opens the vault; until then, paste it again after each start. The address is
saved with the desk's settings. The desk does not install, start, stop or
watch Unsloth Studio, places no order and never talks to the engine from this
window. [Desk Unsloth Studio](../../docs/desk-studio.md) has the details.

## Practice

The Mode chip in the top bar opens a menu: **Demo**, **Practice** and
**Live (locked)**, which cannot be chosen. Practice is the engine's Practice
sandbox: the desk reads the Practice account the React terminal shows, and
places no Practice order.

- **When Practice can be chosen.** Only while the desk is signed in to the
  engine (Settings > System) and the engine has said, in the last 30
  seconds, that the session's signed claim is Practice and Live is locked
  on it. The desk asks with `GET /api/v1/operator/status` every 5 seconds
  while signed in. When the menu cannot offer Practice, it says why: signed
  out, not read yet, not confirmed in the last 30 seconds, the engine could
  not say, or the session is Live or example data. The desk's sign-in always
  gets a Practice session; it never asks for Live.
- **Back to Demo by itself.** If the session ends, the engine stops, a read
  fails, the reading goes stale or the claim is anything but Practice with
  Live locked, the desk goes back to Demo and says why in a safety notice
  that stays until it is closed.
- **What it reads.** Every 5 seconds while in Practice, and only after the
  mode has been read as Practice again: `GET /v1/sandbox/funds`,
  `/v1/sandbox/positions` and `/v1/sandbox/orders`. Each is sent once and
  never retried. A 403 shows as not allowed and a 503 as the Practice
  account not open. Nothing is written.
- **Positions** lists the open Practice positions (symbol, exchange,
  product, net quantity, average price, realised and open P&L, and whether a
  position was restored from a backup or has expired). **Orders** lists
  today's Practice orders (time in IST, symbol, side, quantity, type, price,
  fill price and status). **Safety** adds a Practice card: available
  capital, used margin, realised P&L, open P&L, the Practice MTM and the
  engine's own kill switch as the engine reports it.
- **Orders are refused, and nothing is sent.** The engine has no order route
  that serves Practice alone: `POST /api/v1/orders/place`, which the React
  terminal uses for Practice, is also the Live place route and routes by
  the session's claim. So the desk sends no Practice order. Every order, from
  a button, a hotkey, Close, Exit all or **Place basket**, still goes through
  `order_gate::submit`, which in Practice runs `practice_order_gate`. It
  checks, in order: the engine's word on the session, read at the moment of
  the order (signed out, not read, stale, unknown or not Practice is a
  safety notice that stays); the desk's kill switch and MTM breaker, for a
  new trade (closing a position and Exit all are not stopped by them); and
  lots from 1 to 500. Then it refuses: "Practice orders are not sent from the
  desk yet. Nothing was sent." Every refusal is journalled, in Practice, and
  the Demo books are not touched.
- **Kill switch and breaker.** The Safety widget's kill switch works the
  same in Practice. The MTM breaker watches the Practice account's realised
  and open P&L (the Practice MTM) on every tick instead of the Demo
  account's, and trips at the same ₹25,000 day loss. Before the account has
  been read there is no Practice MTM, so the breaker does not trip on
  nothing. Hotkeys stay off by default.
- **Still Demo only.** The scalper, the option chain and the basket keep
  their made-up prices and say "Demo only" across the top: quotes and the
  option chain come from a broker's market data, which the desk does not
  read yet. The chart, open interest, straddle, depth, watchlists, heatmap,
  news, payoff, strategy builder, P&L dashboard, automation widget and the
  utilities stay as they are in Demo.

### Running a Practice day

1. Start the engine in Practice: run it as usual, with its Practice sandbox
   on. Sign in to the React terminal if you want to place Practice orders.
2. On the desk, open Settings > System and sign in to the engine with the
   account password (and the authenticator code when one is set up).
3. Wait a few seconds for the mode to be read, then choose **Practice** from
   the Mode chip. If it is greyed out, the line under it says why.
4. Positions, Orders and Safety now show the Practice account. Place,
   change and cancel Practice orders in the React terminal; the desk shows
   them within 5 seconds.
5. Choose **Demo** from the Mode chip to go back, or sign out; the desk goes
   back to Demo by itself when the session ends at 08:00 IST.

## Typefaces

The desk embeds seven font files in its binary (about 1 MB) and registers
them with GPUI before the first window opens, so it looks the same on every
computer whether or not the fonts are installed:

- **Barlow** (Regular, Medium, SemiBold, Bold) for interface text: labels,
  headings, menus and buttons.
- **Geist Mono** (Regular, Medium, Bold) for numbers: the option chain's
  cells, the Scalper's price, lots, position, P&L and fills, the chart's
  axes and price tags, and the clock. Every digit has the same width, so
  columns of prices line up.

Settings > Appearance can switch either one to the system's own font. The
choice is the theme's font family and monospace family; the panels read the
numbers family through `flinttrade_ui::widgets::numbers_family`. If the
fonts cannot be registered the log says so and the desk uses the system's
fonts.

The files are TrueType, unchanged from the upstream font projects, in
`desk/assets/fonts` with [FONTS.md](desk/assets/fonts/FONTS.md) (each file's
source, version and SHA-256) and the licence in
[OFL.txt](desk/assets/fonts/OFL.txt). Roboto Flex is not shipped: it is a
variable font only, and GPUI draws variable fonts at their default weight.

### Licences

The desk's code is AGPL-3.0-only, like the rest of FlintTrade. The bundled
fonts are under the SIL Open Font License 1.1 (OFL-1.1), which allows
bundling them with software; the licence text and copyright notices ship
beside them in `OFL.txt`. `cargo deny` checks the licences of Rust crates
only, not these files, so a new font needs its licence checked by hand and
its row added to `FONTS.md`.

## Tray and quitting

The desk puts an icon in the system tray (the menu bar on a Mac, the
notification area on Windows) with **Show desk**, **Lock**, **Settings** and
**Quit**. Clicking the icon shows the desk.

- **Closing the main window** hides the desk to the tray: the made-up market,
  any Demo position and the lock keep running, and **Show desk** opens the
  window again with the saved layout. With **Ask to quit** in Settings >
  Window, closing asks the quit question instead.
- **Quit** (tray menu, View menu or Ctrl+Q / Cmd+Q) always asks "Quit the
  desk?" first. If a Demo position is open the question says it will be
  lost, since Demo positions live in memory only.
- **No tray:** with `--no-tray`, or when nothing on the system can show a tray
  icon, closing the main window asks the same question instead of hiding.

The tray uses the `tray-icon` crate (pinned) without its GTK backend. On
Linux it talks StatusNotifierItem over D-Bus directly (through `ksni`), so it
needs no extra system library. KDE Plasma, Xfce, Cinnamon, MATE and most
other desktops show it; stock GNOME shows it only with the AppIndicator
extension. The desk checks for a tray host at start and every 30 seconds and
logs what it finds; with none, closing asks to quit, so the desk is never
left running out of sight. On macOS and Windows the icon is made on the main
thread inside GPUI's own event loop.

## Layouts and widgets

A layout is a dock tree of rows and columns of tab sets, each with its share
of the space. The desk keeps up to five layouts, shown as tabs in the layout
bar; the first start opens **Scalper Zone**. **+** (or **Layouts > Add
layout**) adds an empty layout, which shows the layout picker: five
templates, each with the widgets it opens.

- **Scalper Zone:** the Scalper, with positions, orders, the option chain
  and safety as tabs beside it.
- **Volatility Trading:** a chart, the straddle and the strategy builder
  above open interest and positions, with the option chain, the basket, the
  payoff and watchlists beside them.
- **Classic:** a chart; positions, orders, the P&L dashboard and safety;
  and the option chain, the basket and watchlists, side by side.
- **Watchlist Driven:** watchlists and automation beside a larger chart,
  with positions and orders as tabs.
- **Market Watch:** a larger chart beside the straddle and open interest.

**Layouts > Use a ready-made layout** replaces the layout shown with a
template; **Remove layout** removes it (removing the
only one leaves an empty layout and the picker). Switching layouts plays the tab sound.

The **Widgets** menu adds a widget to the layout shown, in five groups:

- **Trading:** Chart, Option chain, Scalper, Open interest, Straddle, Depth
- **Tracking:** Positions, Orders, Watchlists, News, Heatmap
- **Utilities:** Assistant, Pomodoro, Calculator, Video
- **Control:** Safety, Automation
- **Tools:** Basket, Payoff, Strategy builder, P&L dashboard

Every widget is built. A layout saved with a placeholder for a widget that
was not built then (the calculator, open interest, positions and the like,
from the templates) opens the widget itself; a placeholder whose widget
this desk does not know keeps its place and its link colour.

### Link colours

Each widget's tab menu picks one of five link colours
or Not linked, shown as a dot on its title. Widgets with the same colour
follow the same instrument: choose the call in one chart and every other
chart of that colour shows the call too. A new widget takes the default
link colour from Settings > Appearance. Pomodoro, the calculator and video
have no instrument and no link, and neither do safety and automation, which
cover the whole account, nor the basket, the payoff, the strategy builder
and the P&L dashboard, which work on the one basket and the whole account. The Assistant keeps its link colour like every widget, though nothing it says follows an instrument yet. Depth follows its colour's instrument as the
chart does, and its FUT, ATM CE and ATM PE buttons set it for the colour.
The option chain, open interest and the straddle read the one made-up
underlying, so in Demo they look the same on every colour; they keep their
colour for when there are more.

## Options widgets

Every figure is worked out by `flinttrade-core`; the widgets only draw.
Every word is from `flinttrade-view`'s word list and every number through
its en-IN formatter. Each keeps its view and settings in the saved layout.

- **Open interest.** Views: **OI by strike** (puts green, calls red),
  **OI change** since the open, **GEX** by strike (calls positive, puts
  negative, in rupees per 1% move) with the **gamma flip**, **Gamma density**
  and the **OI tracker** (the change by strike every 15 minutes, newest
  first). **−** and **+** set the strikes either side of the money (2 to
  20, default 8). Above the plot: PCR of open interest with what it
  suggests, PCR of volume, max pain, call and put open interest and their
  change, net GEX, the gamma flip, the peak-gamma strike and the one-day
  move. The spot (the synthetic future from put-call parity), max pain and
  the flip are marked on the plots. The figures come from the core's chain
  analytics (`chain::positioning::{pcr, oi_profile}`,
  `chain::gamma::gamma_density`, `oi::{max_pain, gamma_exposure,
  gamma_flip}`); Greeks and IVs from Black-76 on the made-up prices. When
  the open interest's unit is not known, GEX, the gamma flip and max pain
  show "Not available" with the reason, instead of a guess; Demo declares
  its unit (contracts) so they can be worked out.
- **Straddle.** **ATM straddle** follows the at-the-money straddle, its
  strike moving with the money; **Custom** takes any call strike and any
  put strike (equal strikes make a straddle, different ones a strangle).
  Views: **Premium** through the session with the made-up future and the
  synthetic future on the right axis, **IV over time** (the at-the-money IV
  each minute, with a gap for a minute that has none), **Basis** (the future
  less spot and the synthetic future less spot, each minute, with spot, the
  basis in points and as a share of spot, and parity less future) and **IV
  smile** now (call, put and mid IV by strike, with the skew). Demo has no
  spot of its own, so the made-up spot is the future less its carry at the
  6.5% Demo rate to expiry (the core's `forward::from_carry`, read
  backwards): the future trades at fair value, its basis is that carry and
  shrinks to nothing at expiry, and the synthetic basis shows how far
  put-call parity on the made-up chain sits from it. IVs are the core's implied volatility on the synthetic future
  from `forward::from_put_call_parity`; where there is none the widget says
  why, in the core's words. **Short** or **Long** and **Lots** set the day
  P&L, marked from the session's first minute with the Demo book. Nothing
  is placed.
- **Depth.** Five levels a side (orders, quantity and price), each
  quantity drawn as a bar, the total bid and ask quantity with each side's
  share, the spread, and the day's open, high, low and previous close.

## Option chain and tools

The chain, the basket, the payoff and the strategy builder share one rate,
6.5% in Demo (standing in for the 91-day Treasury bill), and one rule for
units: the chain shows the Greeks per unit (theta per day, vega per IV
point), and the payoff and the strategy builder show them per position
(lots × lot size), each labelled. Every figure comes from `flinttrade-core`.

- **Option chain.** Views: **Table** (calls on the left, mirrored, puts on
  the right: LTP, change %, IV, the four Greeks when **Greeks** is on, time
  value, intrinsic value, OI and its change, in lots or quantity), **IV
  smile** (call and put IV by strike with the synthetic future marked) and
  **Greeks heatmap** (each Greek shaded within its own column). The
  at-the-money row is marked and in-the-money cells shaded. **−** and **+**
  set the strikes either side (3 to 20, default 10). Four expiries, three
  Demo sessions apart: each is priced by Black-76 on its own forward, the synthetic future from
  put-call parity (`forward::from_put_call_parity`), with IVs from the
  core's solver; a strike with no IV says **No IV**, never a made-up figure.
  Only the nearest expiry trades in Demo, so open interest and the day's
  change show there, and the later ones are for looking and for payoffs.
  Clicking a price adds a buy (or, with **Click sells**, a sell) leg to the
  basket. The **Table** view is an NSH screen (`flinttrade-screens`)
  running inside the panel through `nsh-platform-gpui`: the desk sends it
  the worded table and its own colours whenever either changes, and a click
  on a price comes back to the desk, which adds the leg. The screen declares
  that one post and may make no other. The view, the Greeks toggle, the OI unit, the strikes and the
  expiry are saved with the layout.
- **Basket.** Each leg's side, CE, PE or FUT, strike, expiry and lots can be
  changed in place, with a multiplier for every leg and the net premium as
  a credit or a debit. **Place basket** sends the legs in order, each as its
  own Demo order through the order gate, and stops at the first refusal
  (the kill switch, the MTM breaker or any other reason the gate gives), so
  nothing is placed behind a refusal. A basket with a later-expiry option
  or a leg over 500 lots is refused whole. The basket lives in memory and
  is cleared once every leg is sent.
- **Payoff.** The basket's payoff at the first expiry and on a chosen day
  before it (with an IV shift of ±20 points), the breakevens, the maximum
  profit and loss (bounded where they are bounded: a long put's profit stops
  at the strike less the premium), the probability of profit at the market
  rate, and the net Greeks. It uses the core's `options::horizon`, which
  also handles legs on later expiries (a calendar's far leg is valued at
  Black-76 with the time it has left).
- **Strategy builder.** Ten strategies in four outlooks (Bullish: bull call
  spread, bull put spread; Bearish: bear put spread, bear call spread;
  Neutral: short straddle, short strangle, iron condor; Others: long
  straddle, long strangle, long call butterfly), built around the money on the
  chosen expiry with a chosen gap between strikes and lots, with their
  payoff and Greeks before **Add to basket**.
- **P&L dashboard.** The Demo account's day P&L, realised and unrealised,
  each position's day P&L as bars with the winners and losers, the best and
  worst, the session's P&L track with its high and low, and this session's
  filled and refused orders and turnover. Demo keeps one session, so there
  is no calendar of past days.

## Tracking widgets

Every word is from `flinttrade-view`'s word list and every number, price,
quantity, percentage and time through its en-IN formatter (lakh and crore
grouping, ₹, 24-hour IST). Each widget keeps its link colour and its own
settings in the saved layout.

The Demo market has, beside the made-up NIFTY future and its options, ten
made-up stocks (Amber Motors, Bayleaf Foods, Cobalt Steel, Dune Software,
Egret Bank, Fernhill Pharma, Gullwing Power, Heron Cement, Inkwell Telecom
and Jasper Finance), each walking on its own seeded numbers with its own
one-minute candles. They are marked made up wherever they are named, they
have no options and no depth, and adding them leaves the future's walk
exactly as it was for a seed.

- **Positions.** Open and closed positions from the in-memory Demo book
  that the Demo order gate fills: instrument, side, lots and quantity,
  average price, last price, day P&L and total P&L, with the totals (total,
  day, unrealised, realised) and a small plot of the day P&L through the
  session. The day P&L is the P&L made since the session opened, the
  positions held then marked at the previous close. **Exit** on a row and
  **Exit all** are Demo orders like any other: they go through the Demo
  order gate, toast, sound and log as the Scalper's do. Clicking a row
  shows its instrument on the widget's link colour.
- **Orders.** Today's Demo orders, newest first, from the gate's journal:
  time (IST), instrument, side, lots, price, filled or refused with the
  gate's reason, and whether a button or a hotkey placed it. **All**,
  **Filled** and **Refused** filter them. It only reads; nothing here
  places, changes or cancels an order. The journal keeps the newest 5,000
  orders in memory, like the book.
- **Watchlists.** Tabs of watchlists (up to ten, each up to 50 symbols).
  A new desk starts with **My watchlist** (the future and five made-up
  stocks), **Options** (calls and puts near the money) and **RSI above
  60**, a scan view. The **+** menu adds a watchlist or a scan view,
  renames the open one and removes it; **Add symbol** offers the future,
  the made-up stocks and calls and puts two strikes either side of the
  money; each row has move up, move down and remove. Each row shows the
  last price, the change and the change % from the previous close.
  Clicking a row shows it on the widget's link colour. A **scan view**
  lists the symbols (the future and the made-up stocks) that match a saved
  scan now: every condition is evaluated with `flinttrade_core::scan` on
  the closed one-minute candles (the newest 500), every condition must
  hold, and the matches are in the scanner's order. It is worked out again
  when a candle closes. Five scans come ready-made (RSI above 60, RSI below
  40, fast EMA above slow, MACD above signal, volume spike).
- **Heatmap.** One tile per symbol, all the same size, coloured by the
  change from the previous close in the theme's up and down colours, in
  seven steps (within 0.1%, up to 1%, up to 2%, beyond 2% either way), with
  a legend. It shows the Demo market (the future and the made-up stocks)
  or any watchlist, a scan view's matches included. Clicking a tile shows
  it on the widget's link colour.
- **News.** Demo has no news source and the desk makes up no headlines, so
  the widget shows its topic tabs (All, Markets, Stocks, Commodities,
  Other) and its linked-instrument filter over an empty state that says
  news comes from a news feed in Practice and Live. There is no network
  code; the frame and filters are ready for a feed.

## Utilities

- **Pomodoro.** Focus, short break and long break around a ring, with
  start or pause, reset and skip, the session of the round and the focus
  sessions done. The settings section sets the three lengths (focus 1 to
  180 minutes, short break 1 to 60, long break 1 to 120; 25, 5 and 15 by
  default), the sessions before a long break (1 to 12, default 4) and
  whether breaks and focus start by themselves, with a button back to the
  usual times. When a period ends it plays the timer sound, unless
  Settings > Sounds is off. The timer runs on a steady clock, not the wall
  clock; its rules are a pure state machine in `desk/src/pomodoro.rs`
  tested on a clock the tests set. The settings are saved with the layout.
- **Calculator.** A display over a pad (digits, the point, + − × ÷, %,
  back, C and =) that also takes the keyboard while it has focus (digits,
  `+ - * /`, `%`, Enter or `=`, Backspace, Escape or Delete). The arithmetic
  is `flinttrade_core::calculator`, exact in `Decimal`: × and ÷ before + and
  −, then left to right; % is a share of the sum so far after + or −, and a
  hundredth otherwise; dividing by zero and a result too large for `Decimal`
  say so instead of a number. An entry stops at 15 digits, and numbers are
  grouped the en-IN way (12,34,567.5).
- **Video.** The desk has no web view and makes no network calls, so it
  plays nothing: it keeps a list of up to 20 pasted YouTube links or video
  IDs (a `watch?v=` link, a `youtu.be` short link, an `embed`, `shorts`,
  `live`, `v` or `e` link, or the bare ID, with an optional start time) and
  **Open in browser** opens one in the system's web browser. Only YouTube's
  own hosts are taken, and the link opened is one the desk builds from the
  video's ID and start, never the pasted text. The list is shared by every
  video widget and saved in `desk-videos.json` beside the layout.
- **Assistant.** A compact chat with the model running in the Unsloth Studio the
  desk is connected to,
  sharing one conversation with the Unsloth Studio window's Assistant tab: the
  status line, the messages, a message box, Send, Stop and New chat. It has
  no tools and places no orders; see [Desk Unsloth Studio](../../docs/desk-studio.md#assistant).

## Control widgets

FlintTrade's own, in Demo only.

- **Safety.** The **kill switch**: while it is on the Demo order gate
  refuses every new trade, from a button or a hotkey, with a notice that
  stays until it is closed; closing a position and **Exit all** still go
  through. **Exit all** here is the same Demo order as the Positions
  widget's, through the gate. The **MTM breaker** watches the Demo
  account's day MTM (its P&L at the made-up prices, in `Decimal`) on every
  tick and before every order; at a loss of ₹25,000 it trips, the gate
  refuses new trades as for the kill switch, and a notice that stays says
  so. Turning the kill switch off clears a tripped breaker, which trips
  again at once if the loss is still past the limit. The widget shows the
  day MTM, the limit and how much of it is used, the risk limits the gate
  enforces (1 to 500 lots an order; Practice and Live locked), and the
  decision model's (Laya's) state and the last reconciliation, which Demo
  makes up (Ready, and matched at the last five-minute mark) and says so.
  Nothing here touches a live order path or a broker.
- **Automation.** The strategies running, each with its trigger and its
  alert, and the scan alerts: each usable saved scan with what matches it
  now on the made-up candles, as a scan view works it out. Demo runs no
  strategy, so the three strategies are made up and say so; **Pause** and
  **Resume** only change the list, which is saved with the layout. Nothing
  here places, changes or cancels an order. Once the desk is signed in to the
  engine, a part **In the engine** adds the engine's uploaded strategies
  running and its scan alerts on (`GET /api/v1/strategies` and
  `/v1/scan-alerts`, every 30 seconds) and **Open Automation**; the Demo
  strategies and scan alerts above it are unchanged.

## Notices

Every fill and refusal, every kill switch and MTM breaker change and every
scan alert is kept in the notice history, FlintTrade's notification centre
on the desk. The bell (**Notices**) in the top bar shows how many are
unread and opens the history over the dock (Ctrl+Shift+N, or Cmd+Shift+N
on a Mac).

- Each notice has its category (**Orders**, **Safety**, **System** or
  **AI**), the time in IST (the date too when it is not today), the account
  (always Demo here), its title and text, and the widget it is about.
  **Open** shows that widget, adding it to the layout when it is not there.
- Chips show one category or **All**; **Mark all read** and **Clear** act
  on what is shown; each notice can be marked read or dismissed. The search
  box finds notices by title, text or account.
- With the focus in the history, Up and Down (Home and End) choose a
  notice, Enter opens it, R marks it read, Delete dismisses it and Esc
  closes the history (or leaves the search box). A screen reader reads
  each notice whole and hears the unread count as it changes.
- Fills and refusals show a toast and play their sound as before. Safety
  notices (the kill switch, the breaker, and an order refused because the
  account is halted) stay until **Acknowledge**, which marks them read, and
  play the safety alert. While Live is on, the safety alert plays even with
  sounds off (a pure rule, `sound::audible`, with a test); the desk is Demo
  only, so the switch silences it here.
- Scan alerts are kept without a toast or sound: a symbol that starts to
  match a saved scan is named at most once a made-up session, and opening
  the desk alerts nothing, since the made-up market runs fast.
- The history is `flinttrade-store`'s notice database
  (`flinttrade_store::notices`): `notices.db` in the FlintTrade workspace
  when there is one (so it is in the workspace's snapshots and the Journal
  can search it later), else `desk-notices.db` beside the layout file. It
  keeps the newest 5,000 and drops the oldest. When it cannot be opened the
  notices are kept for the run and the history says so. `--bench` keeps
  them in memory.

Demo has no broker or feed to go down, no reconciliation to mismatch, no
decision model to turn Degraded and no Unsloth Studio job, so the System and AI
categories hold only the scan alerts for now; the desk makes up nothing.

## Scalper

The Scalper replaces Phase 6's simple order panel; a layout saved with the
old panel opens the Scalper in its place.

- **Three charts:** the at-the-money call on the left, the made-up future in
  the middle and the at-the-money put on the right, each priced on every
  tick with `flinttrade-core`'s Black-76. Each chart has the same crosshair,
  pan, zoom and drawing tools as the Chart widget, and keeps its own
  drawings. **−**, **ATM** and **+** move a side's strike by one step; the
  strike then stays put until moved again.
- **Order panel:** each side has its lots (1 to 500; anything else is
  brought back inside, and letters are ignored), its value at the last
  price, **Buy**, **Sell** and **Close position**, with net position, average
  price and profit and loss. The middle shows Demo, the day's Demo P&L,
  **Exit all** and the last order.
- Each order shows a toast, plays the filled or failed sound and is written
  to the log, with whether it came from a button or a hotkey.

### Hotkeys

Off until switched on in **Settings > Shortcuts > Scalper hotkeys**. With
the Scalper focused (click it), and Demo the mode:

```text
Shift+Up     buy call
Shift+Left   sell call
Shift+Down   buy put
Shift+Right  sell put
```

Each uses that side's lots. A held key places one order, not one for each
repeat, and the keys do nothing while a lots field is being typed in. The
Buy and Sell buttons show their key when hotkeys are on.

## Sounds

Six short sounds: tab change (switching layouts), start (the desk opens or
unlocks), order filled, order not placed, timer (the end of a Pomodoro
period) and the safety alert (three calls of a high note falling a fourth,
for the kill switch, the MTM breaker and an order refused because the
account is halted). Each is made in code from a small tone recipe, written once to a
WAV file in the `desk-sounds` folder beside the layout file, and played by
the system's own player: `afplay` on a Mac, PowerShell's `SoundPlayer` on
Windows, and `paplay`, `pw-play` or `aplay` on Linux. With no player the desk
stays silent and Settings says so. **Settings > Sounds** turns them off and
plays each one. While Live is on, the safety alert cannot be turned off;
the desk is Demo only. `--bench` is always silent.

## Graphics check

At start the desk asks GPUI which graphics adapter it draws with. If it is a
software renderer (llvmpipe, lavapipe, SwiftShader, the Microsoft Basic
Render Driver) or cannot be told, the top bar shows "Running without a
graphics card: the chart may be slow", and the adapter is printed and logged.
The desk still runs. `--gpu-info` prints what the desk would use and exits.
On a Mac GPUI draws with Metal and does not name the adapter, so the desk
reports Metal and shows no notice.

## Layout

```text
Cargo.toml          the desk's own workspace and lock, outside the root workspace
rust-toolchain.toml Rust 1.100.1, as at the root
ui/                 flinttrade-ui: reusable widgets (chart, option chain, line and bar plots, chip, Buy and Sell buttons), no app state
screens/            flinttrade-screens: NSH screens the desk shows inside its panels (the option chain's table), drawn by NSH 0.10.1
desk/               flinttrade-desk: the app (window, top bar, dock, layouts, widgets, Demo feed, order function, hotkeys, sounds, notices)
```

The desk keeps its own `Cargo.lock` so GPUI's large dependency tree stays out
of the root workspace. `.github/workflows/desk.yml` runs rustfmt, clippy,
the tests, cargo-deny on this lock, a release build and a short start-up
run on Linux. Run it by hand (Actions > Desk > Run workflow) to also build
the desk and run its tests on macOS and Windows.

## Run it

With [rustup](https://rustup.rs) installed:

```sh
cd apps/desk
cargo run --release
```

Rustup fetches Rust 1.100.1 the first time. On Linux the build also needs the
window-system libraries listed in `.github/workflows/desk.yml`.

### Options

```text
--bench <seconds>   redraw every frame for this long, print frame timing, exit
--continuous        redraw every frame without exiting (shows the worst case)
--tick-ms <ms>      time between made-up ticks (default 50)
--seed <n>          seed for the made-up market (default 42)
--layout <file>     layout file (default: in your config folder)
--reset-layout      ignore the saved layout and start from the default
--workspace <dir>   the FlintTrade workspace whose PIN locks the desk
--log <file>        log file (default: in your log folder)
--no-tray           no tray icon; closing the window asks to quit
--gpu-info          print the graphics adapter the desk would use, then exit
```

### Where the settings live

The layouts (up to five, and which one is shown) are saved to
`desk-layout.json` in FlintTrade's config folder:

- macOS: `~/Library/Application Support/FlintTrade/desk-layout.json`
- Windows: `%APPDATA%\FlintTrade\desk-layout.json`
- Linux: `$XDG_CONFIG_HOME/FlintTrade/desk-layout.json`, or
  `~/.config/FlintTrade/desk-layout.json`

The theme, text size, typefaces and link colour are saved to
`desk-look.json`, and the idle-lock time, the Scalper hotkeys switch, the
sounds switch, the display name, the close-to-tray choice and the engine's
address to `desk-settings.json` (with a `version` field; a file saved before it, or by a
later desk with fields this one does not know, still loads), the watchlists and saved scans to
`desk-watchlists.json`, and the video list to `desk-videos.json`, beside the
layout file (beside the `--layout` file
when that option is given), with the generated sounds in `desk-sounds` and,
when there is no FlintTrade workspace, the notice history in
`desk-notices.db`. `--reset-layout` starts from Scalper Zone alone and resets the
layouts only, not the theme. A layout file saved before Phase 7 (one layout,
no list) opens as one layout named "My layout". A missing or unreadable file
starts from the defaults, a damaged layout in the list is dropped, and an
idle-lock time outside 1 to 120 minutes is brought back inside. A missing
watchlists file starts from the seeded watchlists; in a damaged one, a
damaged watchlist, symbol or scan is dropped and the rest kept, and a file
saved before scan views (no scans) gets the ready-made scans. In a damaged
videos file, an entry that is not a video is dropped and the rest kept.

## Tests

`cargo test` covers what does not need a window: the option chain's NSH
screen run headless (it shows the strikes, figures and headings it is sent,
and a click on a price posts that row and option to the desk), every NSH
crate pinned at 0.10.1 in the lock, the table the desk sends holding every
strike and figure of its chain, the feed's determinism for a
seed, the option chain's pricing, the made-up open interest (the same for a
seed, its shape, its drift through the day, carried or started afresh) and
depth (the same for a seed, prices on the tick step either side of the last
price, whole lots, totals at least what is shown), each options widget's
figures against the core's own functions and in en-IN words (including GEX,
the flip and max pain held back when the unit is not known, the straddle's
legs, synthetic future, IV and day P&L, and a thin book), the plots' axis
steps and ranges, each widget's saved settings, Demo fills and profit and loss, the tracking
widgets' figures (positions' day and total P&L with Decimal, the totals,
their order and the session plot; today's orders with the gate's reasons
and the filters; watchlist editing within its limits, saving and loading,
including a file saved before scan views and damaged entries; scan views
evaluated with the core's conditions on the made-up candles and worked out
again only when a candle closes; the heatmap's steps, colours and legend;
and the news empty state with no headline), the utilities (the pomodoro's
periods, pausing, skipping, settings and sessions on a clock the tests set;
the calculator's precedence, percent, division by zero, long entries and
en-IN grouping, in `Decimal`; the video links taken and refused, the start
times, the link the desk opens and the saved list; the Assistant's
words and view models), the control widgets (the kill switch refusing new trades but not
exits, the breaker tripping at the limit, the share of the limit used, the
made-up reconciliation, pausing and resuming the made-up strategies, and the
scan alerts), the notices (each event's category, sound and whether it
stays, the Demo account and the widget link it records, the history in
`flinttrade-store` written through and read back after a restart, marking
read, dismissing, clearing and searching, the list's keyboard moves, times
in IST and counts in en-IN, the bell's count, refusals as orders or safety
notices, and scan alerts named once as they start to match), the futures
basis (the made-up spot carried back to the future by the core, the basis
shrinking to nothing at expiry, and the view's words), Exit and Exit all going only through the Demo order gate and every order (filled or refused) in its
journal, the made-up stocks leaving the future's walk as it was, the
theme-to-colour mapping and its contrast, saving and restoring the layouts
(the five templates and their weights, a layout the dock can read, up to
five layouts, a damaged entry dropped, and a layout file saved before
Phase 7 still loading), the widget groups and that every widget is built, link
colours following one instrument, the order function (lots clamped and
validated, Demo only, nothing filled without a price, Exit all), the hotkey
mapping (off by default, key repeats and other modifiers ignored), the six
sound recipes and the rule that keeps the safety alert on while Live is on (length, loudness, silence at each end, pitch and the WAV
header), the look (including a look file saved before the typefaces were
added) and the settings (every older settings file still loading, a file
without a version or from a later desk, and the display name tidied and held
to 40 characters), the Settings panel's sections, groups and owners, the
profile it shows (Live always locked) and the Demo gate's limits in en-IN
words, the profile menu's lists, the bundled fonts (each file's SHA-256 against
`FONTS.md`, its family and weight as a font database reads them, the rupee
sign and equal-width digits in Geist Mono, and the licence), the chart's
saved drawings and axis labels,
the command line, the shortcut table against the bound actions, the log
file's rotation, the tray menu, what closing the window does, the
software-renderer check, and the link to the engine: loopback-only addresses,
both HTTP framings, the masked entry, and the client against a fake engine on
127.0.0.1 answering with bodies recorded from the real routes (not running,
the host without Flask, signing in with the terminal's request, refusals,
the four reads with the session, parts the session may not read, an ended
session, signing out, and a silent or dropped connection never retried), and
the Journal's reads and its note: the two routes with the session, the note
saved with only its text, and refusals told apart without a retry; and the
Automation window's reads: the six routes with the session and no body, and
refusals (no runner, no scan alert store, a strategy the engine no longer
holds, a session without the audit scope) told apart without a retry.

The PIN lock's tests check the hash against values made with Python's
`hashlib`, the six-digit rule, the lockout's counting and window, the PIN
entry, and a temporary `auth.db` built with Python's own `CREATE`
statements: no PIN, a malformed PIN, a right and a wrong PIN, five failures,
failures Python recorded, and a try waiting for another writer. One test
runs the Python app's `AuthService` against the same file, when
`flinttrade_core` imports; point `FLINTTRADE_DESK_PYTHON` at an interpreter
that has its dependencies (otherwise the test is skipped):

```sh
FLINTTRADE_DESK_PYTHON=../../.venv/bin/python cargo test python_agrees
```
