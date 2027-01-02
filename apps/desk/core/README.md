# flinttrade-desk-core

The desk's logic with no window toolkit, so that the same code can serve a phone or a
web client later. `tests/no_ui.rs` reads the lock file and fails if GPUI, GPUI Kit or
NSH gets in through any dependency.

| Where | What |
|---|---|
| `engine/` | The link to the engine on this computer: requests, sign-in, the price stream, and starting the engine |
| `live/` | Live prices: which instruments to ask for, the prices and candles, and the thread that reads them |
| `order_gate.rs` | The one decision every order of the desk goes through |
| `practice_order.rs` | An order as the engine's route reads it |
| `pin/` | The PIN lock |
| `studio/` | The connection to Unsloth Studio |
| `*_view.rs` | What each widget shows |
| `chart_view.rs`, `plot_scale.rs` | The chart's zoom, drawings and scales |
| `settings.rs`, `watchlist.rs`, `basket.rs`, `instrument.rs` | What the desk keeps |
| `feed.rs` | A pretend market, for tests only |
| `sound.rs`, `voice.rs`, `tray.rs`, `logbook.rs`, `clock.rs` | The rest of the computer |

The feature `testing` opens the pretend market and recorded engine answers to the
desk's own tests. Never turn it on in a build that ships.

The models that run on GPUI's own threads, such as `PracticeDesk`, `EngineLink` and
`LiveFeed`, are still in `../desk`.
