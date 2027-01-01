//! FlintTrade's native desk without a UI toolkit.
//!
//! Everything here is plain Rust: no GPUI, GPUI Kit or NSH, so the same
//! logic can sit under the desk's GPUI Kit window today and under its NSH
//! screens on every platform later. `tests/no_ui.rs` fails the build if a
//! UI crate reaches this crate through any dependency.
//!
//! - [`engine`]: the loopback HTTP/1.1 link to the engine, its typed
//!   requests and the price stream.
//! - [`live`]: the engine's live prices: the instrument book, the prices
//!   and candles, the stream's thread and the day's first open interest.
//! - [`order_gate`]: the one decision every desk order goes through, and
//!   the account's journal, kill switch and MTM breaker.
//! - [`risk_limits`]: the engine's order limits as Settings changes them.
//! - [`results_moves`]: how far a share moved on its results days, and how
//!   far its options are priced to move.
//! - [`arbitrage`]: a share held with its own future sold, and the two
//!   orders that open or close one.
//! - [`live_check`]: the Live orders that need the person: no clear answer,
//!   or no stop at the exchange.
//! - [`automate`]: scan alerts, strategy schedules and jobs, as the
//!   Automation window changes them.
//! - [`practice_order`]: a Practice order as the engine's place route
//!   reads it.
//! - [`pin`]: FlintTrade's PIN lock, read from the workspace.
//! - The widgets' view models (`*_view`, the order ticket's
//!   [`ticket_view`] among them), the market model they read
//!   ([`market`], [`feed`], [`quotes`], [`analytics`], [`oi_book`],
//!   [`depth`]), the basket, the watchlists and the settings files.
//! - [`draft_view`]: asking a model for a draft of a strategy, and its answer.
//! - [`import_view`]: another platform's script turned into a strategy,
//!   and what became of each of its lines.
//! - [`studio`]: the connection to Unsloth Studio and its streams.
//! - [`signals`]: the adopted signal model's long, short and flat calls
//!   on the chart's candles, scored on this computer.
//! - [`voice`]: notices read aloud by the computer's own voice;
//! - [`sound`], [`tray`] and [`logbook`]: the alert sounds, the tray
//!   icon and the desk's log file.
//!
//! The desk (`flinttrade-desk`) re-exports these modules under their old
//! paths and keeps the GPUI glue: its models, tasks and windows. See
//! README.md for what is still to move.

pub mod ai_models;
pub mod analytics;
pub mod arbitrage;
pub mod automate;
pub mod basket;
pub mod basket_margin;
pub mod broker_works;
pub mod calc_pad;
pub mod cancel_order;
pub mod candles;
pub mod chain_rows;
pub mod chain_view;
pub mod charges;
pub mod chart_orders;
pub mod chart_tools;
pub mod chart_view;
pub mod clock;
pub mod close_position;
pub mod commodities;
pub mod contrast;
pub mod covered_call;
pub mod crypto;
pub mod dates;
pub mod depth;
pub mod depth_view;
pub mod draft_view;
pub mod engine;
pub mod exits;
pub mod feed;
pub mod first_run;
pub mod group_stops;
pub mod heatmap_view;
pub mod held_since;
pub mod helper;
pub mod import_view;
pub mod instrument;
pub mod kept_stops;
pub mod ladder;
pub mod learn_view;
pub mod live;
pub mod live_account;
pub mod live_check;
pub mod live_sheet;
pub mod logbook;
pub mod loss_exit;
pub mod market;
pub mod oi_book;
pub mod oi_readings;
pub mod oi_view;
pub mod open_now;
pub mod option_test;
pub mod order_gate;
pub mod orders_view;
pub mod overnight;
pub mod overnight_gap;
pub mod parts;
pub mod past_prices;
pub mod payoff_view;
pub mod pin;
pub mod plot_scale;
pub mod pnl_view;
pub mod pnl_words;
pub mod pomodoro;
pub mod portfolio_view;
pub mod position_exits;
pub mod position_greeks;
pub mod practice_order;
pub mod practice_sheet;
pub mod quotes;
pub mod ready;
pub mod rebalance;
pub mod replay;
pub mod results_moves;
pub mod risk_limits;
pub mod safety_view;
pub mod scan_view;
pub mod selling;
pub mod settings;
pub mod share;
pub mod share_find;
pub mod signals;
pub mod sound;
pub mod straddle_view;
pub mod strategy_edit;
pub mod strategy_run;
pub mod strategy_test;
pub mod strategy_view;
pub mod studio;
pub mod surface_view;
pub mod ticket_view;
pub mod tray;
pub mod underlying;
pub mod upkeep;
pub mod voice;
pub mod watch_view;
pub mod watchlist;

/// The Live lock stays shut: this desk cannot place a Live order.
pub const LIVE_OPEN: bool = false;
