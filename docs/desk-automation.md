# Desk Automation: what moves from the React screens

Phase 7 moves the panels the keep and merge list leaves into the native desk, one
at a time. Automation follows Settings, the Journal, Brokers and Data. The
approved plan's row reads "Engine, with an Automation widget; webhooks and
Telegram are cut". This page lists every feature of the React terminal's
automation screens, with what happens to each:

- the **Automate** page (`routes/AutomateRoute.tsx` and `routes/automate/`),
  with its sidebar and its sections: Schedules (`CronSection.tsx`), Monitors
  (`MonitorsSection.tsx`), Strategies (`StrategiesSection.tsx`), Webhooks
  (`WebhooksSection.tsx`), Logs (`LogsSection.tsx`) and Settings
  (`SettingsSection.tsx`);
- the **Strategy Monitor** widget
  (`widgets/trading/StrategyMonitor/StrategyMonitorWidget.tsx`);
- the **Conditional Triggers** widget
  (`widgets/orders/ConditionalTriggersWidget.tsx`);
- the **Alerts** widget (`widgets/utility/Alerts/AlertsWidget.tsx`).

**Keep:** the feature stays and has a native home. **Merge:** it joins
something the desk already has. **Cut:** it is not rebuilt. A kept feature
marked **Later** starts, stops, arms or changes something that can lead to an
order, or waits on a decision or a later phase; it stays in the React terminal
for now, because this step is read only. The reasons quote the approved plan:
"Engine, with an Automation widget; webhooks and Telegram are cut", and the AI
Centre's row, "Merge, Studio" (Phase 8). The overnight strategy optimisation
job waits on an open owner decision, so it is Later and nothing of it is built
here.

## Where it lives

A window of its own, **Automation**, like the Journal: opened from the View
menu, the profile menu, the Automation widget's **Open Automation** button, or
Ctrl+Shift+A (Cmd+Shift+A on a Mac); Escape closes it. The React Automate page
was a page of its own with a section list, not a settings page, so the desk
keeps it as a window with tabs in the same order: **Strategies** (the
terminal's Monitors and Strategies, and the Strategy Monitor widget),
**Schedules**, **Scan alerts** and **Execution log**. Settings already holds
what the Automate page's Settings section pointed to.

The Automation widget stays on the dock. In Demo it keeps its made-up
strategies (with Pause and Resume, saved with the layout) and the saved scans'
matches on the made-up candles, unchanged. Once the desk is signed in to the
engine it adds a part **In the engine**: the engine's uploaded strategies
running (1 of 4 running) and its scan alerts on (2 of 3 on), read every 30
seconds, and **Open Automation**.

## Where the data comes from

The window reads the engine on this computer through the desk's engine link
(see [The desk's link to the engine](RUST.md#the-desks-link-to-the-engine)),
signed in with the same session as Settings > System, every 30 seconds while it
is open and on **Refresh**:

- `GET /api/v1/strategies`: the uploaded strategies, each with its process
  state and why (running, stopped, crashed with its exit code, a process tree
  the engine could not read), its memory and how long it has run. The answer
  also carries each strategy's process id and log path; the desk does not read
  them. The route answers 503 when the engine runs no strategy runner.
- `GET /api/v1/strategies/<id>/logs?lines=100`: one strategy's log, read when
  **Show log** is pressed, split into time, level and message as the terminal
  split it. It answers 404 for a strategy the engine no longer holds.
- `GET /api/v1/backtest/strategies/running`: the strategies running inside the
  engine, with their lifecycle, exchange, ticks processed and whether one was
  set aside after a fault.
- `GET /api/v1/cron/jobs`: the scheduled jobs, each with its state, kind of
  schedule, last run, runs and failures.
- `GET /v1/scan-alerts`: the scan alerts, each with its conditions, universe,
  exchange, bar length, how often it runs, how long it stays quiet after a
  match, and when it last ran. It answers 503 when their store is not open.
- `GET /v1/audit/events?date=<day>&limit=50&offset=<n>`: one IST day's order
  and safety audit, 50 events a page, read when the Execution log tab is
  shown, a day is chosen or **Load more** is pressed. It needs the
  `admin.audit.read` scope; a session without it shows "This engine session
  may not read this part".

All six routes already existed and take the session the desk signs in with,
so the window needs no new route, scope or sign-in change in the engine. Every
request is a GET, sent once and never retried, with no body. The answers are
recorded from the real Flask handlers, with a real strategy runner holding two
uploaded strategies, a real scheduler with the built-in jobs, a real scan alert
store with three alerts, and stand-ins for what a recording cannot start (a
running and a crashed strategy process, and the in-process runners), into
`crates/view/tests/vectors/engine/automation_*.json` by
`scripts/record_view_vectors/engine_routes.py`, and the tests replay them. The
words and states are in `flinttrade_view::automation` and
`flinttrade_view::words::automation`.

**Demo.** With no engine session (Demo, signed out, engine not running,
session ended) the window says so in plain words, offers **Open System
settings** to sign in, and shows nothing read; it never makes a strategy, job
or alert up. Demo's example strategies and scan alerts stay in the widget.

**Orders.** Nothing in the window or the widget's engine part starts, stops,
pauses, resumes, arms or changes a strategy, a job, a trigger or an alert, and
nothing sends, changes or cancels an order. Live stays locked.

## The React screens are frozen

From this change on, the React Automate page and its sections, the Strategy
Monitor widget, the Conditional Triggers widget and the Alerts widget take
fixes only. New automation features go to the Automation window in `apps/desk`
(see the desk's [README](../apps/desk/README.md#automation)). The writes listed
as Later keep working there until they move into the desk, and the screens keep
working as they do until Phase 10 removes the React terminal.

## The native window

From the top:

| Part | What it shows |
|---|---|
| Title and Refresh | Reads again; the time it last read, in IST |
| Note | The window is read only: nothing here starts, stops, pauses or changes a strategy, a job or an alert, or sends an order |
| Figures | Strategies running, stopped by a fault, jobs on schedule, scan alerts on, in Indian grouping |
| Strategies: uploaded | Each strategy's name, its process in colour (Running, Stopped, Crashed, Not readable), why in plain words (It ended with code 1; the engine could not read its processes), its memory and time up while it runs (212.4 MB · Up 1 h 2 min), and **Show log**: each line's time, level (Info, Warning, Error) and message |
| Strategies: Strategy monitor | Each strategy running inside the engine: name and exchange, its lifecycle in colour (Active, Paused, Stopped by a fault), ticks processed (18,430 ticks), and a warning when it was set aside after a fault |
| Schedules | Each job by the terminal's name for it (Square-off warning, Post-market analysis, Scan alerts), its own description, On schedule, Paused or Off in colour, at set times or at an interval, last run in IST or Never run, runs and failures; the engine's housekeeping jobs hidden until **Show system jobs**, as the terminal hid them |
| Scan alerts | Each alert's name, On or Off, what it scans (Nifty 50 · NSE · Daily bars), each condition (RSI (period 14) above 70; RSI between 40 and 60), how often it runs and how long it stays quiet after a match, and when it last ran in IST or Not run yet |
| Execution log | One IST day's order and safety audit, newest first, as System words it: time, event and details; Previous day, Next day and Today; Showing 2 of 4, and **Load more** |
| Not in the desk yet | Uploading, starting, stopping and deleting a strategy; stopping a strategy running inside the engine; pausing and resuming a job; making and changing scan alerts; conditional triggers; price alerts; the post-market report; strategy schedules; the overnight optimisation |

## Inventory

| React screen | Feature | Call | Where it goes | Reason |
|---|---|---|---|---|
| Automate | A page of its own with a section list and status dots | Merge | The Automation window, with tabs in the same order | Engine, with an Automation widget |
| Automate | Sections shown by skill level (a beginner sees fewer) | Cut | Not rebuilt: every tab shows to everyone | The desk has one layout for every operator |
| Automate | The guided tour for beginners | Cut | Not rebuilt | The desk has no guided tours |
| Automate | Kill switch badge in the header | Merge | The Safety widget, which already shows it | Safety chain, kill switch: kept |
| Automate | Inline toast after an action | Merge | Not needed: the window takes no action; the desk's notices carry the rest | One notice centre |
| Schedules | Read the scheduled jobs | Keep | Schedules, read every 30 seconds and on Refresh | Engine |
| Schedules | Each job: name, description, kind of schedule, last run, runs and failures | Keep | Schedules: the terminal's names, last run in IST, runs and failures in Indian grouping | Engine |
| Schedules | Active, paused and off states | Keep | Schedules: On schedule, Paused, Off, in colour | Engine |
| Schedules | Show system jobs | Keep | Schedules: **Show system jobs** | Engine |
| Schedules | Pause and resume a job | Keep | Later: still in the terminal | A write that changes when jobs run; this step is read only |
| Schedules | Example jobs in Explore, with pausing turned off | Merge | The Automation widget's made-up strategies in Demo, and the window's empty state | Demo makes nothing up in the window |
| Monitors | Read the strategies running inside the engine, every 5 seconds | Keep | Strategies: Strategy monitor, every 30 seconds and on Refresh | Engine; the desk reads every engine panel on one 30-second beat |
| Monitors | Each strategy: name, exchange, state, ticks processed | Keep | Strategy monitor: name, exchange, lifecycle in colour, ticks in Indian grouping | Engine |
| Monitors | Quarantined strategies | Keep | Strategy monitor: the warning that it was set aside after a fault | Engine |
| Monitors | Stop a running strategy | Keep | Later: still in the terminal | A write that can leave orders open; this step is read only |
| Strategies | Read the uploaded strategies, with total, running and crashed | Keep | Strategies: uploaded, with the figures over the tabs | Engine |
| Strategies | Each strategy's process state and why | Keep | Strategies: uploaded, worded from the state and reason, with the exit code | Engine |
| Strategies | Memory and time up of a running strategy | Keep | Strategies: uploaded, 212.4 MB · Up 1 h 2 min | Engine |
| Strategies | Show a strategy's log, split into time, level and message | Keep | Strategies: **Show log**, the last 100 lines | Engine |
| Strategies | Upload a Python strategy | Keep | Later: still in the terminal | A write; uploaded code can place orders when started |
| Strategies | Start a strategy, with a confirmation | Keep | Later: still in the terminal | A write that can lead to orders |
| Strategies | Stop and delete a strategy | Keep | Later: still in the terminal | A write; this step is read only |
| Strategy Monitor widget | Uploaded strategies with a health roll-up and logs | Merge | The Automation window's Strategies tab, and the widget's In the engine part | One place for the engine's strategies |
| Strategy Monitor widget | Sample strategies when the engine is not connected | Cut | Not rebuilt: the window shows nothing read without a session | The desk never makes engine data up; Demo's examples stay in the Automation widget |
| Logs | Execution log: a day's order and safety audit, 50 events a page | Keep | Execution log, as System words the audit | Engine |
| Logs | Pick a day, Load more, Showing N of M | Keep | Execution log: Previous day, Next day, Today, **Load more**, Showing 2 of 4 | Engine |
| Logs | Columns: time, event, strategy, symbol, action, layer, verdict, reason | Merge | Execution log: time, event and one details column, as System shows the audit | One wording of the audit |
| Webhooks | Make, edit, test and delete webhooks, and their secrets | Cut | Not rebuilt | Webhooks are cut |
| Settings | Link to Risk and Safety | Merge | Settings > Risk and safety | One home for the safety settings |
| Settings | Link to Telegram | Cut | Not rebuilt | Telegram is cut |
| Conditional Triggers widget | List, place, change and cancel conditional triggers on a live broker | Keep | Later: still in the terminal | It arms orders on a live broker; this step is read only and Live stays locked |
| Alerts widget | Price alerts kept in the browser, checked against the last traded price | Keep | Later: still in the terminal | No engine route holds them; the desk's notices and scan alerts cover alerts for now |
| (no screen) | Scan alerts: saved scans that notify on new matches | Keep | Scan alerts tab, and the widget's In the engine part | Engine, with an Automation widget |
| (no screen) | Make, change, switch and delete a scan alert | Keep | Later: still in the terminal's routes | A write; this step is read only |
| (no screen) | The post-market report | Keep | Later | No route reads it yet |
| (no screen) | Strategy schedules: start and stop a strategy at set times | Keep | Later | A write that starts strategies; no React screen used it |
| (no screen) | Overnight strategy optimisation job | Keep | Later | Waits on an open owner decision; nothing of it is built |
| (no screen) | Anything that uses AI in automation | Cut | Not rebuilt here | AI Centre: Merge, Studio (Phase 8) |

## Counts

Rows in the table: 38. **Keep:** 25, of which 14 are built and 11 are
**Later** (pausing and resuming a job; stopping a strategy running inside the
engine; uploading, starting, and stopping or deleting a strategy; conditional
triggers; price alerts; making and changing scan alerts; the post-market
report; strategy schedules; the overnight optimisation). **Merge:** 7, all
built. **Cut:** 6, none rebuilt: skill-level sections and the guided tour,
because the desk has one layout and no tours; the Strategy Monitor's sample
strategies, because the desk never makes engine data up; webhooks and
Telegram, because the plan cuts them; and anything that uses AI, which goes to
the Studio.

The scan alert rows are marked "no screen" because no React screen reads
`/v1/scan-alerts`; the engine serves them and the desk's widget already showed
Demo's. Strategy schedules (`/api/v1/strategies/scheduled`) and the
post-market report have engine code but no React screen either.

## Open items

- **The overnight optimisation job.** It waits on an open owner decision. The
  Schedules tab shows it like any job when the engine registers it, by the
  terminal's name for it, and nothing more is built.
- **Price alerts.** The React Alerts widget keeps its alerts in the browser
  and checks them there, so no engine route holds them. Moving them needs an
  engine store or a desk-side one; scan alerts and the desk's notices cover
  alerting until then.
- **Conditional triggers.** They arm orders on a live broker, so they wait for
  Live and the broker work, whatever the screen.
- **The post-market report.** The engine writes it to its own store, and no
  route reads it yet.
- **The strategy runners' route.** The in-process runners are served under
  `/api/v1/backtest/`. The window reads it as the terminal's Monitors section
  did; if the backtest routes move, it needs a route of its own.
