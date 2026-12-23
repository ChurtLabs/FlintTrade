# FlintTrade on every NSH platform

The desk's shell and screens (`../screens`) as one small app that NSH draws
with each system's own controls: iOS, Android, macOS, Windows, Linux, the
browser and the terminal. The full desk in `../desk` is the eighth, on GPUI.

It is the look and the layouts, without the engine. It holds no keys, no
accounts and no prices, and it can't place an order. A widget that shows the
market says that there is no market data, and the others say that they are
waiting for the engine.

It is a workspace of its own with its own lock, so the desk's lock never holds
platform hosts that the desk doesn't ship.

## Run it

On a computer, from this folder:

```
cargo run
```

Everywhere else through NSH's command (`cargo install nsh-cli --version 0.10.1 --locked`),
from this folder too:

```
nsh run --target tui
nsh run --target web
nsh run --target android
nsh run --target ios
```

`nsh package --target <platform>` makes the files to hand out.

| Target | Drawn with | Needs |
| --- | --- | --- |
| `ios`, `ios-simulator` | UIKit | a Mac with Xcode, iOS 15 or later |
| `android` | Android views | the Android SDK and NDK, Android 8 or later |
| `macos` | AppKit | macOS 14 or later |
| `windows` | Win32 and Direct2D | Windows 10 version 1809 or later |
| `linux` | GTK 4 | GTK 4.14 or later |
| `web` | HTML and CSS | `rustup target add wasm32-unknown-unknown` |
| `tui` | text cells | a terminal; it uses the terminal's own colours |

## Check it

```
cargo test
cargo clippy --all-targets
nsh check
```

The tests open every ready-made layout at the widths of a computer, a tablet
and a phone, press the menus, change the theme, and draw the app in NSH's real
terminal host.

## What is in it

```
nsh.json            the name, the id and the root NSH mounts
src/main.rs         the Windows, macOS and Linux program
src/lib.rs          the root: the shell, and a screen in each pane
src/desk.rs         what is kept: the theme, the layouts, the panes
src/widgets.rs      the widgets and the five ready-made layouts
tests/              the root, pressed and read without a window
```

## Connecting it to an engine

`Desk::screen` in `src/desk.rs` decides what each pane shows. It answers with
an empty board now. A link to FlintTrade's engine goes there: the screens
already take the same boards, tickets and news the full desk gives them, and
`Desk::chrome` takes the broker accounts for the top bar. Keep the desk's rule
that a screen only asks: the engine's order gate, the PIN and the lock decide.
