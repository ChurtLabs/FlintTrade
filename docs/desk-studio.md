# Desk Studio: the desk runs Unsloth Studio

Phase 8 makes Unsloth Studio FlintTrade's local AI engine. `flinttrade-studio`
holds the pin, the install plan, the launch command, the watchdog and the typed
client as data with no input or output of its own (see the Studio section of
[RUST.md](RUST.md)). This step gives the desk the processes and the loopback
HTTP that bring that crate to life, in a Studio window of its own.

## Where it lives

A window of its own, like the Journal and Automation, opened from the View
menu, the profile menu or Ctrl+Shift+U (Cmd+Shift+U on a Mac); Escape closes
it. This version has one tab, **Engine**. The Assistant, Datasets, Training and
Evaluation tabs come in later steps of Phase 8. Settings is unchanged, and no
React screen is frozen by this step.

The Engine tab shows whether Studio is installed, the pinned version
(2026.10.2 with its short commit), the install profile, the engine's state,
restarts in the last 30 minutes, its address, whether the desk holds its keys,
and the paths of the Studio folder and its two logs.

## What it runs

Nothing starts until the user presses a button.

- **Install** runs the pinned install plan for the chosen profile (**Chat and models** or
  **Chat, models and training**) on a background thread: fetch the source
  into `<workspace>/studio/src`, check out the pinned commit, check that the
  commit is the pinned one, then run Unsloth's own installer with its home at
  `<workspace>/studio/home`. A source already there is not fetched again. Every
  step's output goes to `<workspace>/studio/install.log`, and the tab shows
  which step is running or which one stopped. Windows is refused before
  anything runs, since the pinned installer cannot be held to one version
  there. The desk opened without a workspace (the bench) has nowhere to
  install and says so.
- **Start** first checks whether anything already answers on
  `127.0.0.1:5120`. If something does, the desk starts nothing, stops nothing
  and says another program has the address. Otherwise it runs
  `studio/home/bin/unsloth studio --host 127.0.0.1 --port 5120 --silent
  --no-cloudflare` with its output in `<workspace>/studio/studio.log`.
- **The watchdog** is `flinttrade_studio::watchdog`, driven every half second
  by a steady clock. It probes `GET /api/liveness` through the desk's own
  loopback transport (the same one the engine link uses), gives Studio two
  minutes to come up, restarts it after three missed probes or an exit with
  waits of 2, 5, 15 and 60 seconds, and gives up after five restarts in 30
  minutes until the user presses Start again. A server on the port that
  answers but is not Studio makes the desk stop its own process and stop
  restarting.
- **Stop** stops only the Studio the desk
  started (its whole process group on Linux and macOS, asked first and forced
  after five seconds), never another program. Quitting the desk stops it too.
- **Open Studio in the browser** opens Studio's own page at its loopback address in the
  system browser, only while Studio is running.

## Keys

Each time Studio comes up, the desk signs in as Studio's owner and mints the
two keys `flinttrade-studio` describes: the Assistant's key and the engine's
key. It writes the desktop secret with Studio's own
`provision-desktop-auth` only when the secret file is missing, reads it, signs
in for a session, revokes keys an earlier run left under FlintTrade's two
names (keys under any other name are the owner's own and never touched), mints
both keys for one day, then drops the session. On an install with several
accounts Studio gives no session and the desk mints nothing, and says so.
**Get new keys** mints them again.

## What it never does

- It places, changes or cancels no order, and does not talk to the engine.
- It binds nothing but `127.0.0.1` and opens no tunnel or public link.
- It never writes a key, the session or the secret down, and never puts one
  in a log; the keys live in memory and are overwritten when dropped.
- It stops no program it did not start.
- It installs or starts nothing on its own.
