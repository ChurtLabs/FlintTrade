# Desk

FlintTrade's native desk, written in Rust. Every widget and every window's
page is a screen drawn by NSH (pinned at 0.11.1). The windows themselves, the
top bar, the menus and the lock screen are GPUI Kit on GPUI Fast
(Longbridge's GPUI, which NSH screens need), and the dock is NSH's; see
[The NSH shell](#the-nsh-shell). The desk is in development and unreleased:
it runs from source only (see [Run it](#run-it)), beside today's React
terminal and Electron app, which it will replace later.

It has two modes, Practice and Live, and both need a connected broker:
Practice sends its orders to the engine's Practice account, where they are
simulated at live prices (see [Practice](#practice)), and Live stays locked.

One window holds, inside a dock layout:

- **Top bar:** the Mode chip ("No mode" until Practice is chosen; its menu
  offers Practice and shows Live locked, see [Practice](#practice)), an IST
  clock with the feed status ("Prices live", "Prices stale", "Last prices"
  after the close, or "No prices"; see [Live prices](#live-prices)), and a
  tab for each saved layout (up to five) with **+** for a new one; the tab of
  the layout shown has its menu. At the right end are **Notices** (the bell,
  with how many are unread; see [Notices](#notices)), the basket, the
  Practice account's **Total P&L**, the kill switch, the **Tools** menu
  (Journal, Automation, Evaluation, Unsloth Studio, the price ticker on or
  off, Settings, Lock and Quit), the **Widgets** menu (see
  [Layouts and widgets](#layouts-and-widgets)), the
  [profile menu](#profile-menu) and full screen.
- **Pane:** each pane's row of tabs ends with **+**, which adds a widget as a
  tab right there, a menu for the widget shown, and full size.
- **Ticker:** a line under the top bar with the first watchlist's last prices
  and changes. It shows once one of them has a price.
- **Chart:** candles and volume drawn on NSH canvases, a crosshair with
  its price and candle time, pan (drag or sideways scroll), zoom (scroll),
  and trend-line and horizontal-line drawings (a right click drops a trend
  line half drawn). **Latest** jumps back to the newest candle. It shows the
  future, or the at-the-money call or put, once there are prices. The strip
  over it has the candles' length, the style (candles, hollow candles, line
  or area) and the indicators; the tools stand down its side.
  **Model signals** marks the adopted signal model's call on each closed
  candle of the future: a rising mark under a long, a falling one over a
  short, a quiet dot under a flat. See [Model signals](#model-signals).
- **Option chain:** any index's or share's strikes around the money (the
  test market has NIFTY's on four expiries), priced
  by `flinttrade-core`'s Black-76 on the synthetic future, with IV, the
  Greeks, open interest, an IV smile and a Greeks heatmap, and the adopted
  signal model's latest call on the future as the **Model signal** figure.
  Clicking a price adds a leg to the basket. See
  [Option chain and tools](#option-chain-and-tools).
- **Basket, Payoff, Strategy builder and P&L dashboard:** the legs to place
  together, their payoff at expiry and before it, ten ready-made strategies
  built around the money, and the day's P&L by position and through the
  session. See [Option chain and tools](#option-chain-and-tools).
- **Scalper:** the call, the future and the put of any index or share with
  options side by side, each with its own chart, and a two-sided order panel. See [Scalper](#scalper).
- **Order ticket:** one order at a time, in the desk's mode, with Live
  shown locked. See [Order ticket](#order-ticket).
- **Open interest, Straddle and Depth:** open interest by strike with PCR,
  max pain, GEX and the gamma flip; the straddle's premium, IV and the
  futures basis through the session with the IV smile; and a five-level
  order book. See
  [Options widgets](#options-widgets).
- **Portfolio:** what a real broker account holds, read only: its holdings
  with what they cost and are worth, its positions, the money free to trade
  and what a fall in the pledged holdings would take from it, and the pledged
  holdings with their haircuts. It asks the broker through the engine every 30
  seconds (`GET /api/v1/native/accounts/<broker>/<account>/{funds,holdings,positions}`).
  A figure the broker leaves out reads "Not given", never zero, and a holding
  without a price is left out of the totals and counted under them. **MTF**
  shows what the broker has lent on margin-funded shares and what a day of it
  costs (`…/mtf-loans`, asked only while there are such shares). No broker says
  either, so every figure there is called an estimate, and one that can't be
  worked out is not given, with why. **MTF list**, for an Upstox account, is
  every share Upstox lends money to buy (`…/funded-shares`), found by its
  code, with how many of it are held.
- **Agent:** the engine's Practice agent, in Practice only. **Start in
  Practice** takes the NSE shares it may trade and the most shares in one
  position, or NIFTY and SENSEX, on which it buys one lot of a call or a put;
  then entries a day, stop-loss, target and the day's loss it stops at;
  from then on the engine places Practice orders by itself. The widget shows
  what it holds and each thing it did with its reason, its limits, and its
  earlier runs, and **Stop and close its positions** ends it. The kill switch
  ends it too. It needs a chat model loaded in the Unsloth Studio connected for
  AI orders; with Python running it is off until `ai.autonomous_agent.enabled`
  is set in the workspace (see [the agent's own page](../../docs/AGENT_HARNESS.md)). It
  sends `POST /api/v1/ai/agent/start` and `/stop`, marked Practice; it never
  touches Live.
- **Positions, Orders, Watchlists, Heatmap and News:** the Practice
  account's positions and orders, today's desk orders with the gate's
  reasons, watchlists and scan views, a heatmap of the change from the
  previous close, and news of the shares held and watched.
  See [Tracking widgets](#tracking-widgets).

In Practice with a broker account connected, every widget that needs prices
shows the live ones the engine streams from that broker's feed; see
[Live prices](#live-prices). Without them each shows a plain empty state: "No market data yet." Nothing on the desk makes up a price.

When the workspace has a PIN, the desk opens behind a **lock screen** and
shows no panel until FlintTrade's own PIN is entered. See [PIN lock](#pin-lock).

Panels can be dragged, split, tabbed and closed. The layouts, each widget's
link colour, the chart's zoom and its drawings, the Scalper's lots, the
theme, the text size, the typefaces and the default link colour are saved and
restored on the next start.

The desk ships its own typefaces: Barlow, for interface text and for numbers,
and Geist Mono. See [Typefaces](#typefaces).

A separate **Settings** window (profile menu, Tools menu, Ctrl+, or Cmd+, on
a Mac) has 18 sections in four groups. See [Settings](#settings). Closing the
main window hides the desk to the system tray rather than quitting it, unless
Settings > Window says to ask instead. See [Tray and quitting](#tray-and-quitting).
A **Journal** window (Tools menu, profile menu, Ctrl+Shift+J or Cmd+Shift+J)
shows the engine's trade journal once the desk is signed in to the engine,
and says so plainly when it is not. See [Journal](#journal). An **Automation**
window (Tools menu, profile menu, the Automation widget, Ctrl+Shift+A or
Cmd+Shift+A) puts saved strategies on a schedule in Practice, keeps scan
alerts, and shows how the day went, what FlintTrade told and the order audit.
See [Automation](#automation).
A **Strategies** window (Tools menu, profile menu, Ctrl+Shift+S or
Cmd+Shift+S) turns a script from another platform into a FlintTrade strategy,
says what became of every line, and lists the saved ones. See
[Strategies](#strategies).
An **Unsloth Studio** window (Tools menu, profile menu, Ctrl+Shift+U or Cmd+Shift+U)
connects to the Unsloth Studio you run yourself, by its address and an API
key made in Unsloth Studio. See [Unsloth Studio](#unsloth-studio). An **Evaluation** window (Tools menu, profile menu,
Ctrl+Shift+E or Cmd+Shift+E) reads the decision model's state and the Live
qualification record, lists the engine's model runs and adoptions, shows a
model run's backtest and forward test side by side and an adoption with its
qualification evidence, and says whether each saved model's copy (Perpetual
for the signal model, ONNX for the advisor and the forest) and manifest are
ready and how signal retraining went, once signed in, read
only. See
[docs/desk-studio.md](../../docs/desk-studio.md#evaluation).

## Model signals

The engine keeps the signal model it trades with in the workspace's
`models` folder and, whenever it saves or adopts one, writes the model's
own Perpetual text and a manifest beside it (`signal_model.perpetual.json`,
`signal_model.manifest.json`). The desk reads that copy when it starts and
looks at the manifest again every 30 seconds; when the manifest changes (a
new model adopted, or a retraining accepted) it reads and checks the model
again. A copy whose text does not hash to the manifest's digest, whose
boosters do not fit the manifest, or that is not a signal model (its
features are not the signal model's, or its labels are not `SELL`, `HOLD`
and `BUY`), is refused and never scored with (`core/src/signals.rs`). A
signal model saved before Perpetual replaced LightGBM left an ONNX copy
(`signal_model.onnx`) and an ONNX manifest: the desk refuses it and says to
train the signal model again.

The model scores the future's closed one-minute candles on this computer,
with `flinttrade-models` (Perpetual in Rust, no Python), on the same 18 features the
trainer builds. A call is worked out once a candle closes or the model
changes, never on a tick. `BUY` reads as long, `SELL` as short and `HOLD` as
flat. A call is a reading on the screen: nothing here reaches the order
gate.

- **Chart.** The **Model signals** switch sits beside the drawing tools. It
  is off until turned on and kept with the layout. While it is on, each
  closed candle in view shows its call: a rising mark under a long's low, a
  falling one over a short's high, a small quiet dot under a flat. The
  newest candle, still open, has none. With no adopted model the switch
  cannot be turned on and says **No adopted model** (**Model refused** when
  the files are there but fail their checks). On an option's chart it says
  **Future only**, because the model reads the future's candles.
- **Option chain.** The **Model signal** figure, beside the synthetic
  future and the ATM IV, gives the future's latest call: **Long**,
  **Short** or **Flat**, **Warming up** while there are too few closed
  candles for the indicators, or why there is none. The model scores the
  underlying, not each strike, so the chain shows one call rather than a
  column.

Retrained per-instrument signal bundles are not read yet: the calls are
always the shared `signal_model`'s.

## Two modes

- **Practice and Live, both behind a broker.** The desk opens with no mode.
  Practice can be chosen once the engine confirms a Practice session and a
  connected broker; see [Practice](#practice). Live is shown locked and
  nothing on the desk unlocks it. There is no example or made-up mode.
- **No made-up market.** The only prices are your broker's, in Practice, and
  only the chart, the Scalper, the order ticket, the watchlists, the
  heatmap, the option chain, open interest and the depth widget read them;
  the other price widgets say they have no market data. The tick
  simulator in `core/src/feed.rs` (a seeded walk for a NIFTY future, its
  options, ten shares, open interest and a five-level book) is test data: it
  is built only by `cargo test`, to check the widgets' figures, and never
  runs in the app.
- **Practice orders only, while Live is locked.** Every desk order, from a button, a hotkey or
  **Place basket**, goes through one function, `order_gate` in
  `core/src/order_gate.rs` (the desk's `desk/src/order_gate.rs` hands it
  each order and says what came of it). It refuses with no mode, checks the engine's word
  on the session in Practice, then the kill switch and MTM breaker, then the
  lots (1 to 5), then the contract and its live price, and sends what
  passes to the engine's Practice account (see [Practice](#practice)). With
  `LIVE_OPEN` false it refuses every Live order. Every order is journalled with what became of
  it. Nothing fills in memory. The one connection the desk makes is to the
  engine on this computer (see [System and the engine](#system-and-the-engine)).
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
- **Lock again** with **Lock** in the Tools menu, or
  Ctrl+Shift+L (Cmd+Shift+L on a Mac), or **Lock** in the tray menu. The
  desk also locks itself after a time without a key press, click, scroll or
  pointer move: 15 minutes unless changed in Settings, from 1 to 120.
- **No workspace or no PIN:** the desk opens unlocked, with no mode, and the top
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
works beside a running FlintTrade. The code is in `core/src/pin`, separate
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

One window, opened from the profile menu, the Tools menu, the tray menu or
Ctrl+, (Cmd+, on a Mac). Escape closes it. Every change applies at once and is
saved; there is no Save button, except for the display name. A menu
down the left side holds the 18 sections in four groups, each under its
group's name, and the window opens on the section shown last (Appearance
the first time).

This is the first panel moved from the React terminal; the React Settings
page is frozen and takes fixes only. [Desk Settings](../../docs/desk-settings.md)
lists every React setting as kept, merged or cut. What the engine owns is
read and changed there once signed in. Nothing in Settings
changes how or whether an order is sent.

**Account**

- **Profile:** the display name shown in the profile menu (up to 40
  characters; spaces are tidied, and an empty name shows "Trader"), with
  **Save name** or Enter. The mode in effect (or "No mode"), and **Live orders**, shown as
  locked with no control to unlock it. **Lock** (greyed out, with a note,
  when the workspace has no PIN).
- **PIN lock:** the idle-lock time, in minutes, from 1 to 120 (default 15).
  With no PIN in the workspace the time is still kept, and the section
  says the desk does not lock.
- **Security:** a new password, a new 6-digit PIN, and an authenticator app
  set up or moved to another phone. Each asks for the password in use, and the
  password and the authenticator for a code of the app in use too. A new
  password signs every other screen out. Nothing typed here is kept or shown.
  Deleting the account is under **Delete everything**.

**Preferences**

- **Appearance:** theme, text size, typefaces and the default link colour.
  **Interface text** is Barlow or the system font; **Numbers and tables** is
  Barlow, Geist Mono or the system monospace font. The default link colour is the
  one a new widget takes; each widget's own colour is set from its tab menu
  (see [Link colours](#link-colours)). **Rises and falls** are green and red,
  or blue and orange for anyone who finds those two hard to tell apart; every
  chart and figure follows. **Amounts** hides your money figures, such as
  profit, funds and positions, behind dots until you show them again.
- **Shortcuts:** every shortcut, and the **Scalper hotkeys** switch (off by
  default). **Change** waits for new keys; keys that another shortcut or
  typing uses are refused, and **Use the usual keys** puts them all back. Your
  own keys are saved in `desk-settings.json`. The Scalper's keys and the ones
  that close a window are fixed. The list comes from one table in
  `desk/src/shortcuts.rs`, which also binds the keys; a test fails if an
  action has a key but is missing from the table, or the other way round.
- **Sounds:** sound effects on or off (on by default), and a button to play
  each one, with the rule for the safety alert; and what the computer's voice
  reads aloud (off by default), see [Read aloud](#read-aloud).
- **Window:** when the main window is closed, **Keep running in the tray**
  (the default) or **Ask to quit**. With no tray icon on the system, closing
  always asks, and the section says so. **Keep this computer awake** (the
  default) holds off sleep while you have a position in a market that is open;
  closing a laptop's lid can still put it to sleep. The quit question says how
  many Practice positions nobody will watch, beside the Live ones with no stop
  at the broker.

**Trading**

- **Risk and safety:** the desk order gate's own limits, read only (1 to 5
  lots in one order; the MTM breaker trips at a ₹25,000 day loss), and the
  engine's limits: the daily-loss pause and hard stop, MTM stop-loss and
  target, opening risk capital, and the most open positions, margin in use,
  net delta and net vega. With an engine on the Rust order routes it instead
  shows the order limits to change with the PIN, each Live account to pause,
  and the kill switch, which
  the PIN turns off here. AI's permission to trade in Live is given and ended
  here too, with a list of who was allowed, on which account and what ended it.
- **Practice:** the money Practice starts with (₹1,000 or more; what is there
  now moves by the difference), and **Start Practice again**, which asks once
  more and then clears its orders, trades and positions. Both only while
  Practice is the mode.
- **Brokers:** read from the engine on this computer once signed in: the
  broker accounts and whether each is signed in, the brokers FlintTrade has
  adapters for and their API rate limits (see [Brokers](#brokers)).
- **AI models:** the user's AI providers, the AI that chooses the agent's
  trades, the one that reads the morning's news and the one that helps the
  user, the notes they remember, and what size of model
  this computer can run (`desk/src/settings_window/models.rs`). A key goes
  into a masked box and is never shown again. A model gets a job once it
  answered a test, which is timed; a cloud one trades only after the user
  accepted what its provider's rules say. See
  [AI providers](../../docs/API.md#ai-providers-v1aimodels).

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
- **About:** the version, the licence (GNU AGPL, version 3 only), the
  typefaces' licence, and **by churtlabs**, which opens the makers' site in
  the browser.

### System and the engine

Settings > System reads the engine running on this computer (`ft.py start`,
the host on `http://127.0.0.1:5100`) over its HTTP API, the way the React
terminal does. It never opens the engine's files, which the engine holds
locked.

An installed desk starts the engine itself: when `flinttrade-host` sits beside
the desk's program, the desk starts it on that address and holds its standard
input open, so it ends with the desk (`core/src/engine/launch.rs`). Its log is
`engine.log`, beside the desk's. A desk run from source starts none.

- **Signing in.** When the engine runs, System asks for the FlintTrade
  account password, and the authenticator code when one is set up, and
  signs in with them exactly as the terminal does. The password and the code
  are typed into masked boxes that are never sent text back, never copied
  out and take no paste; the desk keeps what is typed in a buffer wiped each
  time the box changes, after the request and when another section is shown. The session is held in memory only, never saved or logged, and
  is ended in the engine and forgotten when the desk locks, quits or signs out,
  and at 08:00 IST, when the engine ends it anyway.
- **A new user.** While the engine has no account, or setup stopped part way,
  the desk opens **Set up FlintTrade** once by itself, and System keeps a
  button for it. Six steps: what trading risks, the account (name, email,
  password and six-digit PIN), how you trade, your broker, the limits that are
  on from the start, and what is ready. How you trade only picks the layouts
  put on the desk. Setup opens the engine's credential vault with a secret made
  at random, which the engine keeps in the system keychain, or in a file only
  you can read where there is none; the desk forgets it, and wipes the
  password and PIN once the account is made. Setup stopped half way carries on
  after the account's password.
- **What it shows.** The engine's health (overall, broker sessions, storage,
  disk, memory, the engine's own memory, processor, graphics memory and
  network; "Not measured" where the engine measured nothing), order latency by
  broker (average, p50, p95 and p99, with p99 above 200 ms marked slow and
  above 500 ms too slow), the newest ten actions in the action log, and the
  newest ten events of today's order and safety audit, all in IST. It reads
  them every 30 seconds while System is open, and **Read now** reads them at
  once.
- **Read only.** Setup, signing in and signing out are the only requests that
  are not reads, and no request is ever sent twice. Nothing here sends an order
  or changes a setting.
- **When the engine is not running** System says so and shows no
  figures; the desk has no mode until it can read the engine.
- **The address** is `engine_url` in `desk-settings.json`. Only a loopback
  `http://host:port` is used; any other address is replaced by the default.

### Brokers

Settings > Brokers replaces the React terminal's Brokers page and its Accounts
screen (the one that took over from Ditto), which are frozen and take fixes
only. [Desk Brokers](../../docs/desk-brokers.md) lists every React feature as
kept, merged or cut.

- **Where it reads.** The engine on this computer, through the same link and
  session as System: `GET /api/v1/native/brokers`, `/api/v1/native/accounts`,
  `/api/v1/accounts/status` and `/v1/rate-limits`, every 30 seconds while the
  section is open and on **Refresh**. None of these answers carries a
  credential, a broker session or a secret.
- **What it shows.** The number of accounts, how many are signed in and how
  many need a fresh sign-in, and how many brokers are open for sign-in; every
  account in the vault with its label, Primary and Read only tags, broker,
  id (its last four characters only) and state, in the order the terminal
  checked it (Sign-in rejected, Sign-in unconfirmed, Connected (read),
  Connected, Coming soon, Needs a fresh sign-in, Retry later, No live
  session), with when the session ends; each broker, open or coming soon,
  with what keeps it closed, how it signs in, its exchanges and its SDK; and
  the order, data and quote limits by broker. A broker whose Live orders
  nobody has confirmed with real money says so in the list, under the
  accounts and while signing in, going by the engine's
  `tried_with_real_money`; one that holds dollars (Delta Exchange) says that
  limits in rupees are not used there.
- **Signing in.** **Connect** beside a broker asks for what that broker needs,
  one form for each of its ways in. Where the broker has its own page, the desk
  opens it in the browser and moves on by itself once the person has signed in.
  It ends with what works: sign-in, funds, holdings and positions, each tried
  just then. **Sign in again** uses the keys the engine keeps and asks for new
  ones only when those will not do. **Remove** asks first, and changes nothing
  at the broker.
- **Keys.** They go to the engine on this computer, which keeps them encrypted.
  The desk never saves, logs or shows them, and wipes them after a sign-in, on
  leaving the form and when it locks.
- **Not built yet.** Setting the primary account and changing rate limits.
- **Coach.** The user's own AI looks at the scores of the days shown
  (`desk/src/journal_window/coach.rs`). The tab first shows the whole question
  and who it goes to, and only Send sends it. It holds scores, symbols and the
  best and worst days, no account, broker or order number, and today's note
  only when that switch is on. What it says to try can be kept as a note the
  AIs remember. Nothing it says does anything by itself.
- **Without the engine.** Signed out, with the engine stopped or the
  session ended, it says so and offers **Open System settings**. It shows no
  account at all, and never a made-up one. Practice needs a connected broker
  here.
- **Orders.** Nothing here sends, changes or cancels an order. Signing in to a
  broker does not open Live, and the section says so.

### Data

Settings > Data replaces the React terminal's Data settings page, its local
data panel and the read half of its dataset controls, which are frozen and take
fixes only. [Desk Data](../../docs/desk-data.md) lists every React feature as
kept, merged or cut.

- **Where it reads.** The engine on this computer, through the same link and
  session as System: `GET /api/v1/health`, `/api/v1/data/ticks/status`,
  `/api/v1/data/recorder`, `/v1/historify/bars/summary` and
  `/api/v1/data/datasets`, every 30 seconds while the section is open and on
  **Refresh**.
- **What it changes.** Only the price recorder: on, off, and the space it may
  use. A smaller limit that would delete recorded days asks first.
- **What it shows.** Bars in the price store, ticks kept and recorded
  histories, in Indian grouping; the engine's stores and disk, as System words
  them; tick capture's state, its counts, the symbols it captures and each
  fault in plain words; the local price store by bar length, with its first and
  last bar; and each recorded history with its instrument, venue, bar length
  and coverage (3 of 4 bars, 1 bar missing), then FlintTrade's own feeds, not
  open yet.
- **Not built yet.** Choosing the storage folders and downloading a list of
  symbols ahead of time. The section lists them so nobody looks for them here.
  Past prices are downloaded when something needs them, and expired options are
  in the Past prices widget. The Bhavcopy fetch is cut.
- **Without the engine.** Signed out, with the engine stopped or the
  session ended, it says so and offers **Open System settings**. It shows no
  figure at all.
- **Orders.** Nothing here downloads, records or deletes data, or sends,
  changes or cancels an order.

### Backup, updates and problem reports

Four sections that look after FlintTrade itself, and a part of Brokers,
through the engine and the same session as System. Each is one read, and every button answers with how
things stand then. An engine without a part says so. Nothing here sends,
changes or cancels an order.

- **Backup** (`/v1/backups`): a passphrase typed twice, the folder, how many
  daily backups to keep and whether downloaded prices go in; **Back up now**;
  the backups found, each to check or restore; and **Open a backup file** for
  one from another computer. A restore goes in at the next start, and can be
  called off until then. A passphrase is masked, never saved by the desk, and
  dropped when another section is shown or the desk locks.
- **Updates** (`/v1/updates`): the version, a look for a new one, its download
  and its installation, the daily look, going back a version, and the set of
  exchange rules in use. Nothing is downloaded or installed without a press.
  When the engine says to wait, such as while a market is open, its words are
  shown and it takes **Install anyway**. The desk then closes for the
  installation.
- **Problem reports** (`/v1/reports`): whether a crash asks, sends or does
  nothing; a report the user writes; and each waiting report exactly as it
  would go, to send, open as a GitHub issue, add a note to or delete.
- **Delete everything** (`/v1/erase`): the folders that go with their sizes,
  the ones the user chose that stay, and that positions and orders at a broker
  stay open there. It takes the account's PIN and a second press. The desk
  then closes, and the engine's helper deletes the files and the vault's
  password in the system keychain.
- **Registered internet address** (`/v1/address`), under Brokers: the address
  and spare the user registered with each broker, beside this computer's own.
  That is looked up only on **Check this computer**. A difference warns, and
  never holds an order back.

### Profile menu

The round initial at the right end of the top bar opens the profile menu,
in the look of the reference desk: the display name with the mode
("No mode" or "Practice") and "Live locked", a **Theme** tile and a **Size** tile that open the theme list (each
with its swatch) and the text-size list in place, a **Sound effects** switch,
then **Profile** (Settings at the Profile section), **Settings**,
**Journal**, **Automation**, **Evaluation**, **Unsloth Studio**, **Lock** (with
a PIN) and **Quit**, which asks first as everywhere else.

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

A window of its own, like Settings, opened from the Tools menu, the profile
menu or Ctrl+Shift+J (Cmd+Shift+J on a Mac); Escape closes it. It replaces
the React terminal's Trade Journal tool, which is frozen and takes fixes only.
[Desk Journal](../../docs/desk-journal.md) lists every React feature as kept,
merged or cut.

- **Where it reads.** The engine on this computer, through the same link and
  session as Settings > System (see [System and the engine](#system-and-the-engine)):
  the fills of a range of IST days from `GET /api/v1/trades/journal` (at most
  1,000, and every tab says so when the range holds more), and today's note
  from `GET /api/v1/journal/notes/<day>`. Each request is sent once and never
  retried.
- **What it writes.** Only today's note, with `PUT` on the same route, 0.8
  seconds after typing stops, as the React tool did. Nothing in the Journal
  sends, changes or cancels an order.
- **Without the engine.** Signed out, with the engine stopped or the
  session ended, it says so in plain words and offers **Open System settings**
  to sign in. It shows no fill at all, and never a made-up one. Locking the
  desk signs the engine out, and the Journal forgets what it read.
- **Whose fills.** **Practice**, or **At your brokers**: the real trades the
  engine read from the accounts signed in, also those made in another app, by
  account instead of strategy. It opens on the brokers' only while the desk is
  in Live. The two are never shown together, and real trades do not stand
  under the Practice band.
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
- **Charges** (At your brokers only): what Upstox says it charged on the days
  shown, beside the engine's estimates for the trades it kept, by kind of
  trading, with the gap between them, and what it was for (brokerage, STT,
  GST and the rest). Read from `GET /api/v1/journal/charges` for each Upstox
  account when the tab is opened, at most a year at once. Where a trade has no
  estimate there is no gap to show, and it says so.
- **Notes:** today's note in IST, with its save state and word count, and
  **Clear**. A note that could not be read cannot be changed until **Try
  again** reads it, so a saved note is never overwritten by an empty box.

Fill times arrive as UTC with no offset, as the trade store keeps them; the
Journal reads them as UTC and shows them in IST.

## Automation

A window of its own, like the Journal, opened from the Tools menu, the profile
menu, the Automation widget's **Open Automation** or Ctrl+Shift+A
(Cmd+Shift+A on a Mac); Escape closes it. It replaces the React terminal's
Automate page and its Strategy Monitor widget, which are frozen with the
Conditional Triggers and Alerts widgets and take fixes only.
[Desk Automation](../../docs/desk-automation.md) lists every React feature as
kept, merged, cut or left for later, and why webhooks, Telegram and anything
that uses AI are cut. What it shows depends on the engine: one without Python
has the schedules, the day's report and the notices; one with Python has the
uploaded strategies and the ones it runs inside instead.

- **Where it reads.** The engine on this computer, through the same link and
  session as Settings > System: `GET /api/v1/cron/jobs` and
  `/v1/scan-alerts`, with `/api/v1/automation/schedules` and
  `/api/v1/automation/notices` (without Python) or `/api/v1/strategies` and
  `/api/v1/backtest/strategies/running` (with it), every 30 seconds while the
  window is open and on **Refresh**; a day's report from
  `/api/v1/automation/report`; a strategy's log from
  `/api/v1/strategies/<id>/logs` on **Show log**; and a day's order audit from
  `/v1/audit/events`, 50 events a page.
- **What it writes.** A schedule, a scan alert, and whether a job is paused,
  each on a press and sent once. When the answer is lost it says so and reads
  the list again; it never sends a change twice. Nothing here places a real
  order: a schedule's strategy trades the Practice account, and a scan alert
  only tells.
- **Schedules:** each saved strategy on a schedule, with its contract, its
  times and days, whether it is on, running or waiting for prices, and what
  became of its last start. **Add a schedule** and **Change** open a form:
  the strategy, what it trades, how it holds it, its money, when it starts
  and stops, its days, whether it closes what it holds as it stops, and which
  warnings are accepted beforehand. Under them, each job by name, with its
  description, its state, last run in IST, runs and failures, and **Pause**
  or **Resume**; the housekeeping jobs are behind **Show system jobs**.
- **Scan alerts:** each alert, On or Off, what it scans (Nifty 50 · NSE ·
  Daily bars), each condition (RSI (period 14) above 70), how often it runs,
  how long it stays quiet after a match, its last run in IST and what that
  found or could not read. **Add a scan alert** and **Change** open its form.
- **Day report:** one IST day, a part for Practice and one for each broker,
  never added together: the result after and before charges, the charges, the
  trades closed, the best and the worst, and the result by strategy. Charges
  are estimates; when one is not known, no result after charges is shown.
- **Notices:** what was told, the newest first: scan matches, what each
  schedule did or why it did not start, the day's report and warnings. Each
  also shows once at the top right and stays behind the bell, and the widget
  shows the newest three.
- **Strategies** (with Python)**:** the uploaded strategies, each with its process (Running,
  Stopped, Crashed, Not readable) and why, its memory and time up, and its log
  split into time, level and message; then the strategies running inside the
  engine, with their lifecycle, exchange, ticks processed and a warning when
  one was set aside after a fault.
- **Execution log:** one IST day's order and safety audit, newest first, as
  System words it, with Previous day, Next day, Today and **Load more**.
- **What stays in the terminal** (with Python)**.** Uploading, starting,
  stopping and deleting a strategy; stopping a strategy running inside the
  engine; and conditional triggers. The window lists them so nobody looks for
  them here. The overnight tests have a page of their own
  in the Strategies window.
- **Without the engine.** Signed out, with the engine stopped or the
  session ended, it says so and offers **Open System settings**. It shows
  nothing read, and never a made-up strategy, job or alert.

## Learn

A window of its own, opened from the Tools menu, the profile menu or F1;
Escape closes it. Everything in it is built into the desk, so it needs no
engine, no broker and no internet.

- **Lessons.** The lessons of `docs/learn`, all of them or those for one kind
  of trader, with how long each takes and how many are read. A lesson ends
  with something to try and the pages its facts come from. Which ones are
  read is kept with the desk's other settings (`desk-settings.json`).
- **Trading words.** What each word means, by group, with a search box.

## Strategies

A window of its own, opened from the Tools menu, the profile menu or
Ctrl+Shift+S (Cmd+Shift+S on a Mac); Escape closes it. Its
sections are **Import**, **Saved**, **Ready strategies**, **Running**,
**Option strategies** and **Overnight**.

- **Import.** Paste a script or open its file, and choose **Convert**. The
  platform is worked out from the text and can be picked by hand. The candle
  and the price step are asked for because some scripts leave them out. The
  desk reads the script itself (`crates/strategy-import`), so this needs no
  engine and no sign-in, and the script is never run. A MetaTrader file, a
  NinjaTrader export and an Excel workbook can be opened too; compiled files
  are refused and macros are never read.
- **A draft by an AI.** The desk has no reader for MetaTrader, NinjaTrader,
  EasyLanguage, Excel formulas, other platforms or a strategy in your own
  words. For these it shows the text that would be sent, with the lines a key
  or password was taken out of, and names the Unsloth Studio and the model it
  goes to. Nothing is sent before **Send** is pressed. The model has no tools.
  FlintTrade checks the answer and may ask it to correct it, at most twice, and
  **Stop** ends it (`desk/src/draft_ask.rs`). The outcome says that an AI wrote
  it, and so does the list of saved ones. It was tried on a stand-in for Unsloth
  Studio, not with a real model.
- **What became of each line.** The script stands on the left with a mark on
  every line. On the right the lines are grouped, what matters most first:
  **Not converted**, **Works differently**, **Left out, no effect on orders**
  and **Converted**. Pressing a line shows it in the script.
- **Saving.** `POST /api/v1/strategy-files` keeps the strategy, the script and
  the report together, as version 1. It is sent once and never retried; when
  the answer is lost, the window says it is not known whether it was saved.
- **Saved.** `GET /api/v1/strategy-files`, with **Remove** (`DELETE`) and
  **Undo**, which brings it back with `POST`.
- **Record.** What a saved strategy has done on the Practice account, by
  version (`GET /api/v1/strategy-runs/record/{id}`,
  `desk/src/strategy_record.rs`): what it made or lost after estimated charges,
  its best and worst trade, its deepest fall and its newest 200 trades. Above
  them it says what the figures leave out: entries not closed while it ran,
  trades closed at a price that is not known, and entries refused, with why.
  With fewer than 30 trades it says that the result may be luck.
- **Ready strategies.** Well-known trading rules to read and copy, each with
  what came of its test (`GET /api/v1/strategy-tests/ready`,
  `desk/src/ready_strategies.rs`). One that failed says so in the list, where
  its rules are read, directly above **Save a copy**, and again on the form
  that starts a saved one with the same rules, whatever its name. A switch
  hides the failed ones. None is recommended.
- **Editor.** **Edit** opens a saved strategy, and **New strategy** starts one.
  Its rules are a list of blocks. The block chosen has boxes beside it, or the
  whole strategy shows as code, with completions and mistakes by line. Both
  change one draft (`core/src/strategy_edit.rs`), with **Undo** and **Redo**.
  A mistake holds the save back. **Save strategy** sends `PUT` once, as the
  version after the one opened; when a newer one was saved in the meantime,
  the window asks which to keep. **Versions** opens an older one as a change
  that can be undone. Unsaved changes are asked about before the window closes
  or another strategy opens.
- **Test.** A saved strategy, one just converted, or a Python script as it
  is, run on past prices of a share or an index by the engine
  (`/api/v1/strategy-tests`, asked every half second until it ends). With
  TradingView's exported list of trades, the result starts with whether they
  match, the likely reason, and every trade that differs, side by side. The
  trades have no charges and no slippage, so the page never adds them up to
  a profit. A script needs a one-time download, which is asked for first.
- **Option strategies.** Fourteen strategies of several options, grouped by
  what the price should do, and the wheel on a share, tried minute by minute on
  the past prices of options that have expired
  (`POST /api/v1/strategy-tests/options` and `.../wheel`,
  `desk/src/option_tester.rs`). Upstox keeps these for about six months, for
  accounts with its Plus plan. The result says how often trading with no edge
  would do as well, that six months may hold none of the days on which sold
  options lose most, and what it leaves out. It has been tried with a stand-in
  for Upstox, not with a real account.
- **Running.** **Start** beside a saved strategy asks what it trades (a share,
  an index future, or a contract a chart or ticket shows) and with how much
  Practice money, then sends one `POST /api/v1/strategy-runs`
  (`desk/src/strategy_runner.rs`, `core/src/strategy_run.rs`). The section
  lists those at work and those that ended, read every second while it shows.
  **Show** opens one: what it holds, its profit, everything it did, and why an
  order was refused. **Stop** leaves its position open in Practice, and
  **Stop and close position** closes it first. A start or stop is sent once;
  when the answer is lost, the page says so and the list tells what happened.
- **What a running strategy can't do.** It trades the Practice account only:
  the engine has no way from it to a Live account. Its stops and targets work
  only while FlintTrade is open, none starts again after a restart, and what
  it held then stays in Practice without a stop. The form says all this
  before the start.
- **Overnight.** Turns on the engine's overnight run (`/api/v1/overnight`):
  which saved strategies and shares it tests, whose charges count, the money
  and the start time. The page says what the run does now, can stop it, and
  shows its reports. A version that passed is said not to be in use, and the
  page only opens the strategy. A test that could not be done is told apart
  from one that did not pass.
- **Without the engine.** Signed out, a script can still be read, but not
  saved. The window says so and offers **Open System**. When this engine has
  no routes for saved strategies, it says that too.

## Unsloth Studio

A window of its own, opened from the Tools menu, the profile menu or
Ctrl+Shift+U (Cmd+Shift+U on a Mac); Escape closes it. It has seven tabs:
**Connection**, **Assistant**, **Models**, **Train**, **Decision model**,
**Documents** and **Media**.

Install and run Unsloth Studio with Unsloth Studio's own installer, and make an API
key in Unsloth Studio's own settings. Then, in the **Connection** tab:

1. Type Unsloth Studio's address. It starts as `http://127.0.0.1:8888`, Unsloth Studio's own
   default on this computer, or the address saved last time.
2. Paste the API key. The box is masked and emptied when you press Connect.
3. Press **Connect**. The desk checks the address, asks the server whether
   it is Unsloth Studio, and then checks the key on `GET /api/system`, which
   needs a key with full access (never on `/api/health`, which takes a wrong
   key).

The status line says **Not connected**, **Connecting**, **Connected**,
**Address refused** with why, **Key refused** with why (an inference-only key
or the example's placeholder included) or **Unsloth Studio not reachable**.
While connected the tab shows Unsloth Studio's release against the one the
desk was written for (v0.1.940-beta, 2026.12.14), its health, the computer
(cores, memory, disk), each graphics card (memory in use, how busy, how
warm), and three of Unsloth Studio's own settings that bear on the decision
model: how many models it keeps and its share of graphics memory, whether it
unloads idle models or loads the model a request names (a warning: either
can drop the decision model), and whether it puts today's date into chat
prompts. The desk only reads these; change them in Unsloth Studio's own
Settings. **Read again** reads them anew. **Disconnect** drops the key from
memory. **Open Unsloth Studio in browser** opens Unsloth Studio's own interface
while connected.

Plain `http` is taken only for this computer and private networks
(`127.0.0.0/8`, `::1`, `localhost`, `10/8`, `172.16/12`, `192.168/16`,
`fc00::/7` and Tailscale's `100.64.0.0/10`); `https` is taken for any host.
For Unsloth Studio on another machine, start it there with its own `--host` on a
private network such as Tailscale. The key is held in memory only: never
written to disk or to a log. It moves to FlintTrade's vault once the desk
opens the vault; until then, paste it again after each start. The address is
saved with the desk's settings. The desk does not install, start, stop or
watch Unsloth Studio, and this window places no order. [Desk Unsloth Studio](../../docs/desk-studio.md) has the details.

The **Train** tab fine-tunes a model in Unsloth Studio from a dataset file
on this computer or one Unsloth Studio already holds (**Use**). Its last
runs can be **Resumed** where Unsloth Studio allows it, **Exported** as a
Q4_K_M GGUF file in Unsloth Studio's exports folder, or **Deleted** from
Unsloth Studio's list with their files kept. Start, Resume and Export
unload or load models in Unsloth Studio, so they work only outside market
hours. [Desk Unsloth Studio](../../docs/desk-studio.md#train) has the
details.

The **Models** tab shows a Hugging Face GGUF model's quantisations in
Unsloth Studio, each with its size and whether it fits your graphics card's
free memory, with **Download** (and its progress), **Cancel** and **Load**
for the Assistant. **Update llama.cpp** unloads the chat model, so it works
only outside market hours and with no training run.
[Desk Unsloth Studio](../../docs/desk-studio.md#models) has the details.

The **Decision model** tab lists the models Unsloth Studio's Decision API can
serve, your own fine-tunes included, with size, fit on an 8 GB graphics card,
where each runs and whether training or chat holds the graphics card now,
and its licence; non-commercial models are never chosen for you. **Use this
model** changes the model in Unsloth Studio, outside market hours only; a
changed model needs the Live qualification again. While Unsloth Studio is
connected and a model is chosen, the desk also connects the engine to it, so
the model can check AI's orders: it has Unsloth Studio make a second key that
can only ask models, gives that to the engine and never your own. **For AI's
orders** says whether the model answers, and a notice says when it stops.
[Desk Unsloth Studio](../../docs/desk-studio.md#decision-model) has the rules.

The **Documents** tab lists Unsloth Studio's knowledge bases with how many
documents each holds and how many are indexed. **Search this** chooses one,
and **Search** shows the best passages for your words with their file, page
and score. It also shows Unsloth Studio's latest data recipe run. Adding
documents and building recipes stay in Unsloth Studio's own screens.
[Desk Unsloth Studio](../../docs/desk-studio.md#documents) has the details.

The **Media** tab turns a recorded journal note into text. It lists the
speech models Unsloth Studio has downloaded; **Load on processor** loads one
on the processor, so the graphics card stays with the decision model. Type a
recording's path in **Recording** and press **Transcribe** to see its text,
which you copy into the journal; Studio saves nothing. The tab also says
which image, video and speech models Studio holds. Making pictures, video and
other audio stays in Unsloth Studio's own screens.
[Desk Unsloth Studio](../../docs/desk-studio.md#media) has the details.

## Practice

The desk opens with no mode. The Mode chip in the top bar opens a menu:
**Practice** and **Live (locked)**, which cannot be chosen. Practice is the
engine's Practice sandbox: the desk reads the Practice account the React
terminal shows, and sends its orders there, where they are simulated at
live prices. Nothing reaches a broker.

- **The mode changes only from the screen.** The desk's mode changes only
  when a person picks **Practice** from the Mode chip's menu: `choose`
  takes a `ScreenPick`, which only that click makes (a test checks that no
  other file makes one). No widget, hotkey, the Assistant or anything
  automated can change it. On the engine's side the mode is the signed `mode` claim on each
  session; it changes only through `POST /v1/auth/mode` (back to Practice)
  and `POST /v1/auth/live` (into Live, with the PIN and the authenticator),
  and both refuse the REST API key and in-process automation (Practice
  agents, execution bindings, protection principals) with
  `403 mode_switch_screen_only` before they read anything, so a refused call
  changes nothing.
- **When Practice can be chosen.** Only while the desk is signed in to the
  engine (Settings > System), the engine has said, in the last 30 seconds,
  that the session's signed claim is Practice and Live is locked on it, and
  at least one broker account is connected. The desk asks with
  `GET /api/v1/operator/status` and `GET /api/v1/accounts/status` (whose
  summary counts the connected accounts) every 5 seconds while signed in.
  When the menu cannot offer Practice, it says why: signed out, not read yet,
  not confirmed in the last 30 seconds, the engine could not say, the
  session is Live, or "Connect a broker in Brokers to open Practice." An old
  engine's example mode reads as one the engine could not say. The desk's
  sign-in always gets a Practice session; it never asks for Live.
- **The step to Live, built and shut.** While `LIVE_OPEN` in `apps/desk/core`
  is false the menu shows Live locked and nothing asks for it. Once open, the
  menu's Live item opens the Go Live window. The first time, and after its
  words change, it shows the risk notice and asks about the broker's
  undertaking; the PIN then accepts it. Next come the account Live orders go
  to, picked by the person when more than one is signed in, and the PIN, with
  a line on whether that broker was tried with real money, one on this
  computer's internet address and one on its clock when it is wrong. An
  account with no authenticator sets one up there first (the password, a key
  to type into the app, backup codes to write down, a first code). The engine
  ends the Practice session and gives a Live one, and the desk is in Live only
  once a fresh reading says so. If the answer is lost the desk signs out, and
  the next sign-in is Practice. Picking Practice in the menu goes back.
- **What Live will do, built and shut with it.** Positions and Orders show
  the picked account's own, read from the broker and never another account's.
  The Order ticket and the Scalper send Live orders through the same
  `order_gate`, which takes one only for that account and only while the
  engine says the session is Live. Every Live order is a LIMIT: the typed
  one, the live price when none is typed, or, from the Scalper, just past the
  best price (1% for an option, 0.5% for a share or a future). It names the
  broker and the account and says `X-FlintTrade-Mode: live`. "Your broker has
  the order" means only that; Orders says when it fills. An order with no
  clear answer waits in Live orders to check. A basket goes too. Once
  the engine has the kill switch it alone decides what is a way out, as the
  desk can't tell in Live.
- **Closing one position.** Each open position in Positions has a Close
  button, in Practice and Live. It sends the other side of all of it, in its
  own product, through the same gate, marked `exit_only`: the engine cuts it
  to what is open and refuses it when nothing is, so no halt holds it and a
  second press never opens the other side. There is no button for a contract
  the engine does not list. An option of a later expiry gets its button once
  that expiry's contracts have been read, which the open position asks for.
- **Stops at your broker**, in Tools, are stops and targets the broker keeps
  for days and watches while FlintTrade is closed. The window lists every
  position in Live with the stop it has (at the broker, for the day, or
  none), the stops waiting at the broker, and those with no clear answer.
  **Add a stop** takes a stop, a target or both, as far as the broker can,
  and nothing is sent before a second press; so it is with Cancel. The
  Stop column in Positions says the same in short and opens the window. A
  reading older than the last press or failed says so and is never shown as
  "no stop". Nobody makes these stops smaller while FlintTrade is closed, and
  the window says so. An engine without these routes shows none of this.
  Under an account at Dhan is also the broker's own daily loss exit, which
  closes every position at a loss even while this computer is off: whether it
  is on, at what loss, or why not, with a switch that asks once more
  (`POST /api/v1/orders/loss-exit`). One set in the broker's own app is shown
  and left alone.
- **Charges.** The ticket and the basket show what the order should cost in
  brokerage, taxes and exchange charges, and the ticket the price at which it
  breaks even once it is closed (`POST /api/v1/charges/estimate`, asked at most
  once a second). While an answer is on its way the last one stays, with the
  break-even moved by as much as the price has moved. What the engine does not
  know is said, never counted as zero.
- **Your own brokerage.** Settings, Brokers, Brokerage lists what the broker
  charges for each kind of order, where that figure comes from and when it was
  read, and keeps your own rate for one account. It only changes the estimates.
- **Approving the sale of shares.** Settings, Brokers, Approve selling reads
  which shares held the depository lets the broker sell today, opens the page
  the approval is given on in your own browser, and can have the depository
  send your TPIN. The TPIN is typed on that page and never in FlintTrade, and
  approving sells nothing. Where a broker has no such page it says to approve
  in the broker's own app, and with a DDPI or a power of attorney it says that
  nothing is needed. A sale refused for want of it points here.
- **What changed while FlintTrade was closed.** After a start or a sign-in the
  engine compares what each account holds with what it last saw
  (`GET /api/v1/native/accounts/changes`). The desk says once what differs and
  since when, and lists it in Settings, Brokers. It doesn't say who did it,
  because it can't tell.
- **Cancelling.** Each open order has a Cancel button, in Practice and Live.
  It is asked for once (`POST /api/v1/orders/cancel`), however often it is
  pressed, and no kill switch holds it back. In Live the order can still fill
  until the broker confirms.
- **The Practice frame.** While the desk is in Practice, every window (the
  desk, Settings, the Journal, Automation, Evaluation and Unsloth Studio) is
  framed in the Practice violet, with a band across its top that says
  "Practice. Orders are simulated in the engine's Practice account at live
  prices. Nothing reaches a broker.", and the top bar takes a wash of the
  same colour. The colour (`#8f7dff` with a `#34297f` band in the dark
  themes, `#3f37c9` in Light) is used for nothing else: tests check it
  stands apart from rises, falls, the accent, warnings and the link colours
  in every theme. With no mode in effect a window keeps the theme's look,
  and so would Live.
- **Leaving Practice by itself.** If the session ends, the engine stops, a
  read fails, the reading goes stale, the broker disconnects or the claim is
  anything but Practice with Live locked, the desk goes back to no mode and
  says why in a safety notice that stays until it is closed.
- **What it reads.** Every 5 seconds while in Practice, and only after the
  mode has been read as Practice again: `GET /v1/sandbox/funds`,
  `/v1/sandbox/positions` and `/v1/sandbox/orders`. Each is sent once and
  never retried. A 403 shows as not allowed and a 503 as the Practice
  account not open. The account is read again as soon as an order is
  answered.
- **Positions** lists the open Practice positions (symbol, exchange,
  product, net quantity, average price, realised and open P&L, and whether a
  position was restored from a backup or has expired). **Orders** lists
  today's Practice orders (time in IST, symbol, side, quantity, type, price,
  fill price and status). **Safety** adds a Practice card: available
  capital, used margin, realised P&L, open P&L, the Practice MTM and the
  engine's own kill switch as the engine reports it.
- **Sending a Practice order.** The engine has one place route,
  `POST /api/v1/orders/place`, for Practice and Live alike; it decides by the
  session's signed mode claim. The desk sends its orders there and
  nowhere else. Every order, from a Scalper button, a hotkey, the order ticket
  or **Place basket**, goes through `order_gate`, which checks, in order: the
  desk is in Practice (no mode, and Live, send nothing); the engine's word on
  the session, read at the moment of the order (signed out, not read, stale,
  an unreadable or unknown mode, no broker or not Practice is a safety notice
  that stays, and nothing is sent); the desk's kill switch and MTM breaker;
  lots from 1 to 5, or 1 to 50,000 for a share; and that the engine named the contract and its lot and
  streamed its price in the last 30 seconds. What passes is sent:
  - the contract by FlintTrade's own symbol (`NIFTY29DEC26FUT`,
    `NIFTY22DEC2626000CE`, `ITC`) on its own exchange (NFO, BFO, NSE or
    BSE), the lot the broker lists for it (from the engine's price
    instruments), and the lots times the lot as the quantity; a share's
    quantity is the number of shares. The product is `MIS`, or `CNC` for a
    share the user takes delivery of;
  - a price on the contract's own price step, which the broker's contract
    file gives (NIFTY futures move in ₹0.10, many options in ₹0.05). When
    the step is not known a typed price goes as it was typed, and an entry
    at MARKET that needs a limit worked out is refused and says why. An
    order that only closes a position is never held back for it;
  - the user's note, when they wrote one, as `note` (at most 4,000
    characters). The Python engine, which answers these orders unless the
    Rust order routes are switched on, still holds an order with no note to
    1 unit and every order to 100 units, so there an entry goes through at
    one NIFTY lot (65 units), with a note, and no more. The Rust routes
    never stop the user's own order over its note: the desk shows the
    decision model's warning with the answer;
  - a future or a share at market with its last live price marked as the live
    price (`price_basis: ltp`), which the Practice account fills at; an
    option as a limit at its last live price, since FlintTrade never sends
    a plain market order on an option, which rests in the Practice account
    until a price reaches it, unless the live price has already met it when
    it arrives; an option at MARKET on the ticket as a limit
    just past the best price (1%, at least two ticks, past the best ask for a
    buy and the best bid for a sale, or past the last price when neither is
    streamed), which fills at once unless the price runs away;
  - prices as exact decimal text, with `X-FlintTrade-Mode: practice`, which
    the engine checks against the signed claim: a session that is not
    Practice is refused before anything is placed. The body never names a
    mode, an account or a broker.

  A toast says it was sent, and the engine's answer follows: filled,
  resting at its limit, refused in the engine's own words (no capital, no
  position to sell, the order rules, the rate limit, the overtrading guard)
  or, when the desk cannot tell, "No clear answer from the engine. Check Practice orders
  before trying again." Nothing is ever sent twice. The Orders widget's
  journal keeps every order with what became of it.
- **What the engine does by itself.** Its overtrading guard refuses a new
  Practice entry within 60 seconds of the last one in the same symbol, after
  10 entries in a symbol in one IST day, or for five minutes after three
  losing trades in a row; an exit is never stopped by it. Once the Practice
  square-off time passes on a trading day (15:20 IST for shares, 15:25 for
  futures and options and 23:25 for MCX, unless changed), it closes open MIS positions at their live price, so the desk's
  MIS orders are not carried overnight. A position with no fresh price stays
  open and is tried again.
- **Kill switch and breaker.** The kill switch is in the top bar, in the
  Safety widget and on Ctrl+Shift+K (Cmd+Shift+K on a Mac), which only stops
  new orders. An engine on the Rust order routes shares one switch with the
  desk, for Practice and Live, with two buttons: **Stop new orders**, and
  **Stop and close everything** (which the widget asks for twice, and which
  closes the Practice account only). It is
  turned off in Settings, Risk and safety, with the PIN, and that engine also
  watches the day's loss in place of the breaker. On the older routes the
  switch is this desk's own. Orders that only close a Practice position go through
  while either is on. The MTM breaker watches the Practice account's realised and open
  P&L (the Practice MTM) each time the account is read and before every
  order, and trips at a ₹25,000 day loss. Before the account has been read
  there is no Practice MTM, so the breaker does not trip on nothing. Hotkeys
  stay off by default.
- **Prices.** With a broker account connected, the chart, the Scalper, the
  order ticket, the watchlists, the heatmap, the option chain, open interest
  and the depth widget show live prices, and the basket prices and places
  its legs at them (see
  [Live prices](#live-prices)). The other price widgets
  still show "No market data yet.": they do not read the live
  prices yet.

### Running a Practice day

1. Start the engine in Practice: run it as usual, with its Practice sandbox
   and tick capture on, and connect a broker account in the React Brokers
   page.
2. On the desk, open Settings > System and sign in to the engine with the
   account password (and the authenticator code when one is set up).
3. Wait a few seconds for the mode and the brokers to be read, then choose
   **Practice** from the Mode chip. If it is greyed out, the line under it
   says why. The window takes the Practice frame.
4. Trade from the Scalper (Buy and Sell on the call and the put, or the
   hotkeys once they are on) or the Order ticket. Positions, Orders and Safety
   show the Practice account within 5 seconds, and at once after each answer.
5. Sign out to leave Practice; the desk also leaves it by itself when the
   session ends at 08:00 IST or the broker disconnects.

## Live prices

In Practice, with a broker account connected in Brokers, the chart, the
Scalper, the order ticket, the watchlists, the heatmap, the option chain,
open interest and the depth widget show live prices. The
engine runs the broker's market feed itself and streams FlintTrade's own price
model to the desk; the desk never opens
a connection to a broker, never holds its access token, and reads the same
model whichever broker the engine's feed comes from. Any broker in
`PRICE_BROKERS` (`core/src/live/mod.rs`) will do. With only Delta Exchange
connected, which has no Indian prices, a notice says so.

- **How often it is drawn.** Prices that arrive together are drawn together, at
  most once a frame. None is skipped: each one still reaches the candles.
- **What is read.** The NIFTY 50 index, the nearest NIFTY future (the
  desk's future), the spot and nearest future of any other index or share
  whose options the desk shows and, on the nearest option expiry, the calls
  and puts the
  watchlists, the link colours, the charts (a chart on no colour included),
  the option chains, the open interest widgets and the depth widgets show.
  Most are read at the stream's `last` detail: the last price, its time and
  quantity, and the previous close. The strikes an option chain or an open
  interest widget shows are read at `greeks` (also volume, open interest,
  IV, the Greeks and the best bid and ask),
  and what a depth widget shows at `depth` (five levels a side); see
  [Option chain and depth](#option-chain-and-depth). The chart's at-the-money call and put
  are at the strike nearest the future's last price, the higher one half
  way: on the 50-point grid for NIFTY, the listed strikes for the others. A chart whose instrument has no price yet draws no candles and says
  "No live price for this symbol". When the next day's instruments name a
  new future or a new expiry, the old contract's prices and candles are
  dropped, even where the desk's name for it stays the same.
- **How.** The desk finds an account with a session in the engine's broker
  accounts (`GET /api/v1/native/accounts`): the primary one, or else the
  first by the order of `PRICE_BROKERS`. It opens the stream there
  and reads NIFTY's instruments once a day by FlintTrade's ids
  (`GET /api/v1/prices/instruments?account=upstox%2F<account>&underlying=NIFTY`:
  `NSE_INDEX:Nifty 50`, the future as `NFO:<token>`, each strike's call and
  put). When a widget shows another index or a share, its contracts are read
  the same way, `&underlying=BANKNIFTY`, once a day; one the engine cannot
  read (it answers for NIFTY only for now) is asked for again after a
  minute, and the other prices keep running. The desk then opens one price
  stream,
  `GET /api/v1/prices/stream?account=upstox%2F<account>&instruments=<ids>&detail=last&greeks=<ids>&depth=<ids>`
  (every instrument at `last`, the chains' strikes raised to `greeks` and
  the depth widgets' instruments to `depth`; an empty list is left out),
  server-sent events of quotes, the market status and the feed's status.
  The stream goes over the same loopback link as every other engine read
  (`core/src/engine/stream.rs`), with the same session, on a thread of its
  own (`core/src/live/`, run by the desk's `desk/src/live/mod.rs`). Its body is read as it arrives (chunked or to the
  close) and split into events by `flinttrade-view`'s `SseReader`; the
  engine sends a keep-alive comment every 15 seconds, and a stream quiet
  for 45 seconds counts as dropped. When the desk shows other options, or
  wants one at another detail, the stream is opened again for them at once.
  The stream takes at most 500 instruments: the index and the future come
  first, then every chart's instrument, then the depth widgets', then the
  option chains' strikes, then the watchlists and link colours, so a long
  option watchlist never leaves a chart or a chain without its prices. 500
  is below the fewest keys one Upstox connection holds in any mode beside
  others (1500 in `full`), so the desk's stream alone never breaks Upstox's
  per-mode limits; the engine refuses a stream that would with other
  streams on the account, and the desk tries again after a wait.
- **Past candles.** The charts and the Scalper open with the last fortnight's
  one-minute candles and two years of daily ones, read from the engine
  (`GET /api/v1/prices/history`), one read at a time, the charts' minutes
  first. The streamed trades carry on from them. The minute that was under
  way, and any missed while the stream was away, are read again; a finished
  minute from the engine takes the place of the desk's own. A read that fails
  is tried again after 20 seconds, then longer each time, five times in all.
  The **1D** length shows the daily candles, today's made from its minutes.
- **Money stays exact.** Prices arrive as exact decimal text, times in IST.
  Last prices and previous closes stay `Decimal`, and one-minute candles
  come from `flinttrade-feed`'s `CandleBuilder` inside the NSE session.
  Each instrument's minute follows its own trade times; the desk's clock
  closes a quiet minute only five seconds after it ends, and a trade of a
  minute that arrives later still joins that minute's candle. A candle's
  open and close are its earliest and latest trades by trade time, not
  by when they arrived, so a late trade from earlier in the minute never
  changes its close. Prices
  become floating point only where the chart draws them. The `last` detail carries no volume, so the candles of
  instruments read only at `last` have none.
- **The top bar.** "Prices live" while prices arrive, "Prices stale" after
  30 seconds without one in the session (or while the engine reconnects to
  the broker), "Last prices" once the market has closed, and "No prices" when
  nothing runs.
- **What the engine says.** The stream's status events decide what the
  desk does. `sign_in_needed` (the broker refused the account's sign-in, as most
  do once its session ends early every morning) closes the stream and a
  notice says "Your broker sign-in has ended. Sign in again in Brokers to
  get live prices." The desk then only reads the broker
  accounts once a minute, opening nothing, and opens the stream again on
  its own once the account has a new session (its end time changes); an
  account the engine reports signed out, or whose session's end has
  passed, does the same. In case a new sign-in leaves the account's details
  as they were, it also opens the stream again quietly every ten minutes:
  the engine answers `sign_in_needed` at once while the broker's token is still
  the refused one, and the notice is not repeated. The token stays in the
  engine. `market_closed` keeps the last prices,
  closes the stream and waits for the next open the engine gave (looking
  again at most every half hour); no stream is held open overnight.
  `session_ended` (the desk's own engine session has ended) stops the
  prices. `unavailable` closes the stream and opens it again after a wait.
- **Reconnects.** A stream that drops, or that the engine could not open,
  is opened again after a wait that doubles from one second to a minute.
  The wait goes back to one second only after a stream has stayed open for
  30 seconds, so a stream that connects and drops at once keeps doubling
  it.
  While the engine is reconnecting to the broker the stream stays open and the
  top bar says the prices are stale.
- **Stopping.** Leaving Practice, signing out of the engine or locking the
  desk closes the stream and clears the live prices.

The desk depends on `flinttrade-feed` with its default features off, for
the price model and the candles only: the Upstox SDK (with tokio, reqwest
and aws-lc) is behind that crate's `upstox` feature, which only the engine
host turns on.

Nothing here places, changes or cancels an order. The Scalper and the order
gate read the live prices for Practice orders (see [Practice](#practice)).

### Option chain and depth

- **Whose options.** NIFTY, BANKNIFTY, FINNIFTY, MIDCPNIFTY, NIFTYNXT50,
  SENSEX and BANKEX have a button each in the option chain and in open
  interest. A share's options show when the widget is linked to a colour
  that follows the share: choose it in a watchlist of that colour. Strikes
  may carry paise (`262.50`), and each index or share has its own strikes
  and lot. One with no contracts now says "No options to show." On any but
  NIFTY, **B** and **S** add to the basket and a press on the price itself
  shows that option on the chart and the depth of the chain's colour. The Model signal figure is NIFTY's too.
- **Option chain.** Any expiry the engine lists, the nearest first: a later
  one's contracts are asked for when it is chosen (`&expiry=2026-12-29`), so
  only the expiries in use are streamed. It shows the strikes either side of
  the one nearest the future (or the index before the future has traded), as
  many as the widget's strikes-each-side setting. Each side shows the last price and its change
  on the day, the best bid and ask, volume in units, open interest in lots
  of the contract (Upstox counts it in units; the lot is the one the engine
  gives), and the IV and Greeks as the broker sends them, per unit (theta per
  day, vega per IV point). Where it sends none the engine works them out from
  the last prices. Prices stay exact
  `Decimal` as sent; IV and the Greeks are floats, as the price model has
  them. The synthetic future is the core's put-call parity on the live last
  prices (read with no rate: the desk has no rate source for live prices
  yet, and over the days to a weekly expiry the rate moves it by paise),
  and the money, intrinsic and time values are read on it. OI change shows
  a dash: the feed sends no open interest at the open to count from (the
  open interest widget counts its change from the desk's own first figure
  of the day; see [Open interest](#open-interest)). The
  smile and the Greeks heatmap read the same figures. A strike not priced
  yet shows dashes and "No IV".
- **Which strikes are streamed.** Each chain, and each open interest
  widget, tells the live prices the calls and puts it shows, two strikes
  wider either side, and only those are streamed at `greeks`; both take the
  chains' place in the order the stream fills its 500. While every strike shown stays among them (the
  future moves less than two strikes) nothing changes; past that, or when
  the strikes-each-side setting changes, the chain names the new window and
  the stream is opened again. A chain that closes stops asking.
- **Depth.** The five levels a side Upstox sends in full mode for the
  instrument the widget shows (on its link colour, or its own pick), prices
  exact as sent, with the spread. Upstox's levels carry no count of orders
  and the stream no whole-book totals, so those read "Not available" and
  the bar under the book splits the five levels shown. The day's open, high
  and low come from the live one-minute candles, the previous close and the
  change from the quote. A depth widget that closes stops asking.
- **Empty and closed.** With no prices (not in Practice, no broker account,
  the contracts not read yet) both keep their "No market data yet." empty state. Once the market closes they keep the last values,
  as the chart does. Leaving Practice clears them.

### Open interest

- **What it reads.** The same live figures as the option chain: the
  nearest expiry's strikes either side of the one nearest the future (or
  the index before the future has traded), as many as the widget's
  strikes-each-side setting, at `greeks`, which carries open interest and
  volume. Open interest and volume are in lots of the contract, as the chain
  shows them. A strike counts once both its call and its put have open
  interest. PCR, max pain, GEX, the gamma flip and gamma density are the
  core's, over those strikes (the test market's cover its whole chain), with
  the IVs and gammas worked out by the core's Black-76 on the synthetic
  future from put-call parity on the live last prices. The figures are
  worked out again at most once a second.
- **Change since the open.** Upstox's feed sends open interest now, not at
  the open. So the desk notes each contract's open interest from the first
  quote of the IST trading day that carries it (the snapshot when the
  stream opens, or the first live quote after), by the contract's
  FlintTrade id, and counts the change from it. Until a contract has one,
  its change shows "—"; the totals add up the strikes that have one. When
  the desk first saw the figures after the market opened, a note says so:
  "OI change counts from 11:00, when the desk first saw these figures, not
  from the open." (or "as late as" the latest time, when strikes were first
  seen at different times). A new day's first figure starts every count
  again, and a rolled expiry's new contracts start their own. The figures
  are kept in memory only, for as long as the desk runs: a lock, a pause of
  the prices or leaving Practice keeps them, a desk started again begins a
  new count, and nothing is written to disk.
- **The tracker.** On live prices it shows the row for now only; the
  15-minute rows are the test market's.
- **Closed and empty.** Once the market closes, the widget keeps the last
  figures. With no prices, or before any strike has open interest, it shows
  "No market data yet."

## Typefaces

The desk embeds its font files in its binary (about 1.3 MB) and registers
them with GPUI before the first window opens, so it looks the same on every
computer whether or not the fonts are installed:

- **Barlow** (Regular, Medium, SemiBold, Bold) for interface text and, by
  default, for numbers: the option chain's cells, the Scalper's figures, the
  chart's axes and price tags, and the clock. Its digits are drawn at one
  width, so columns of prices line up.
- **Geist Mono** (Regular, Medium, Bold) for numbers when Settings >
  Appearance says so.
- **IBM Plex Sans** (Regular) only where a Linux computer has none of the
  usual fonts. GPUI needs one to fall back on, and ends the program without.

Settings > Appearance can switch either one to the system's own font. The
choice is the theme's font family and monospace family; the panels read the
numbers family through `flinttrade_ui::widgets::numbers_family`. If the
fonts cannot be registered the log says so and the desk uses the system's
fonts.

The files are TrueType, from the upstream font projects, in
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

- **Closing the main window** hides the desk to the tray: the engine link
  and the lock keep running, and **Show desk** opens the
  window again with the saved layout. With **Ask to quit** in Settings >
  Window, closing asks the quit question instead.
- **Quit** (tray menu, Tools menu or Ctrl+Q / Cmd+Q) always asks "Quit the
  desk?" first, and says the layout and settings are kept. The desk holds
  no position of its own; Practice positions stay in the engine. In Live it
  also names each position with no stop at the broker, or says it could not
  read them.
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
of the space. The desk keeps up to five layouts, shown as tabs in the top
bar; the first start opens **Scalper Zone**. **+** adds an empty layout, which shows the layout picker: five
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

The menu on the shown layout's tab has **Use a ready-made layout**, which
replaces it with a template, and **Remove layout**, which removes it (removing the
only one leaves an empty layout and the picker). Switching layouts plays the tab sound.

The **Widgets** menu adds a widget to the layout shown, in six groups:

- **Trading:** Chart, Option chain, Scalper, Open interest, Straddle, Depth,
  Order flow, Order ticket, Order ladder, Order in parts
- **Tracking:** Positions, Portfolio, Orders, Watchlists, News, Company,
  Morning brief, Scanner, Heatmap, Commodities, Currency, Arbitrage, Crypto,
  Dates, Overnight risk, Price alerts
- **Studies:** Seasonality, Volatility, Pairs, Sector rotation, Past prices
- **Utilities:** Assistant, Pomodoro, Calculator, Video
- **Control:** Safety, Group stop, Automation, Agent
- **Tools:** Basket, Payoff, Strategy builder, Covered calls, Rebalance,
  P&L dashboard

Every widget is built. A layout saved with a placeholder for a widget that
was not built then (the calculator, open interest, positions and the like,
from the templates) opens the widget itself; a placeholder whose widget
this desk does not know keeps its place and its link colour.

### Past prices

Charts of what the live charts do not have. It opens on two lists: **Coins**,
Delta Exchange's perpetual futures in US dollars, which need no account, and
**Expired contracts**, the futures and options of an index or a share by the
day they expired on, which Upstox gives to accounts on its Plus plan. Press
one for its chart, with the Chart widget's lengths, styles, studies and
drawings; the menu at its left goes back to the lists and to the last six
looked at. A coin's chart is read again each minute while it is on show; its
hours are counted from midnight UTC, as it never closes. Nothing in it is a
live price and nothing places an order. It is not linked. It reads
`GET /api/v1/prices/history` and `prices/expired`.

### Link colours

Each widget's tab menu picks one of five link colours
or Not linked, shown as a dot on its title. Widgets with the same colour
follow the same instrument: choose the call in one chart and every other
chart of that colour shows the call too. The crosshair goes along: with the
pointer on a candle of one chart, the others of that colour mark the same
moment and price, whatever length their candles are, and read that candle's
figures. A new widget takes the default
link colour from Settings > Appearance. Pomodoro, the calculator and video
have no instrument and no link, and neither do safety and automation, which
cover the whole account, nor the basket, the payoff and the P&L dashboard,
which work on the one basket and the whole account. The Assistant keeps its link colour like every widget, though nothing it says follows an instrument yet. Depth follows its colour's instrument as the
chart does, and its FUT, ATM CE and ATM PE buttons set it for the colour.
The option chain, open interest, the straddle and the strategy builder show
the options of whatever their colour follows (a share, or the index a future
or an option is on), and choosing an index in one sets it for the colour.

## Options widgets

These widgets need prices from a connected broker, and read the live prices
in Practice (see [Open interest](#open-interest) for what changes there); with
none they show "No market data yet." What follows is what they
show once prices arrive; the tests check every figure on the test market. Every figure is worked out by `flinttrade-core`; the
widgets only draw. Every word is from `flinttrade-view`'s word list and
every number through its en-IN formatter. Each keeps its view and settings
in the saved layout.

- **Open interest.** Views: **OI by strike** (puts green, calls red),
  **OI change** since the open, **GEX** by strike (calls positive, puts
  negative, in rupees per 1% move) with the **gamma flip**, **Gamma density**
  and the **OI tracker** (the change by strike every 15 minutes, newest
  first). The index's buttons come first, then the views. **−** and **+** set the strikes either side of the money (2 to
  20, default 8). Above the plot: PCR of open interest with what it
  suggests, PCR of volume, max pain, call and put open interest and their
  change, net GEX, the gamma flip, the peak-gamma strike and the one-day
  move. The figures come from the core's chain analytics
  (`chain::positioning::{pcr, oi_profile}`, `chain::gamma::gamma_density`,
  `oi::{max_pain, gamma_exposure, gamma_flip}`); Greeks and IVs from
  Black-76. When the open interest's unit is not known, GEX, the gamma flip
  and max pain show "Not available" with the reason, instead of a guess.
- **Straddle.** **ATM straddle** follows the at-the-money straddle;
  **Custom** takes any call strike and any put strike. Views: **Premium**
  through the session with the future and the synthetic future, **IV over
  time**, **Basis** (the future and the synthetic future less spot, with
  parity less future) and **IV smile** now. Spot is the future less its
  carry at the market rate to expiry (the core's `forward::from_carry`, read
  backwards). On live prices the day's candles are read from the open for
  the five strikes either side of the money and the custom ones, so the
  lines start at the open; until they are read, or for a strike further
  out, they start later and the widget says from when. **Short** or
  **Long** and **Lots** set the day P&L of that
  holding. Nothing is placed.
- **Depth.** Five levels a side (orders, quantity and price), each quantity
  drawn as a bar, the total bid and ask quantity with each side's share,
  the spread, and the day's open, high, low and previous close. With live
  prices it reads Upstox's five levels, which carry no order counts or
  whole-book totals; see [Option chain and depth](#option-chain-and-depth).

## Option chain and tools

These need prices too, read the live ones in Practice (see
[Option chain and depth](#option-chain-and-depth)) and show the same empty
state with none. On the test market the chain, the
basket, the payoff and the strategy builder share one rate (standing in for
the 91-day Treasury bill); the live chain reads parity with none. All share
one rule for units: the chain shows the Greeks per unit, and the payoff and
the strategy builder per position (lots × lot size), each labelled.

- **Option chain.** Views: **Prices** (the call, the strike and the put, with
  a bar of open interest behind each price, the underlying's own price in its
  place among the strikes, and **B** and **S** on a price to add a leg to the
  basket), **Table** (calls on the left, mirrored, puts on
  the right: LTP, change %, best bid and ask, IV, the four Greeks when
  **Greeks** is on, time value, intrinsic value, volume, OI and its change),
  **IV smile** and **Greeks heatmap**. On the test market, four expiries,
  each priced by Black-76 on its own synthetic future from put-call parity,
  with IVs from the core's solver; on the live prices, every listed
  expiry with the engine's IV and Greeks. A strike with no IV says **No IV**,
  never a made-up figure. Clicking a NIFTY price adds a
  leg to the basket. The whole widget (its controls, its figures and its
  views) is an NSH screen (`flinttrade-screens`' `tracking::chain`),
  drawn as the other widgets' are (see [The NSH shell](#the-nsh-shell)):
  the desk sends it the worded chain on every tick, and a press on a price
  or a control comes back to the desk, which adds the leg or changes the
  setting. The view, the Greeks toggle, the OI unit, the strikes and the
  expiry are saved with the layout.
- **Basket.** Each leg's side, CE, PE or FUT, strike, expiry and lots can be
  changed in place, with a multiplier for every leg and the net premium.
  A basket holds one index's or share's options: a leg on another is not
  added, and a notice says so. **−** and **+** move a strike along the listed
  strikes. **Place basket** first asks the order gate about every leg, and
  sends none when it would refuse one. Then the legs go, each at MARKET as
  the order ticket sends it: first those bought, and those sold only once
  every one bought has filled, so nothing is sold without its hedge. In Live
  the broker's orders are looked at every 2 seconds for that, for up to 30
  seconds, and nothing more is sent if the mode or the account for orders
  changes meanwhile. If one bought rests, is refused or gets no clear answer, the legs to sell are not
  sent and a notice says why. A leg not sent stays in the basket and is never
  sent by itself, even once the bought one fills: the notice stays above
  **Place basket**, and pressing that again sends what is left. While the legs
  are on their way, the basket holds still. It is kept in memory only, so
  closing the desk meanwhile drops the legs not sent; what was bought stays in
  the account. A leg may be on any listed expiry; one on an
  expiry that does not trade here, or over 5 lots, has the basket refused whole. Every leg's order carries the basket's
  **Note for the decision model**, which empties with the basket.
  With a broker account signed in, it shows the margin that broker would block
  for the legs together, and how much the hedge takes off where the broker says
  so. The broker is asked once the legs have stood still, and not for a widget
  that is hidden.
- **Payoff.** The basket's payoff at the first expiry and on a chosen day
  before it, the breakevens, the bounded maximum profit and loss, their ratio, the
  probability of profit and the net Greeks, from the core's
  `options::horizon`.
- **Strategy builder.** Ten strategies in four outlooks, on any index or
  share with options, built on the listed strikes around the money on the
  chosen expiry, with their payoff and Greeks before **Add to basket**. The
  strike gap goes no wider than the listed strikes allow, and a strategy
  they cannot make says so. It shows the margin the legs need, as the basket
  does.
- **P&L dashboard.** In Practice, the Practice account's P&L of the day by
  position. With no mode it says so.

## Tracking widgets

Every word is from `flinttrade-view`'s word list and every number, price,
quantity, percentage and time through its en-IN formatter. Each widget keeps
its link colour and its own settings in the saved layout.

- **Positions.** In Practice, the Practice account's positions (see
  [Practice](#practice)). With no mode it says "No mode in effect".
- **Orders.** Today's desk orders, newest first, from the gate's journal:
  time (IST), the mode, instrument, side, lots, the gate's reason and
  whether a button or a hotkey placed it. In Practice it also lists the
  Practice account's orders. It only reads. The journal keeps the newest
  5,000 refusals in memory.
- **Watchlists.** Tabs of watchlists (up to ten, each up to 50 symbols) and
  scan views (a saved scan's matches, evaluated with `flinttrade_core::scan`
  on the closed one-minute candles), saved in `desk-watchlists.json`. In
  Practice with a broker connected each row shows its live last price and its
  change from the previous close; a symbol with no live price (a share the
  engine does not know, or a strike Upstox does not list for the nearest
  expiry) shows dashes. Any share on NSE or BSE can join a list: **Find a
  share** looks up its code or company through the engine
  (`GET /api/v1/prices/shares`), which also gives the id its prices stream
  under. A new desk starts with NIFTY's future and five large NSE shares.
  Shares can be watched, charted and ordered in Practice. Scan views read
  only the test market's candles, so with live prices they list no matches yet. With no prices at
  all the widget shows the empty state; the saved lists are kept.
- **Company.** The share on its link colour, or the one its contract is
  written on: the company's results by quarter or year against a year
  earlier, what NSE told of it in the last month (dividends, splits, bonuses,
  board meetings, and apart from them what NSE changed or took back), how
  much of each day's trading was delivered, and how far it moves when results
  come: the next results day NSE named, what the call and the put at the money
  price in by the first expiry after it, and the moves on the last four
  quarters' results days. **Owners** has who owns the company by quarter:
  promoters, foreign funds, mutual funds, other Indian funds and the public.
  Over them stand its price band,
  its price step and any surveillance it is under. Results and owners come
  from Upstox and need an account signed in; the rest comes from NSE's daily files, whose
  first download can take most of a minute. A figure that was not given is
  said so and never shown as zero.
- **Morning brief.** What an AI model on the person's own computer makes of
  the day's planned events and the news on a watchlist's NSE shares, at most
  30 of them (`/api/v1/brief`). The engine gathers the events and news; the
  widget then shows every one, the full text on a press, and the address it
  goes to. Only a press on Send hands it to the connected Unsloth Studio,
  through the same single sender as a strategy's draft (`ask_model.rs`), and
  Stop ends it. No cloud AI is offered, as the news is Upstox's. The engine
  checks the answer and keeps it for the day: how risky the day looks, a
  summary, when the model would wait before a new trade and why, the saved
  strategies it would leave on, what it was written from (a headline opens
  its article) and what FlintTrade could not find out. Nothing acts on a
  brief, and the widget says so.
- **Scanner.** NSE's shares ranked by their live prices
  (`GET /api/v1/prices/scan`): the day's movers, gaps at the open, more
  volume than usual, turnover, and shares near the day's or the year's high
  or low. It can keep to shares with futures and options, to a price range
  and to a least turnover, and saves that with the layout. A click on a share
  shows it on the widget's link colour. The prices come from Upstox and need
  an account signed in; the engine reads them at most every 15 seconds, so
  the widget asks no more often, only while it is on screen, and every five
  minutes while the market is closed. It says how many shares were not ranked
  and why, a price at its day's limit, and what could not be read. This is
  not the watchlists' scan view, which looks for a candle pattern in a list.
- **Commodities.** MCX's futures FlintTrade knows the size of, with live
  prices, each as the nearest one that can still be held. A press on one says
  what a lot holds and is worth, what a move of ₹1 comes to, whether it ends
  in goods or in money, and the last day to hold each future; it also shows it
  on the widget's link colour, so the chart, the option chain and the order
  ticket follow. It says when MCX is open today, evening session included.
  Practice trades commodities; no commodity order goes to a broker yet.
- **Currency.** The same for NSE's dollar, euro, pound and yen futures, whose
  prices have four decimals. It says that they stop trading at 12:30 on their
  last day, that Practice closes a position at 12:15, and that the Reserve
  Bank of India allows them only to cover a real currency risk.
- **Arbitrage.** Each share with a future, and what buying the share and
  selling the future leaves once charges, taxes and the interest on the money
  are paid, best first. The gap closes by the last trading day, so this suits
  slow spreads, not fast ones. A press on a share shows how the figure is
  made, the ex-days before the future ends, and, in Practice, a button that
  places both or neither for one lot. A pair that is held is listed on top and
  closes the same way. Only the nearest future can be traded; the later ones
  are to look at. In Live there is no button: a broker could fill one of the
  two and not the other. It needs an account signed in.
- **Crypto.** Delta Exchange India's perpetual futures, the most traded first,
  at any hour and with no account needed. A press on one shows what a number
  of contracts comes to at a chosen leverage: their worth in rupees, the
  margin blocked, the price that liquidates them bought or sold, the fees and
  what buyers and sellers pay each other every few hours. In Practice it buys,
  sells and closes, and Practice liquidates and takes that payment as the
  exchange would, while FlintTrade runs. An order goes at the market price, or
  waits: a limit until the price is yours or better, a stop until the price is
  reached. Waiting orders are listed with a Cancel and stay past midnight.
  There is no button in Live. A price alert can be set on a contract in any
  mode. Options has the exchange's calls and puts on bitcoin, ether and any
  other coin it lists them for: one day's by strike with the price and
  the volatility, then what buying and what selling a number of them comes to,
  where each breaks even, the margin a sale blocks (an estimate) and the price
  that liquidates it. What is held to the end is settled at what the exchange
  pays. Each also shows the price at which Delta Exchange's fee and its GST,
  in and out, are back. By strike and expiry is the coin's volatility surface.
- **Price alerts.** Type a price for the instrument on the widget's link
  colour, and FlintTrade tells you once when it rises or falls there, with a
  notice, its sound and a line in the history. The engine watches the prices
  for as long as it runs: with the desk in the tray too, but not after you
  quit a desk that started its own engine. One reached in the last day while
  no desk was open is told when one opens. Crypto alerts work at any
  hour and are set in the Crypto widget. An alert whose price can't be had now
  says so. Alerts place no orders.
- **Market.** How the whole market stands: how many of NSE's shares rise and
  fall, how many are at a year's high or low, the indices, the sectors with
  the strongest first, and India VIX. With an Upstox account signed in the
  figures are live; without one they are the last close from NSE's daily
  file, and the widget says so. **Funds** has what foreign and Indian funds
  bought and sold of shares each day, from Upstox, and the sums by month. The
  days are saved, so older ones stay, also with no account signed in. **Futures and options
  held** has which kind of trader holds the open contracts on indices and on
  shares, and how that moved on the day, from NSE's daily file. Shares split
  that day, or that did not trade, are left out of the count.
- **News.** Stories about the shares held and the NSE shares on the
  watchlists, or about the share on the widget's link colour. They come from
  Upstox and need an account signed in. A press opens the article in the
  browser; only `https` addresses open. At most 120 shares are read, those
  held first, and the widget says when there are more.
- **Dates.** What is coming: ex-days of dividends, splits, bonuses and
  rights with the last day to buy the share for them, results days, and IPOs.
  The first two are from NSE's daily files, for the shares held and watched or
  for every company, and say what the shares held in the account shown get.
  IPOs come from Upstox and need an account signed in: price band, days of
  bids, allotment and listing, and the smallest bid. No unofficial price is
  shown, and FlintTrade does not apply for an IPO. A press on a share shows it
  on the widget's link colour.
- **Overnight risk.** How far the share on the widget's link colour opened
  from the close before, over about the last 400 days, and how many shares
  keep a bad night within the amount typed: the night one in 20 passed, or the
  worst. It works for shares held and for a future sold, says the lots that
  is, and shows the one-day move the share's options are priced for. Jumps
  over 20% are most likely a split or a bonus, so they are left out and named.
  It says that a stop does not help against a jump. It places no order. With
  no share on the link colour, a box takes a share's code; Company has the
  same one.
- **Seasonality.** How a share or an index did in each month and on each
  weekday, over up to ten years of daily closes: how often it rose, the middle
  change, and the best and the worst with their year. The month still running
  is left out. It says that ten of each month are few.
- **Volatility.** How much a price swings over spans of one week to six
  months, beside the lowest, the usual and the highest of every such span in
  five years. Where it has options, their IV at the money is held against the
  span nearest to their expiry, so they read as dear, usual or cheap beside
  the past. By strike and expiry shows what every strike of up to six expiries
  is priced for, as a grid that is stronger where options are dearer, says
  whether near or later expiries and puts or calls cost more, and draws the
  money by expiry and, by strike, the nearest expiry beside the last.
- **Pairs.** Two shares or indices over two years: how closely their daily
  moves agree, the gap between them now in its own usual sizes, how soon half
  of a gap closes, and the rupees of the second that balance the first. When
  they hardly agree it says the gap means little. Or one of the first four
  watchlists: a table of how closely its first eight shares and indices move
  together, each with each, naming the two most alike.
- **Sector rotation.** Thirteen of NSE's sector indices against the Nifty 50,
  grouped as leading, improving, weakening and lagging by their strength and
  its pace, each with where it stood four weeks before. A press shows a
  sector's last twelve weeks. A sector whose prices can't be read is named.

  These four read daily closes from the engine, describe the past only and
  place no order. The first three follow the link colour; their box takes a
  share's or an index's code.
- **Covered calls.** The calls that could be sold against the shares an
  account holds, in whole lots and only for free shares (pledged ones and
  those on their way can't be delivered). Each strike above the price shows
  the bid, what all the lots pay, the gain if the shares go at the strike and
  about how likely that is. **Add** puts the call in the basket; it is placed
  from there, through the same checks as every order.
- **Rebalance.** A list of shares, each with its percent (or codes alone for
  equal parts), against what the account holds. It works out the whole shares
  to buy and sell at the last price, and can leave out orders under an amount.
  Shares not on the list stay unless a switch says to sell them. Sales go
  first; the buys follow only once every sale has filled, and with one refused
  nothing is bought. Each order goes through the same checks as every other.
- **Heatmap.** One tile per symbol, coloured by the change from the previous
  close in seven steps of the theme's colours, of NIFTY's future
  and every share on the watchlists, of NSE's 100 largest companies, or of one
  watchlist (a scan view's matches included). The tiles are all the same size
  or each as large as its company, and together or by sector, from NSE's own
  files (`GET /api/v1/prices/companies`); one NSE's lists do not have stands
  apart, its sector and size never guessed. In Practice with
  a broker connected the tiles show the live prices the watchlists and link
  colours already read, and the largest companies' while they are shown; a symbol
  with no live price shows dashes on the flat step. With no prices at all
  it shows the empty state.
- **News.** There is no news source yet and the desk makes up no headlines,
  so the widget shows its topic tabs (All, Markets, Stocks, Commodities,
  Other) and its linked-instrument filter over an empty state. There is no
  network code; the frame and filters are ready for a feed.

## Utilities

- **Pomodoro.** Focus, short break and long break around a ring, with
  start or pause, reset and skip, the session of the round and the focus
  sessions done. The settings section sets the three lengths (focus 1 to
  180 minutes, short break 1 to 60, long break 1 to 120; 25, 5 and 15 by
  default), the sessions before a long break (1 to 12, default 4) and
  whether breaks and focus start by themselves, with a button back to the
  usual times. When a period ends it plays the timer sound, unless
  Settings > Sounds is off. The timer runs on a steady clock, not the wall
  clock; its rules are a pure state machine in `core/src/pomodoro.rs`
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
  status line, the messages, a message box, Send, Stop and New chat. It is
  an NSH screen: each answer is read as Markdown by NSH's text view (no
  HTML, images or links), and as an answer streams in only the last
  message's words change, while the message box keeps what is being typed
  and the focus. It has
  no tools and places no orders; see [Desk Unsloth Studio](../../docs/desk-studio.md#assistant).

## Control widgets

FlintTrade's own.

- **Safety.** The **kill switch**: while it is on the desk order gate
  refuses every order, from a button or a hotkey, with a notice that stays
  until it is closed. The **MTM breaker** watches the Practice account's
  day MTM (realised and open P&L, in `Decimal`) each time the account is
  read and before every order; at a loss of ₹25,000 it trips, the gate
  refuses orders as for the kill switch, and a notice that stays says so.
  With no mode there is no MTM, so it does not trip. Turning the kill switch
  off clears a tripped breaker, which trips again at once if the loss is
  still past the limit. The widget shows the day MTM, the limit and how much
  of it is used, the risk limits the gate enforces (1 to 5 lots an order;
  Live locked), and in Practice the Practice account's card. Nothing here
  touches a live order path or a broker.
- **Group stop.** One loss, one profit or both for 1 to 20 open Practice
  positions, watched by the engine while it runs. When one is reached the
  engine closes the whole group: positions sold first, bought options last.
  Each group shows what it has made and each position's price, and says when a
  price is too old to close at. The amounts can be changed and the stop taken
  off, which leaves the positions open. A notice says when a group closes, has
  closed or could not be closed. In Live the widget says it is for Practice
  only.
- **Automation.** The saved scans' alerts (each usable saved scan with what
  matches it now; none yet, since scans do not read the live prices) and,
  once the desk is signed in to the engine, a part **In the engine** with the
  engine's uploaded strategies running and its scan alerts on
  (`GET /api/v1/strategies` and `/v1/scan-alerts`, every 30 seconds) and
  **Open Automation**. Nothing here places, changes or cancels an order.

## Notices

Every order refusal, every mode change, every kill switch and MTM breaker change and every
scan alert is kept in the notice history, FlintTrade's notification centre
on the desk. The bell (**Notices**) in the top bar shows how many are
unread and opens the history over the dock (Ctrl+Shift+N, or Cmd+Shift+N
on a Mac).

- Each notice has its category (**Orders**, **Safety**, **System** or
  **AI**), the time in IST (the date too when it is not today), the mode it
  came in (Practice, or none), its title and text, and the widget it is about.
  **Open** shows that widget, adding it to the layout when it is not there.
- Chips show one category or **All**; **Mark all read** and **Clear** act
  on what is shown; each notice can be marked read or dismissed. The search
  box finds notices by title, text or mode.
- With the focus in the history, Up and Down (Home and End) choose a
  notice, Enter opens it, R marks it read, Delete dismisses it and Esc
  closes the history (or leaves the search box). A screen reader reads
  each notice whole and hears the unread count as it changes.
- Refusals show a toast and play their sound as before. Safety
  notices (the kill switch, the breaker, and an order refused because the
  account is halted) stay until **Acknowledge**, which marks them read, and
  play the safety alert. While Live is on, the safety alert plays even with
  sounds off (a pure rule, `sound::audible`, with a test); Live stays locked
  on this desk, so the switch silences it here.
- Scan alerts are kept without a toast or sound: a symbol that starts to
  match a saved scan is named at most once a session, and opening the desk
  alerts nothing. There are none yet, since scans do not read the live
  prices.
- The history is `flinttrade-store`'s notice database
  (`flinttrade_store::notices`): `notices.db` in the FlintTrade workspace
  when there is one (so it is in the workspace's snapshots and the Journal
  can search it later), else `desk-notices.db` beside the layout file. It
  keeps the newest 5,000 and drops the oldest. When it cannot be opened the
  notices are kept for the run and the history says so. `--bench` keeps
  them in memory.

**System** holds the notices of entering Practice and of live prices
starting and stopping. The desk reads no reconciliation, decision model state
or Unsloth Studio job into notices yet, so the AI category is empty for now;
the desk makes up nothing.

## Scalper

The Scalper replaced the desk's first, simpler order panel; a layout saved
with the old panel opens the Scalper in its place. It reads the live prices
in Practice (see [Live prices](#live-prices)); with none it shows "No market data yet."

- **Whose options:** those of the index or share its link colour follows, or
  its own when it is on no colour. Moving to another starts both strikes at
  its money.
- **Three charts:** the at-the-money call on the left, the future in the
  middle and the at-the-money put on the right, each drawn from its own live
  one-minute candles (on the test market the options are priced with
  `flinttrade-core`'s Black-76). Each chart has the same crosshair, pan, zoom
  and drawing tools as the Chart widget. **−**, **ATM** and **+** move a
  side's strike along the listed strikes. At the money is the listed strike
  nearest the future.
- **Order panel:** each side has its lots (1 to 5; anything else is
  brought back inside, and letters are ignored), its value at the last
  price, **Buy** and **Sell**. The middle shows the mode, the hotkeys and
  the last order. Every order goes through the order gate, which in
  Practice sends it to the engine's Practice account at the live price
  (see [Practice](#practice)) and otherwise sends nothing. The Scalper
  reads the live prices: the future, both options, the option expiry and
  the lot the engine named; a price or a lot not yet sent shows as "Not
  available", never made up.
- **Note for the decision model:** one line under the panel, sent with every
  order from either side until it is changed, from a button or a hotkey. It
  is not saved.
- Each order shows a toast and is written to the log, with whether it came
  from a button or a hotkey: a refusal plays the order not placed sound,
  and an order sent says so and then gives the engine's answer.

### Hotkeys

Off until switched on in **Settings > Shortcuts > Scalper hotkeys**. With
the Scalper focused (click it):

```text
Shift+Up     buy call
Shift+Left   sell call
Shift+Down   buy put
Shift+Right  sell put
```

Each uses that side's lots. A held key places one order, not one for each
repeat, and the keys do nothing while a lots or note field is being typed in. The
Buy and Sell buttons show their key when hotkeys are on.

## Order ticket

The Order ticket (Widgets > Trading) places one order at a time. It is an
NSH screen (`flinttrade-screens`' `tracking::ticket`), drawn as the other
widgets' are (see [The NSH shell](#the-nsh-shell)): the desk sends it the
whole ticket, worded and checked by `flinttrade-desk-core`'s
`ticket_view`, and the screen posts back what the user does. The same
screen runs headless in the tests, and later on the other platforms.

- **The mode is shown, never chosen.** The ticket shows the desk's mode
  (Practice, or No mode) and where to change it: the Mode chip in the top
  bar. Beside it, always, **Live locked** with its reason: "Live unlocks
  after the Rust order path passes its checks. Nothing on the desk unlocks
  it."
- **Instrument:** the widget's link colour's instrument, or its own pick:
  the share or the future, or the call or put at the money, of the index or
  share the widget shows. The ticket asks the live
  prices to stream it, as a chart does, and shows the contract the engine
  named and its lot.
- **Practice defaults:** product MIS (intraday), or, when picked, CNC
  (delivery) for a share and NRML (carry forward) for a contract; a share or a
  future at MARKET at the live price; an option as a LIMIT at the live price,
  or at MARKET when picked for that order, which goes as a LIMIT just past the
  best price. These are what the order gate's `ticket_of` builds, so what the
  ticket shows is what is sent.
- **A limit of the user's own.** Picked as LIMIT, an order starts at the live
  price and takes any price typed over it, moved to a whole price
  step that is never past theirs: down for a buy, up for a sell. It rests in
  the Practice account until a price reaches it. LIMIT and the price stay once
  the order has gone, so a second press never goes at the market. They are
  dropped when the ticket shows another instrument or the desk's mode changes.
- **Lots** from 1 to 5, typed or with **−** and **+**: more than 5 is
  held to 5 and 0 to 1, and said so; a share takes a number of shares, up to
  50,000, with no limit in rupees on one order placed by hand; anything that is not a whole number
  stops the button. Units, the live price with the time it came (IST), and
  the estimated value (units times the price, exact to the paisa) are
  shown beside them. A commodity's lot is said in its goods ("2 lots of 100
  barrels"), and one that ends in goods says that FlintTrade closes it before
  its delivery days. Commodities and currencies go in Practice only: in Live the ticket says
  that no broker has proved how it counts their quantity.
- **Note for the decision model:** why the user places the order, in their
  own words. It goes to the engine with the order (see
  [Practice](#practice)). The desk never writes one: the field starts empty,
  is not saved with the layout, and empties once the order is sent or the
  ticket moves to another instrument.
- **The order gate's verdict** shows before anything is pressed: the gate's
  own checks (`order_gate::preview`, the same code the gate runs), so the
  ticket says "Ready" or why the gate would refuse (no mode, the engine's
  word, the kill switch or the breaker, no contract or no fresh price).
- **Send** ("BUY in Practice", "SELL in Practice") hands the order to the
  desk's one order function, `order_gate::submit`, as the scalper's buttons
  do; nothing new talks to the engine. The **Last order** line then shows
  the journal's heading for it (Refused, Sent, Filled, Resting or Not
  known), what it was, when, and the gate's or the engine's words.
- **Live is laid out and locked.** If the desk were ever in Live, the
  ticket would lay out as every Live order will be: a LIMIT only, never
  MARKET, typed and moved to the contract's price step as above (kept as typed
  when the step is not known), within NSE's price
  range from the order-rules table (for an option 40% of the live price or
  ₹20, for the future 2% or 200 points, whichever is wider; only a buy above
  it or a sell below it is refused). Its button reads **Live locked** and is disabled,
  the screen posts no Send in Live whatever it is sent, the view model
  builds no order in Live, and the gate refuses any mode but Practice.
- **A stop-loss and a target with a Live order.** The Live layout has a field
  for each, both optional. With one of them the engine sends it to the
  exchange as the order fills, so FlintTrade has to be running until then, and
  it ends with the day. A broker that takes the order, its stop and its target
  in one (today Dhan) can have both, and a trail step: the broker holds them
  from the start and moves the stop as the price moves your way. Elsewhere the
  ticket says that the broker takes one. The gate refuses one on the wrong side
  of the order's price, and a step wider than the stop lies from it, and never
  sends the order without what was typed to go with it. The order then goes to
  `POST /api/v1/orders/bracket` in place of `orders/place`. Practice takes
  none, and neither does a sale of delivery shares.

## Order ladder

The Order ladder (Widgets > Trading) shows the prices of the instrument on its
link colour, a row each with the highest on top. Beside each price stand the
units bid and offered there, from the five levels the broker streams, and at
the outer edges the user's own resting orders, in lots.

- **One-press orders** are a switch, off to start with. While it is on, a
  press left of a price places a buy at it and a press right of it a sell, as
  a limit order in the lots and product shown above the rows. The switch goes
  off when the widget shows another instrument or the desk's mode changes.
  Every order passes the order gate as any other does.
- **A press on an order of one's own** cancels it, and a button cancels every
  one shown. Neither needs the switch. Orders beyond the rows are counted.
- **The rows hold still** while the price moves inside them and move only when
  it nears their end, or with **Centre**; a press in the 0.4 seconds after
  such a move places nothing. Each button belongs to its price, so
  a price that ticks never puts another one under the pointer.
- **A row can span** 1, 2, 5, 10 or 20 price steps; dear instruments start
  wider. Units bid between two rows count on the lower one and units offered on
  the higher one, so neither looks better than it is.

## Order flow

Order flow (Widgets > Trading) shows who was in the hurry: what was bought at
the offer and sold at the bid. The engine counts it from the live prices
(`prices/flow`) from the moment the instrument's five levels stream, which
they do while Order flow, Depth or the Order ladder shows it, and keeps it for
the day.

- **By price:** the last four stretches of 1, 5 or 15 minutes, a column each,
  with what was sold and bought at every price. The cell that traded the most
  in its column is ringed. Under them stand each stretch's difference and the
  difference since the count began.
- **Trades:** what traded between one price and the next, newest first.
- **Waiting orders:** the five best prices of each side over the last four
  minutes, shaded by size.

The broker sends prices and the day's volume, not each trade, so who bought
and who sold is an estimate and the widget says so. What traded while no price
came in is named and belongs to no price. Sizes are in lots for futures and
options, in shares for shares.

## Order in parts

Order in parts (Widgets > Trading) sends one order of the instrument on its
link colour a part at a time: the whole size, the size of each part (what is
left over goes last), the seconds between parts, and the market's price of the
moment or one limit for all of them.

- **It asks once more** before the first part goes. At most 100 parts, 1 to
  3,600 seconds apart; the page says how many parts there are and how long they
  take before anything is sent.
- **Every part is an order** and passes the order gate and the engine's checks
  as any other does. The next goes only once the engine has answered for the one
  before.
- **It stops by itself** when a part is refused, when the answer to one never
  comes, when the desk's mode or account changes, and when the widget is
  closed. **Stop** ends it at once. Parts already placed stay as they are.
- **In Practice the parts count as one order** for the wait between orders and
  the day's count. In Live each would count as one of its own.
- One notice says how it ended; each part is in the Orders widget.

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
Live stays locked on this desk. `--bench` is always silent.

## Read aloud

**Settings > Sounds > Read aloud** has the computer's own voice read notices:
off (the default), notices (orders, refusals and safety), or those and saved
scans' matches. The words go to the system's program and nowhere else: `say` on
a Mac, PowerShell's speech on Windows, `spd-say`, `espeak-ng` or `espeak` on
Linux. With none, Settings says so. The newest notice cuts off the one being
read, except a safety notice, which is let finish. Short forms are read as
words (`NIFTY05JAN2724300CE` as "NIFTY 24300 call 05 JAN"). While the desk is
locked, the voice says only that there is a notice.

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
rust-toolchain.toml Rust 1.101.0, as at the root
core/               flinttrade-desk-core: the desk's logic with no UI toolkit (engine link, live prices, order gate, PIN lock, the widgets' view models, the test-only market, sounds, tray, settings files); see core/README.md
ui/                 flinttrade-ui: reusable GPUI Kit pieces (the chart colours, line and bar plots no window draws any more, chip, Buy and Sell buttons), no app state
screens/            flinttrade-screens: NSH screens the desk shows (the option chain, the tracking, utility and options widgets, the chart, the Scalper, the Assistant, the order ticket, the windows' pages, and the main window's shell), drawn by NSH 0.11.1
desk/               flinttrade-desk: the app (window, top bar, dock, layouts, widgets, hotkeys, notices) and the GPUI glue over the core
everywhere/         flinttrade-everywhere: the shell and screens as one app for every NSH platform, in its own workspace and lock, with no engine; see everywhere/README.md
```

`flinttrade-desk-core` depends on no GPUI, GPUI Kit or NSH crate; its test
`core/tests/no_ui.rs` walks this lock and fails if one reaches it. The desk
re-exports the core's modules under their old paths (`crate::live`,
`crate::order_gate` and so on), so a panel names them as before.

The desk keeps its own `Cargo.lock` so GPUI's large dependency tree stays out
of the root workspace. `.github/workflows/desk.yml` runs rustfmt, clippy, the
tests, cargo-deny on this lock, a release build and a short start-up run with
each shell on Linux. Run it by hand (Actions > Desk > Run workflow) to also
build the desk and run its tests on macOS and Windows.

## Run it

With [rustup](https://rustup.rs) installed:

```sh
cd apps/desk
cargo run --release
```

Rustup fetches Rust 1.101.0 the first time. On Linux the build also needs the
window-system libraries listed in `.github/workflows/desk.yml`.

### Installers

Unsigned installers for Windows x64 (NSIS), Linux x64 (`.deb` and
AppImage) and macOS (one `.dmg` each for Apple Silicon and Intel), with a
`SHA256SUMS.txt` over them, come from the Desk Installers workflow
(`.github/workflows/desk-installers.yml`), which runs for a release tag
(Release Please starts it) or by hand. The cargo-packager settings are in `packaging/installers.toml`.
How to check, install, update in place and roll back:
[docs/INSTALL-DESK.md](../../docs/INSTALL-DESK.md).

### Options

```text
--bench <seconds>   redraw every frame for this long, print frame timing, exit
--continuous        redraw every frame without exiting (shows the worst case)
--layout <file>     layout file (default: in your config folder)
--reset-layout      ignore the saved layout and start from the default
--workspace <dir>   the FlintTrade workspace whose PIN locks the desk
--log <file>        log file (default: in your log folder)
--no-tray           no tray icon; closing the window asks to quit
--gpu-info          print the graphics adapter the desk would use, then exit
--kit-shell         draw the main window's frame and dock with GPUI Kit in
                    place of NSH (see "The NSH shell")
--help              show the options
```

Under `--bench` the whole main window is also drawn every frame, and the
report adds `window frames` and `window interval`: how often the window
(frame, bars, dock and widgets) drew. Run it with and without `--kit-shell`
to compare the two shells.

### The NSH shell

The desk is moving from GPUI Kit to NSH. Every widget and every window's page
is NSH, and so are the main window's frame, its ticker and its dock, drawn by
one NSH view (`flinttrade-screens`' `shell`) inside the window. GPUI Kit still
draws the windows themselves, the top bar with its layout tabs and menus, the
widgets' titles and their **···** menus, the layout picker, toasts, the notice
history, the quit question and the lock screen.

`--kit-shell` puts GPUI Kit's own frame and dock back, in case NSH's does not
draw well on a computer. What is NSH, and what the option changes:

- **The tracking and utility widgets are NSH screens**: positions, orders, the
  P&L dashboard, safety, news, the calculator, the pomodoro, the watchlists
  and the heatmap (`flinttrade-screens`' `tracking`). The NSH shell draws each
  in its place in the dock; the widget's panel keeps its state, its saved
  state, its title and its menu, sends the screen what to show each time it
  changes, and takes the screen's presses back (`desk/src/screen_host.rs`).
  With `--kit-shell` the same screens draw inside the GPUI Kit widgets,
  each on an NSH surface of its own, so both shells show the same screens and
  there is one copy of each. A price tick changes only figures: the
  watchlist's rows stay in the same NSH `DataTable`, which keeps its scroll
  and draws again only the rows whose figures changed, and the heatmap's tiles
  are kept by their symbol.
- **The options widgets are NSH screens too**: payoff, the strategy
  builder, depth, open interest, the basket and the straddle, in the same
  way. Their small plots are drawn on two NSH canvases, one for the curves
  or bars and one for the marks that move with every price (the forward,
  spot, the money on the smile), with every axis label and mark label a
  text view over them; a tick that moves only the forward records only the
  live canvas again. The depth widget's five levels and the basket's legs
  (by their id) are kept as their figures change. Place basket still hands
  each leg to the desk's order gate, which decides.
- **The option chain is an NSH screen too**, its controls, figures and
  views on one screen: the table's rows are kept by their place and
  each cell follows its own figure, so a tick changes words in place; the
  IV smile is the options widgets' plot, the synthetic future's mark on
  the live canvas; the Greeks heatmap's rows and cells are kept the same
  way, each cell's shade following its figure. The chain still tells the
  live prices which strikes it shows, so their priority, the 500 cap and
  the strikes window are as before.
- **The Assistant is an NSH screen too**: its status line, its messages
  (each answer read as Markdown by NSH's text view, with no HTML, images or
  links) and its message box. The messages are kept by their place, so a
  streamed token changes only the last message's words, and its text view
  reads again only the blocks that can still change; the message box is
  never drawn again, so it keeps its text and the focus, and the list
  follows the newest message. Send only asks the desk, which sends it as
  before, with the Assistant's key held in memory by the Studio window.
- **The order ticket is an NSH screen too**: its fields are built once
  while it stays a ticket and follow what the desk sends, so a typed lot or
  Live limit keeps the focus and the caret while the desk answers each key.
  Send only asks the widget, which hands the order to the order gate as
  the Scalper's buttons do. In Live the screen shows Live locked, offers a
  LIMIT only and posts no Send, whatever the desk sent.
- **The chart and the Scalper are NSH screens too**, the Scalper's three
  charts the same chart as the Chart widget's. A chart is three NSH
  canvases stacked: the still one (the ground, the grid, the closed
  candles and their volume, the drawings), drawn again only when the chart
  pans, zooms or is resized, when a candle closes, or when the drawings
  change; the live one (the newest candle, which the live price still
  moves, and the last price's line), drawn again on every tick; and the
  pointer's (the crosshair and a trend line being drawn). Every axis
  label and tag is a text view over them. The widget keeps the zoom, pan,
  tool and drawings, worked out on the same sums and limits as before
  (`flinttrade-desk-core`'s `chart_view`); the screen tells it its size and
  what the wheel, a drag and the pointer do, and the crosshair's price and
  candle time come back from it. The Scalper's Buy and Sell and its
  hotkeys only ask the widget, which hands the order to the order gate as
  before, a hotkey's only while the hotkeys are on. Under `--bench` the
  frame rate beside the charts' tools is the window's.
- **The automation and video widgets, and the placeholder for a widget
  this desk does not know, are NSH pages** ([`page`](screens/src/tracking/page.rs)):
  blocks of headings, lines, tables, buttons and boxes to type in, each
  kept by its id so it follows its own figures in place. The video
  widget's paste box keeps what is typed while the list changes, and
  empties once a paste was added; Open and Remove are buttons on each
  row. The automation widget's **Open Automation** opens the window as
  before. Every widget is now an NSH screen. The tab titles (with the
  link colour's dot), each group's **···** menu (link colour and Close),
  the top bar and the Layouts and Widgets menus are GPUI Kit's, placed by
  the shell.
- **Every window is an NSH page too**: Automation, Evaluation, Settings,
  Strategies, the Journal and Unsloth Studio, each inside its GPUI Kit window, which
  keeps the Practice frame and Escape to close; their reads, their writes,
  their rules and what they never write are as before. Every box keeps
  what is typed while the page changes: the Evaluation window's id boxes,
  the Journal's range and note (a box of several lines, which the desk
  fills only when the note is read or cleared), Settings' display name and
  Studio's address and training form. Secret boxes are the page's masked
  boxes, which the desk never sends text: Studio's API key (held in
  memory until Connect, wiped when replaced, then emptied) and System's
  password and authenticator code (which also take no paste). Settings'
  sections are rows of tabs over the section shown; the Journal's P&L
  lists are bars, its calendar the page's calendar, its equity curve the
  options widgets' plot; Studio's chat is the Assistant widget's screen,
  and its loss chart is bars on the same plot.
- **The dock** is NSH's port of GPUI Kit's: the same tabs, splits, drags,
  drop zones and resizing. Its layouts are saved in the same file and the
  same format, so either shell opens what the other saved. A widget the desk
  does not know is kept as it was saved.
- **The Practice frame** (the Practice band and the coloured edge) is drawn
  by the shell in the same words and colours. **The lock screen**, the
  notice history and the quit question stay GPUI Kit's, over the shell;
  while the desk is locked the shell is not drawn at all.
- **Not in NSH's shell yet:** zooming a group from its menu, a middle click
  to close a tab, and a title bar over a group with one widget (every group
  shows its tabs).

With `--kit-shell` GPUI Kit draws the frame and the dock, and the widgets and
the windows' pages are the same NSH screens.

### Where the settings live

The layouts (up to five, and which one is shown) are saved to
`desk-layout.json` in FlintTrade's config folder:

- macOS: `~/Library/Application Support/FlintTrade/desk-layout.json`
- Windows: `%APPDATA%\FlintTrade\desk-layout.json`
- Linux: `$XDG_CONFIG_HOME/FlintTrade/desk-layout.json`, or
  `~/.config/FlintTrade/desk-layout.json`

The theme, text size, typefaces and link colour are saved to `desk-look.json`,
and the idle-lock time, the Scalper hotkeys switch, the sounds switch, the
display name, the close-to-tray choice, the engine's address and Unsloth
Studio's address to `desk-settings.json` (with a `version` field; a file saved
before it, or by a later desk with fields this one does not know, still
loads), the watchlists and saved scans to `desk-watchlists.json`, and the
video list to `desk-videos.json`, beside the layout file (beside the
`--layout` file when that option is given), with the generated sounds in
`desk-sounds` and, when there is no FlintTrade workspace, the notice history
in `desk-notices.db`. `--reset-layout` starts from Scalper Zone alone and
resets the layouts only, not the theme. A layout file saved before Phase 7
(one layout, no list) opens as one layout named "My layout". A missing or
unreadable file starts from the defaults, a damaged layout in the list is
dropped, and an idle-lock time outside 1 to 120 minutes is brought back
inside. A missing watchlists file starts from the seeded watchlists; in a
damaged one, a damaged watchlist, symbol or scan is dropped and the rest kept,
and a file saved before scan views (no scans) gets the ready-made scans. In a
damaged videos file, an entry that is not a video is dropped and the rest
kept.

## Tests

`cargo test` covers what does not need a window: the live prices without
a network (the engine's quotes in FlintTrade's price model turned into
exact last prices, previous closes and one-minute candles for the chart
and the watchlists; the instrument ids from the engine's recorded answer;
the top bar's live, stale, last and none words; the prices thread with a
fake engine and clock: open, read, the backoff on a drop, the engine's
reconnecting, `sign_in_needed` stopping until a new sign-in,
`market_closed` waiting for the next open, `session_ended` stopping,
`unavailable` backing off, a signed-out or missing Upstox account, other
instruments shown opening the stream again, and a stop closing it; the
detail asked per instrument (the chains' strikes at `greeks`, the depth
widgets' at `depth`, the rest at `last`), its priority and the 500 cap
within Upstox's per-mode limits, and a chain opening on shown strikes
opening the stream again for their Greeks; the live option chain built
from `greeks` quotes (exact prices, best bid and ask, volume, open
interest in lots, Upstox's IV and Greeks, parity on the live prices) and
the strikes it streams with their margin; the live depth ladder from
`depth` quotes; and both with nothing sent, and keeping the last values
once the market closes; the
stream client against a fake engine on loopback, fed the recorded
`price_stream.sse` chunked, to the close, quiet past its limit and broken,
and refused by status; and one run of the real engine reads against a fake
engine that streams the recorded events), the option chain's NSH
screen run headless (its controls, figures and Practice banner; a press on
a price posting that row and option to the desk, and each control what it
changes; a tick keeping the table and its rows, the smile's two canvases
with only the forward's mark moving, and the heatmap's rows), the main
window's NSH shell run headless (the layouts, a tab per widget it is sent,
the Practice band only in Practice, a layout tab and a closed tab reported
to the desk, a widget the desk adds, the picker in place of an empty
dock, and a widget sent as a screen drawn in its place, its press posted
with its key), the tracking and utility widgets' NSH screens run headless
(a board's heading, columns, rows and empty states; the safety cards and
the kill switch asking the desk, which shows only what the desk says
back; the news topics and filter; the calculator's keys and the desk's
sum; the pomodoro's buttons, settings and clock; the watchlists' rows,
tabs, menus, renaming and row buttons, a price tick that keeps the table
and its scroll, and the heatmap's tiles, legend and source menu, a tick
keeping each tile), the options widgets' NSH screens run headless (the
payoff's figures, steppers and plot, a tick keeping both plot canvases and
moving only the live mark; the strategy builder's choices and Add to
basket; the depth's five levels kept on a tick and its instrument picker;
open interest's bars, tracker, strike stepper and an unavailable view; the
basket's legs kept by id on a tick and each edit, the multiplier and Place
basket posted; the straddle's choices, steppers and a view with no
figures; an options widget's notice with its Practice banner), every saved ready-made
layout, a layout of every widget an NSH screen draws, and a watchlist and
a heatmap with their saved list, source and link colours, the six
options widgets with their saved settings, instrument and link colours,
and the option chain and the Assistant with theirs,
through the layouts file and the NSH shell's keys, turned into the
shell's keys and back
widget for widget, the order
ticket's NSH screen run headless (Practice's defaults for an option and the
future, Live shown locked with its reason, no MARKET and no Send posted in
Live even when the host enables it, typed and stepped lots, a typed Live
limit, and a refusal and a fill shown), its view model (the defaults per
instrument type matching the gate's own ticket, Live building no order
whatever is entered, the Live layout a LIMIT within the band, prices
snapped to the 0.05 tick and lots to 1 to 5, the gate's verdict equal to
the gate's decision, and the journal's headings), every NSH
crate pinned at 0.11.1 in the lock, the table the desk sends holding every
strike and figure of its chain, the test market's determinism for a
seed (it is built only by the tests), the option chain's pricing, the test open interest (the same for a
seed, its shape, its drift through the day, carried or started afresh) and
depth (the same for a seed, prices on the tick step either side of the last
price, whole lots, totals at least what is shown), each options widget's
figures against the core's own functions and in en-IN words (including GEX,
the flip and max pain held back when the unit is not known, the straddle's
legs, synthetic future, IV and day P&L, and a thin book), the plots' axis
steps and ranges, each widget's saved settings, the tracking
widgets' figures (today's orders with the mode and the gate's reasons;
watchlist editing within its limits, saving and loading,
including a file saved before scan views and damaged entries; scan views
evaluated with the core's conditions on the test market's candles and worked out
again only when a candle closes; the heatmap's steps, colours and legend;
and the news empty state with no headline), the utilities (the pomodoro's
periods, pausing, skipping, settings and sessions on a clock the tests set;
the calculator's precedence, percent, division by zero, long entries and
en-IN grouping, in `Decimal`; the video links taken and refused, the start
times, the link the desk opens and the saved list; the Assistant's
words and view models, and its screen: the status, an empty chat, a writing
answer with only Stop live, a stopped or failed one; and its NSH screen
run headless: what is typed sent and the box emptied only once the desk
took it, Stop and New chat posted, and a streamed token changing the last
message's words in place while every message's node and the box with what
is being typed stay), the control widgets (the kill switch refusing orders, the breaker
tripping at the limit on the Practice MTM and not with no mode, the share of
the limit used, and the scan alerts), the notices (each event's category, sound and whether it
stays, the mode and the widget link it records, the history in
`flinttrade-store` written through and read back after a restart, marking
read, dismissing, clearing and searching, the list's keyboard moves, times
in IST and counts in en-IN, the bell's count, refusals as orders or safety
notices, and scan alerts named once as they start to match), the futures
basis (spot carried back to the future by the core, the basis
shrinking to nothing at expiry, and the view's words), every desk order
going only through the order gate and journalled with what became of it,
the
test shares leaving the future's walk as it was, the
theme-to-colour mapping and its contrast, saving and restoring the layouts
(the five templates and their weights, a layout the dock can read, up to
five layouts, a damaged entry dropped, and a layout file saved before
Phase 7 still loading), the widget groups and that every widget is built, link
colours following one instrument, the order function (lots clamped and
validated, refused with no mode and in Live, Practice refused without the
engine's word, a readable mode, a connected broker, the contract or a price
streamed in the last 30 seconds; an order that passes sent as a Practice
order with the body the engine reads; the engine's answers read as placed,
refused or unknown; the client sending it only to the one place route with
`X-FlintTrade-Mode: practice`, against a fake engine on loopback; the mode
changing only from the Mode chip; and every window taking the Practice
frame), the hotkey
mapping (off by default, key repeats and other modifiers ignored), the six
sound recipes and the rule that keeps the safety alert on while Live is on (length, loudness, silence at each end, pitch and the WAV
header), the look (including a look file saved before the typefaces were
added) and the settings (every older settings file still loading, a file
without a version or from a later desk, and the display name tidied and held
to 40 characters), the Settings panel's sections, groups and owners, the
profile it shows (Live always locked) and the desk gate's limits in en-IN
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
