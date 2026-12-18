//! Shared data types for the backtest engine.
//!
//! Defines the core `Tick`, `Signal`, and `BacktestResult` types used by all
//! strategies. The Python bindings (`flinttrade-backtest-py`) wrap them.
//! Prices, P&L and equity are exact decimals (see [`crate::money`]).

use flinttrade_core::Decimal;

// ---------------------------------------------------------------------------
// Tick — single price event
// ---------------------------------------------------------------------------

/// A single price tick with OHLCV fields.
///
/// Timestamps are Unix epoch **seconds** (i64). Strategies receive ticks
/// one at a time via `Strategy::on_tick`. Prices are exact decimals; the
/// volume is a count, not money.
#[derive(Clone, Debug)]
pub struct Tick {
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: f64,
}

impl Tick {
    pub fn new(
        timestamp: i64,
        open: Decimal,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: f64,
    ) -> Self {
        Tick {
            timestamp,
            open,
            high,
            low,
            close,
            volume,
        }
    }
}

// ---------------------------------------------------------------------------
// Signal — output of Strategy::on_tick
// ---------------------------------------------------------------------------

/// Trading signal produced by a strategy.
///
/// Positive `qty` means buy/long; negative `qty` means sell/short.
/// A `qty` of `0` with `close_position = true` exits the current position.
#[derive(Clone, Debug)]
pub struct Signal {
    /// Symbol this signal applies to (e.g. "NIFTY", "RELIANCE").
    pub symbol: String,
    /// Signed quantity. Positive = buy; negative = sell.
    pub qty: f64,
    /// Price hint (zero = use market).
    pub price: Decimal,
    /// If true, flatten the current position before applying `qty`.
    pub close_position: bool,
}

impl Signal {
    pub fn new(symbol: String, qty: f64, price: Decimal, close_position: bool) -> Self {
        Signal {
            symbol,
            qty,
            price,
            close_position,
        }
    }
}

// ---------------------------------------------------------------------------
// BacktestResult — full run output
// ---------------------------------------------------------------------------

/// Outcome of a complete strategy backtest run.
#[derive(Clone, Debug)]
pub struct BacktestResult {
    /// Strategy identifier supplied at construction time.
    pub strategy_name: String,
    /// Final net P&L (INR), exact.
    pub total_pnl: Decimal,
    /// Annualised Sharpe ratio (252 trading-day basis).
    pub sharpe_ratio: f64,
    /// Annualised Sortino ratio.
    pub sortino_ratio: f64,
    /// Maximum peak-to-trough drawdown as a fraction (0–1).
    pub max_drawdown: f64,
    /// Fraction of profitable trades (0–1).
    pub win_rate: f64,
    /// Total completed trades.
    pub total_trades: usize,
    /// Capital at each bar, exact.
    pub equity_curve: Vec<Decimal>,
    /// Omega ratio (gains / losses above the 0-return threshold).
    pub omega_ratio: f64,
    /// System Quality Number (Van Tharp).
    pub sqn: f64,
    /// Payoff ratio (avg_win / avg_loss).
    pub payoff_ratio: f64,
    /// Recovery factor (net_profit / max_drawdown_absolute).
    pub recovery_factor: f64,
    /// Max consecutive winning trades.
    pub max_consecutive_wins: usize,
    /// Max consecutive losing trades.
    pub max_consecutive_losses: usize,
    /// Average win / average loss (count ratio, not monetary).
    pub avg_win_loss_ratio: f64,
}
