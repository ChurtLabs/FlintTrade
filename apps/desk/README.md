# The desk

FlintTrade's window: everything a person sees and presses. It asks the engine for
prices, accounts and orders, and decides nothing about money by itself. What each
part does for the user is in [a look around](../../docs/guide/tour.md).

## Run it

From the top of the repository:

```sh
cargo xtask run                 # builds the engine and the desk, then starts them
cargo xtask run --gpu-info      # what follows goes to the desk
```

The desk starts `flinttrade-host` when it finds it beside itself and nothing answers
on port 5100. `cargo run --release` in this folder starts the desk alone: it opens,
and says that the engine is not running.

On Linux the build needs the window libraries named in
[Your first day](../../docs/guide/first-day.md#1-install).

| Option | What it does |
|---|---|
| `--workspace <dir>` | The folder with the account, keys and journal |
| `--layout <file>` | The layout file |
| `--reset-layout` | Start from the first layout, and keep the look |
| `--log <file>` | The log file |
| `--no-tray` | No tray icon. Closing the window asks to quit |
| `--gpu-info` | Name the graphics card it would draw with, then quit |
| `--bench <seconds>` | Draw every frame for so long, print the timing, quit |
| `--continuous` | Draw every frame, and go on |
| `--kit-shell` | Draw the frame and the dock with GPUI Kit, in case NSH's draws badly |

## Folders

| Folder | Crate | What is in it |
|---|---|---|
| `core/` | `flinttrade-desk-core` | The logic with no window: the engine link, live prices, the order gate, the PIN lock, what each widget shows. [More](core/README.md) |
| `screens/` | `flinttrade-screens` | The widgets and pages, drawn with NSH |
| `ui/` | `flinttrade-ui` | Colours, chips and buttons for GPUI Kit |
| `desk/` | `flinttrade-desk` | The app: windows, top bar, tray, lock screen, and what ties the rest together |
| `everywhere/` | `flinttrade-everywhere` | The same screens as a small app for every system NSH draws on, without an engine. [More](everywhere/README.md) |
| `packaging/` | | Icons and settings for the [installers](../../docs/INSTALL.md) |

The desk has its own `Cargo.toml` and `Cargo.lock`, so the window toolkit stays out
of the engine's build. `everywhere/` has its own too.

NSH draws every widget, every window's page and the dock. GPUI Kit draws the windows
themselves, the top bar, menus, notices and the lock screen. Both are pinned.

## Rules

- **One gate.** Every order, from a button, a key, the chart or the basket, goes
  through `order_gate` in `core/src/order_gate.rs`. It checks the mode, the session,
  the kill switch, the lots and the live price, then asks the engine, which checks
  again. Never send an order any other way.
- **Live is locked** by `LIVE_OPEN` in `core/src/lib.rs`. What has to be true first is
  in [Order safety](../../docs/ORDER_SAFETY.md#before-live-can-open).
- **No made-up prices.** A missing price shows as a dash, with the reason. The price
  simulator in `core/src/feed.rs` is built for tests only.
- **A screen only asks.** A screen in `screens/` takes what to show and posts what was
  pressed. It holds no key and sends nothing.
- **Nothing shows while it is locked.** Each new window goes through `BehindLock`.
- **Words** come from `flinttrade-view`'s `words.rs`, and prices, amounts, dates and
  times from its formatter. No English text in this folder.
- **Money** is an exact `Decimal`. Only the drawing of a chart uses `f64`.
- **Secrets** typed here go to the engine and are wiped. They are never logged,
  saved, or sent to a screen.

## Add a widget

1. Put what it shows in a `*_view.rs` in `core/src`, as plain data worked out from
   what the engine answered. Test it there.
2. Draw it in `screens/src`. Keep rows by an id, so that a price tick changes figures
   and nothing else. Test it without a window, as its neighbours do.
3. Add its words to `crates/view/src/words.rs`.
4. Add the panel in `desk/src`, with its place in the **Widgets** menu, and what it
   saves with a layout.
5. Keep old layout files working: a widget the desk doesn't know is kept as it was
   saved.

## Where things are kept

| What | File |
|---|---|
| Layouts | `desk-layout.json` |
| Theme, text size, typefaces | `desk-look.json` |
| Lock time, shortcuts, sounds, the engine's and Unsloth Studio's address | `desk-settings.json` |
| Watchlists and scans | `desk-watchlists.json` |

They are in FlintTrade's settings folder; [Install](../../docs/INSTALL.md#your-workspace-is-outside-the-install)
says where that is. A damaged file, or a damaged part of one, falls back to the start
settings and doesn't stop the desk.

The PIN is checked against the workspace's account file, in `core/src/pin`. Five wrong
tries in 15 minutes lock the desk and the engine's sign-in together.

## Check it

From this folder:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked
cargo test --workspace --locked
cargo deny check
```

Then the same in `everywhere/`. The tests need no window and no network: a pretend
engine answers on this computer. `.github/workflows/desk.yml` runs them on Linux and
starts the desk once. Run it by hand to build for Windows and macOS too.

To try the desk with prices and no broker account, point the engine at a pretend
broker that answers as Upstox does; see the
[developer guide](../../docs/DEVELOPER_GUIDE.md#try-it-without-a-broker).

## Typefaces

Barlow, Geist Mono and, where a Linux computer has no usual font, IBM Plex Sans are
built in. [FONTS.md](desk/assets/fonts/FONTS.md) has each file's source, and
[OFL.txt](desk/assets/fonts/OFL.txt) their licence. `cargo deny` doesn't check fonts,
so a new one needs a row there by hand.
