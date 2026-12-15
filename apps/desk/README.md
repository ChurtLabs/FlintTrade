# Desk

FlintTrade's native desk, built with GPUI and GPUI Kit. This is the first
Phase 6 step: the window, the top bar, the dock and three panels, all in
Demo. It grew out of the Phase 0 spike in `apps/desk-spike`, which stays as
it was.

One window holds, inside a dock layout:

- **Top bar:** the Demo mode chip, Live locked, whether the NSE F&O market is
  open now, the feed status (simulated prices) and an IST clock. **Settings**
  opens the Settings window; the **View** menu has a quick theme list,
  Settings, Lock and Quit.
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
drawings, the theme, the text size, the typefaces and the link colour are
saved and restored on the next start.

The desk ships its own typefaces: Barlow for interface text and Geist Mono
for numbers. See [Typefaces](#typefaces).

A separate **Settings** window (top bar, View menu, Ctrl+, or Cmd+, on a Mac)
has four sections. See [Settings](#settings). Closing the main window hides
the desk to the system tray rather than quitting it. See
[Tray and quitting](#tray-and-quitting).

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

One window, opened from the top bar's **Settings**, the View menu, the tray
menu or Ctrl+, (Cmd+, on a Mac). Escape closes it. Every change applies at
once and is saved; there is no Save button.

- **Appearance:** theme, text size, typefaces and link colour. **Interface
  text** is Barlow or the system font; **Numbers and tables** is Geist Mono
  or the system monospace font. The link colour puts a coloured dot on each
  panel's title; it is a label only for now, since the
  panels already share one made-up instrument. The View menu keeps a quick
  theme list.
- **Shortcuts:** every shortcut, read only. The list comes from one table in
  `desk/src/shortcuts.rs`, which also binds the keys; a test fails if an
  action has a key but is missing from the table, or the other way round.
- **Logs:** where the desk writes its log, with **Copy path** and **Open
  folder** (the system's file manager), and the idle-lock time.
- **PIN lock:** the idle-lock time, in minutes, from 1 to 120 (default 15).
  With no PIN in the workspace the time is still kept, and the section
  says the desk does not lock.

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
  window again with the saved layout.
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
--log <file>        log file (default: in your log folder)
--no-tray           no tray icon; closing the window asks to quit
--gpu-info          print the graphics adapter the desk would use, then exit
```

### Where the settings live

The layout is saved to `desk-layout.json` in FlintTrade's config folder:

- macOS: `~/Library/Application Support/FlintTrade/desk-layout.json`
- Windows: `%APPDATA%\FlintTrade\desk-layout.json`
- Linux: `$XDG_CONFIG_HOME/FlintTrade/desk-layout.json`, or
  `~/.config/FlintTrade/desk-layout.json`

The theme, text size, typefaces and link colour are saved to
`desk-look.json`, and the
idle-lock time to `desk-settings.json`, beside the layout file (beside the
`--layout` file when that option is given). `--reset-layout` resets the
panels only, not the theme. A missing or unreadable file starts from the
defaults; an idle-lock time outside 1 to 120 minutes is brought back inside.

## Tests

`cargo test` covers what does not need a window: the feed's determinism for a
seed, the option chain's pricing, Demo fills and profit and loss, the
theme-to-colour mapping and its contrast, saving and restoring the layout,
the look (including a look file saved before the typefaces were added) and
the idle-lock time, the bundled fonts (each file's SHA-256 against
`FONTS.md`, its family and weight as a font database reads them, the rupee
sign and equal-width digits in Geist Mono, and the licence), the chart's
saved drawings and axis labels,
the command line, the shortcut table against the bound actions, the log
file's rotation, the tray menu, what closing the window does, and the
software-renderer check.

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
