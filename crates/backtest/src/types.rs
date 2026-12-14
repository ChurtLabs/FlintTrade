//! Shared data types for the backtest engine.
//!
//! Defines the core `Tick`, `Signal`, and `BacktestResult` types used by all
//! strategies. The Python bindings (`flinttrade-backtest-py`) wrap them.

// ---------------------------------------------------------------------------
// Tick — single price event
// ---------------------------------------------------------------------------

/// A single price tick with OHLCV fields.
///
/// Timestamps are Unix epoch **seconds** (i64). Strategies receive ticks
/// one at a time via `Strategy::on_tick`.
#[derive(Clone, Debug)]
pub struct Tick {
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl Tick {
    pub fn new(timestamp: i64, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Self {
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
    /// Price hint (0.0 = use market).
    pub price: f64,
    /// If true, flatten the current position before applying `qty`.
    pub close_position: bool,
}

impl Signal {
    pub fn new(symbol: String, qty: f64, price: f64, close_position: bool) -> Self {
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
    /// Final net P&L (INR).
    pub total_pnl: f64,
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
    /// Capital at each bar.
    pub equity_curve: Vec<f64>,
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
