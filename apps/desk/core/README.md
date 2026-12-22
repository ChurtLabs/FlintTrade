# flinttrade-desk-core

The native desk's logic with no UI toolkit: plain Rust that the desk's NSH
screens and its GPUI Kit windows use today, and that the same screens can use
on other platforms later. It depends on no GPUI (Zed's or GPUI Fast), GPUI Kit
or NSH crate; `tests/no_ui.rs` walks `apps/desk/Cargo.lock` from this crate
and fails if one reaches it through any dependency, on any platform or
feature.

## What is here

- `engine/`: the loopback HTTP/1.1 link to the engine (`http`), its typed
  requests (`client`), the price stream (`stream`), and what the link's
  state, sign-in note and readers are (`LinkState`, `SignInNote`, `Reader`).
- `live/`: the engine's live prices: the instrument book, the prices and
  candles, the prices thread (`source::run`), the day's first open
  interest, and the thread's engine side (`EngineReads`).
- `order_gate.rs`: the one decision every desk order goes through
  (`order_gate`), the account's journal, kill switch and MTM breaker, and
  the Practice ticket for an order (`ticket_for`).
- `practice_order.rs`: a Practice order as the engine's place route reads it.
- `pin/`: FlintTrade's PIN lock, read from the workspace.
- The widgets' view models (`chain_view`, `oi_view`, `straddle_view`,
  `depth_view`, `payoff_view`, `strategy_view`, `heatmap_view`,
  `watch_view`, `scan_view`, `news_view`, `orders_view`, `safety_view`,
  `ticket_view`, `practice_sheet`), the calculator's keys (`calc_pad`),
  the pomodoro timer's rules (`pomodoro`) and the market model they read
  (`market`, `quotes`, `analytics`, `oi_book`, `depth`, `pnl_words`).
- `feed.rs`: the tick simulator. Test data only: nothing in the shipped
  desk builds a `Feed`.
- `instrument.rs`, `basket.rs`, `watchlist.rs`, `settings.rs`: the
  instruments and link colours, the basket, the watchlists and scans, and
  the desk's settings files.
- `chart_view.rs`: the candle chart with no UI: its zoom, pan, tool,
  drawings and pointer, how candles and prices map to its area, which
  candles show, the price grid, the time labels and the crosshair's
  readout, which the NSH chart screens are drawn from.
- `plot_scale.rs`: the small plots' scaling (round ticks, spans, slots),
  which the NSH screens' plots use (and `flinttrade-ui`'s own plots, which no
  window draws any more).
- `chain_view.rs` also holds the option chain's table columns and their
  words, the smile's strike labels and the heatmap's headings, which the
  NSH chain screen is worded from.
- `candles.rs`, `chain_rows.rs`, `contrast.rs`: the chart's candles, the
  chain's rows as the analytics and the test market make them, and text
  colour by contrast.
- `studio/`: the connection to Unsloth Studio (`net`) and its streams
  (`stream`).
- `sound.rs`, `tray.rs`, `logbook.rs`, `clock.rs`: the alert sounds, the
  tray icon, the desk's log file and the wall clock.

Money stays an exact `Decimal` throughout; the chart's `f64` candles are
made only where it draws them.

The desk (`flinttrade-desk`) re-exports each module under its old path
(`crate::live`, `crate::order_gate` and so on) and keeps the GPUI glue
beside it: `LinkBus`, `BasketStore`, `WatchStore`, `EngineLink`,
`LiveFeed`, `StudioRunner`, the order gate's `submit` and its notices, and
the dock layout file.

## Features

- `testing`: the test market (`Feed::test_market`) and the recorded engine
  answer (`live::book::testing::engine_answer`) for the desk's own tests.
  The desk turns it on in its dev-dependencies only, never in a build it
  ships.

## Still to move

These desk modules mix logic with GPUI glue and stay in `flinttrade-desk`
for now:

- `practice.rs` (`PracticeDesk`): the mode choice and the Practice reads.
- `studio/mod.rs`, `studio/chat.rs`, `studio/train.rs`: the runner, chat
  and training models; their request and answer handling is pure.
- `engine/mod.rs` (`EngineLink`) and `live/mod.rs` (`LiveFeed`,
  `desk_shows`, the notices): the models that run the link and the prices
  thread.
- `notices.rs`, `layouts.rs`, `look.rs`, `options.rs`, `stats.rs`,
  `automation_view.rs` and the windows' view models.

## Notes for what comes next

- **A runtime-neutral service.** The GPUI models above each hold state,
  spawn work on GPUI's executors and notify observers. The next step is
  one service in this crate that owns that state (engine link, prices,
  Practice, account) and runs on a plain thread or executor, with the GPUI
  models and the NSH screens both as thin observers of it.
- **A transport trait.** `engine::http` and `studio::net` are blocking
  `std::net` transports. Behind a small trait (send a request, read an
  answer or a stream) the same client could run over the phone's or the
  web build's own transport, and tests could swap in a fake without a
  loopback listener.
- **Channels.** The prices thread hands events to the desk over
  `async_channel` in the desk's `ThreadPilot`. With the service above, the
  channel becomes the service's, and `ThreadPilot` moves here.
