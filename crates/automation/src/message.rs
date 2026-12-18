//! The texts the automation jobs send to the notification sink (today the
//! Telegram bot), in Telegram's Markdown.
//!
//! Amounts are whole rupees through the en-IN formatter
//! (`flinttrade_view::en_in`): Indian grouping (`+12,34,567`), rounded half
//! away from zero, with the sign shown except on zero. An amount that is not
//! finite keeps Python's `+nan`, `+inf` and `-inf`; one past a decimal's
//! range is written from the float's exact whole digits.

use flinttrade_core::journal::money;
use flinttrade_view::en_in;

use crate::report::win_rate;

/// The warning the square-off job sends.
pub const SQUARE_OFF_WARNING: &str = "⚠️ 10 minutes to square off open positions";

/// What a failed health check reports when the broker gave no error text.
pub const NO_RESPONSE: &str = "no response";

/// The health check's failure text: the broker ping failed at `hour:minute`
/// IST with `error` (`no response` when empty).
#[must_use]
pub fn health_check_failed(hour: u8, minute: u8, error: &str) -> String {
    let error = if error.is_empty() { NO_RESPONSE } else { error };
    format!(
        "🔴 *Health Check Failed*\nbroker ping failed at {hour:02}:{minute:02} IST\nError: {error}"
    )
}

/// An amount in whole rupees with its sign: `+1,50,000`, `-51`, `0`.
#[must_use]
pub fn amount(value: f64) -> String {
    if value.is_nan() {
        return if value.is_sign_negative() {
            "-nan"
        } else {
            "+nan"
        }
        .to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "+inf" } else { "-inf" }.to_owned();
    }
    if let Some(exact) = money::exact(value) {
        return en_in::signed(exact, 0);
    }
    // Past a decimal's range: the float's exact whole digits.
    let digits = format!("{:.0}", value.abs());
    let sign = if value < 0.0 { '-' } else { '+' };
    format!("{sign}{}", en_in::group(&digits))
}

/// A percentage to whole percent, as the en-IN formatter rounds it.
#[must_use]
pub fn whole_percent(value: f64) -> String {
    money::exact(value).map_or_else(|| format!("{value:.0}"), |exact| en_in::number(exact, 0))
}

/// A trade named in the report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NamedTrade<'a> {
    /// Its symbol.
    pub symbol: &'a str,
    /// Its P&L.
    pub pnl: f64,
}

/// A strategy line of the report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrategyLine<'a> {
    /// The strategy.
    pub strategy: &'a str,
    /// Its net P&L.
    pub net_pnl: f64,
    /// Its trades.
    pub total_trades: i64,
    /// Its winning trades.
    pub winning_trades: i64,
}

/// The daily report as the text shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct DailyReport<'a> {
    /// The report's date as it reads.
    pub report_date: &'a str,
    /// Scored trades.
    pub total_trades: i64,
    /// Winning trades.
    pub winning_trades: i64,
    /// Losing trades.
    pub losing_trades: i64,
    /// Gross P&L.
    pub gross_pnl: f64,
    /// Net P&L.
    pub net_pnl: f64,
    /// The best trade, if any.
    pub best: Option<NamedTrade<'a>>,
    /// The worst trade, if any.
    pub worst: Option<NamedTrade<'a>>,
    /// The strategy breakdown.
    pub breakdown: Vec<StrategyLine<'a>>,
    /// An analysis to append, when not empty.
    pub analysis: &'a str,
}

fn mark(net: f64) -> &'static str {
    if net >= 0.0 { "🟢" } else { "🔴" }
}

/// The post-market report's text.
#[must_use]
pub fn daily_report(report: &DailyReport<'_>) -> String {
    let mut lines = vec![
        format!(
            "*Daily Report — {}* {}",
            report.report_date,
            mark(report.net_pnl)
        ),
        String::new(),
        format!("Total Trades: {}", report.total_trades),
        format!(
            "Win Rate: {}%  ({}W / {}L)",
            whole_percent(win_rate(report.winning_trades, report.total_trades)),
            report.winning_trades,
            report.losing_trades
        ),
        format!("Gross P&L: {}", amount(report.gross_pnl)),
        format!("Net P&L: {}", amount(report.net_pnl)),
    ];
    if let Some(best) = report.best {
        lines.push(format!("Best: {} {}", best.symbol, amount(best.pnl)));
    }
    if let Some(worst) = report.worst {
        lines.push(format!("Worst: {} {}", worst.symbol, amount(worst.pnl)));
    }
    if !report.breakdown.is_empty() {
        lines.push(String::new());
        lines.push("*Strategy Breakdown:*".to_owned());
        for line in &report.breakdown {
            lines.push(format!(
                "  {} {}: {} ({} trades, {}% win)",
                mark(line.net_pnl),
                line.strategy,
                amount(line.net_pnl),
                line.total_trades,
                whole_percent(win_rate(line.winning_trades, line.total_trades)),
            ));
        }
    }
    if !report.analysis.is_empty() {
        lines.push(String::new());
        lines.push("*AI Analysis:*".to_owned());
        lines.push(report.analysis.to_owned());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_en_in() {
        assert_eq!(amount(150_000.0), "+1,50,000");
        assert_eq!(amount(-1_500_000.0), "-15,00,000");
        assert_eq!(amount(2.5), "+3");
        assert_eq!(amount(-0.4), "0");
        assert_eq!(amount(f64::NAN), "+nan");
        let huge = amount(1e30);
        assert!(huge.starts_with("+10,00,00,"), "{huge}");
        assert!(
            huge.ends_with(",838,656") || huge.ends_with(",38,656"),
            "{huge}"
        );
    }
}
