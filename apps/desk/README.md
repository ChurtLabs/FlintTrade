# Desk

FlintTrade's native desk, built with GPUI and GPUI Kit. This is the first
Phase 6 step: the window, the top bar, the dock and three panels, all in
Demo. It grew out of the Phase 0 spike in `apps/desk-spike`, which stays as
it was.

One window holds, inside a dock layout:

- **Top bar:** the Demo mode chip, Live locked, whether the NSE F&O market is
  open now, the feed status (simulated prices) and an IST clock. The **View**
  menu picks the theme and the text size.
- **Chart:** candles and volume painted on a canvas, a crosshair, pan (drag
  or sideways scroll), zoom (scroll), and trend-line and horizontal-line
  drawings. **Latest** jumps back to the newest candle.
- **Option chain:** 41 strikes repriced on every tick from the made-up
  future with `flinttrade-core`'s Black-76, with the at-the-money strike
  marked.
- **Scalper:** lots, Buy, Sell and Close position, with net position,
  average price and profit and loss.

When the workspace has a PIN, the desk opens behind a **lock screen** and
shows no panel until FlintTrade's own PIN is entered. See [PIN lock](#pin-lock).

Panels can be dragged, split and tabbed. The layout, the chart's zoom and its
drawings, the theme and the text size are saved and restored on the next
start.

## Demo only

- **No real data.** A seeded random walk stands in for a NIFTY future
  ("NIFTY FUT (made-up)"). One tick is one market second, so with the default
  50 ms tick a one-minute candle closes every three seconds. The made-up
  session starts on the weekday before today, so its candle times are not
  the real clock; the top bar's clock and market status are.
- **No orders.** The mode is always Demo and nothing in the app switches it
  to Live or Practice. Buy, Sell and Close position fill at once, in memory,
  at the made-up price. There is no broker, no network and no link to
  FlintTrade's order path.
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
  Ctrl+Shift+L (Cmd+Shift+L on a Mac). The desk also locks itself after 15
  minutes without a key press, click, scroll or pointer move
  (`lock::IDLE_LOCK`; it moves to Settings later). The made-up market keeps
  running while the desk is locked.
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

## Layout

```text
Cargo.toml          the desk's own workspace and lock, outside the root workspace
rust-toolchain.toml Rust 1.100.1, as at the root
ui/                 flinttrade-ui: reusable widgets (chart, option chain, chip, Buy and Sell buttons), no app state
desk/               flinttrade-desk: the app (window, top bar, dock, panels, Demo feed and fills)
```

The desk keeps its own `Cargo.lock` so GPUI's large dependency tree stays out
of the root workspace. `.github/workflows/desk.yml` runs rustfmt, clippy,
the tests, cargo-deny on this lock and a release build on Linux.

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
```

### Where the settings live

The layout is saved to `desk-layout.json` in FlintTrade's config folder:

- macOS: `~/Library/Application Support/FlintTrade/desk-layout.json`
- Windows: `%APPDATA%\FlintTrade\desk-layout.json`
- Linux: `$XDG_CONFIG_HOME/FlintTrade/desk-layout.json`, or
  `~/.config/FlintTrade/desk-layout.json`

The theme and text size are saved to `desk-look.json` beside the layout file
(beside the `--layout` file when that option is given). `--reset-layout`
resets the panels only, not the theme. A missing or unreadable file starts
from the defaults.

## Tests

`cargo test` covers what does not need a window: the feed's determinism for a
seed, the option chain's pricing, Demo fills and profit and loss, the
theme-to-colour mapping and its contrast, saving and restoring the layout and
the look, the chart's saved drawings and axis labels, and the command line.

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
