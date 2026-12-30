//! The order check as the engine's observe-only shadow asks for it.
//!
//! Before Live trading moves to Rust, the engine runs [`check_order`]
//! beside its own `SafetySystem.check_order` on every order and records
//! where the two disagree. The Python side sends one JSON [`Request`] that
//! holds exactly what its own check read (the stored configuration, the kill
//! switch and the L4 state as they stood just before its check, the order's
//! fields as text and the portfolio numbers) and gets back an [`Answer`]:
//! each layer's code, the first refusal and what L4 would have stored.
//!
//! Nothing here changes any state: the L4 change comes back as a value and
//! the shadow never stores it. Money arrives as JSON numbers or decimal
//! text and is read exactly, as the money wire reads it.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use super::{
    CheckError, MarketContext, OrderCheck, OrderCheckInputs, OrderFields, PositionFields,
    SafetyConfig, check_order, daily, kill,
};
use crate::ist::IstDateTime;
use crate::journal::money::wire;
use crate::session::Calendar;

/// The kill switch as it stood before the engine's check.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KillState {
    /// Whether it is latched.
    pub active: bool,
    /// Why, as held.
    #[serde(default)]
    pub reason: String,
}

/// An order's fields as the engine's `Order` model holds them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderText {
    /// The exchange code.
    pub exchange: String,
    /// The contract symbol.
    pub symbol: String,
    /// BUY or SELL.
    pub action: String,
    /// The product.
    pub product: String,
    /// MARKET, LIMIT, SL or SL-M.
    pub pricetype: String,
    /// The quantity, as text.
    pub quantity: String,
    /// The limit price, as text.
    pub price: String,
    /// An advanced order's second-leg quantity.
    #[serde(default)]
    pub quantity1: Option<String>,
    /// The validity, when given.
    #[serde(default)]
    pub validity: Option<String>,
}

/// One open position.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionText {
    /// The contract symbol.
    pub symbol: String,
    /// The exchange code.
    pub exchange: String,
    /// The product.
    pub product: String,
    /// The signed net quantity, as text.
    pub quantity: String,
}

/// What the L4 store held for the selector and day before the check.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DailyStateText {
    /// Nothing yet.
    Missing,
    /// The store could not be read.
    Unavailable,
    /// The day's state.
    Present {
        /// The frozen opening capital.
        #[serde(with = "wire")]
        opening_risk_capital: Decimal,
        /// The pause latch.
        paused: bool,
        /// The hard-stop latch.
        killed: bool,
    },
}

/// Everything one shadowed check reads.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The stored safety configuration, as `SafetyConfig.to_mapping()`.
    pub config: Value,
    /// The kill switch.
    pub kill: KillState,
    /// The order.
    pub order: OrderText,
    /// The account selector (`adapter_id:account_id`).
    pub selector: String,
    /// The last traded price, when known.
    #[serde(default, with = "wire::option")]
    pub ltp: Option<Decimal>,
    /// The open positions.
    pub positions: Vec<PositionText>,
    /// Margin in use.
    #[serde(with = "wire")]
    pub used_margin: Decimal,
    /// The account balance.
    #[serde(with = "wire")]
    pub total_balance: Decimal,
    /// The net delta.
    pub net_delta: f64,
    /// The net vega.
    pub net_vega: f64,
    /// The day's P&L; absent or null when it is not a finite number.
    #[serde(default, with = "wire::option")]
    pub daily_pnl: Option<Decimal>,
    /// The opening capital seen now; absent or null when not a number.
    #[serde(default, with = "wire::option")]
    pub starting_capital: Option<Decimal>,
    /// The L4 store's state.
    pub daily_state: DailyStateText,
    /// Whether an L4 latch could not be stored earlier this session.
    #[serde(default)]
    pub daily_latch_faulted: bool,
    /// The instant checked, as RFC 3339 text.
    pub at: String,
    /// The expiry dates the caller gave, as ISO dates.
    #[serde(default)]
    pub expiry_calendar: Option<Vec<String>>,
}

/// One layer's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayerAnswer {
    /// The layer's code (`L5_KILL`, ...).
    pub layer: &'static str,
    /// Whether it passed.
    pub passed: bool,
    /// The refusal's code, when it refused.
    pub code: Option<&'static str>,
}

/// What L4 would have asked the caller to store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectAnswer {
    /// The opening capital to freeze, as decimal text.
    pub freeze: Option<String>,
    /// `pause` or `hard_stop`.
    pub latch: Option<&'static str>,
}

/// The Rust check's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Answer {
    /// Whether every layer run passed and no input was unreadable.
    pub passed: bool,
    /// One answer per layer run, in order.
    pub results: Vec<LayerAnswer>,
    /// The first refusal, when there is one.
    pub refusal: Option<LayerAnswer>,
    /// The input L1 could not read (`quantity_not_integer`,
    /// `price_not_number`), where the engine raises.
    pub input_error: Option<&'static str>,
    /// What L4 would have stored.
    pub daily_effect: EffectAnswer,
}

/// Why a request could not be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The text is not a request.
    Malformed,
    /// The stored configuration is refused, with the configuration's code.
    Config(&'static str),
    /// The instant is not RFC 3339 text.
    Instant,
    /// An expiry date is not an ISO date.
    ExpiryDate,
}

impl RequestError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Malformed => "malformed_request",
            Self::Config(_) => "config_refused",
            Self::Instant => "invalid_instant",
            Self::ExpiryDate => "invalid_expiry_date",
        }
    }
}

fn effect(effect: daily::Effect) -> EffectAnswer {
    EffectAnswer {
        freeze: effect.freeze.map(|capital| capital.normalize().to_string()),
        latch: effect.latch.map(|latch| match latch {
            daily::Latch::Pause => "pause",
            daily::Latch::HardStop => "hard_stop",
        }),
    }
}

fn answer(check: Result<OrderCheck, CheckError>) -> Answer {
    match check {
        Ok(check) => {
            let results: Vec<LayerAnswer> = check
                .results
                .iter()
                .map(|result| LayerAnswer {
                    layer: result.layer.code(),
                    passed: result.passed(),
                    code: result.refusal.as_ref().map(super::Refusal::code),
                })
                .collect();
            let refusal = results.iter().find(|result| !result.passed).cloned();
            Answer {
                passed: refusal.is_none(),
                results,
                refusal,
                input_error: None,
                daily_effect: effect(check.daily_effect),
            }
        }
        Err(error) => Answer {
            passed: false,
            results: Vec::new(),
            refusal: None,
            input_error: Some(error.input.code()),
            daily_effect: effect(error.daily_effect),
        },
    }
}

/// Reads a request's JSON text.
///
/// # Errors
///
/// [`RequestError::Malformed`] when the text is not a request.
pub fn parse(text: &str) -> Result<Request, RequestError> {
    serde_json::from_str(text).map_err(|_| RequestError::Malformed)
}

/// Runs [`check_order`] on one request against `calendar`.
///
/// # Errors
///
/// [`RequestError`] when the configuration, the instant or an expiry date
/// cannot be read. A quantity or price L1 cannot read is an answer, not an
/// error.
pub fn run(request: &Request, calendar: &Calendar) -> Result<Answer, RequestError> {
    let config = SafetyConfig::from_json(&request.config)
        .map_err(|error| RequestError::Config(error.code()))?;
    let at = OffsetDateTime::parse(&request.at, &Rfc3339).map_err(|_| RequestError::Instant)?;
    let expiry: Option<Vec<Date>> = request
        .expiry_calendar
        .as_ref()
        .map(|days| {
            days.iter()
                .map(|day| {
                    Date::parse(day, format_description!("[year]-[month]-[day]"))
                        .map_err(|_| RequestError::ExpiryDate)
                })
                .collect()
        })
        .transpose()?;

    let mut switch = kill::KillSwitch::new();
    if request.kill.active {
        switch.activate(request.kill.reason.clone());
    }
    let order = OrderFields {
        exchange: &request.order.exchange,
        symbol: &request.order.symbol,
        action: &request.order.action,
        product: &request.order.product,
        price_type: &request.order.pricetype,
        quantity: &request.order.quantity,
        price: &request.order.price,
        // The engine does not send it and its rule does not read it.
        trigger_price: None,
        quantity1: request.order.quantity1.as_deref(),
        validity: request.order.validity.as_deref(),
    };
    let positions: Vec<PositionFields<'_>> = request
        .positions
        .iter()
        .map(|position| PositionFields {
            symbol: &position.symbol,
            exchange: &position.exchange,
            product: &position.product,
            quantity: &position.quantity,
        })
        .collect();
    let daily_state = match &request.daily_state {
        DailyStateText::Missing => daily::StoredState::Missing,
        DailyStateText::Unavailable => daily::StoredState::Unavailable,
        DailyStateText::Present {
            opening_risk_capital,
            paused,
            killed,
        } => daily::StoredState::Present(daily::State {
            opening_risk_capital: *opening_risk_capital,
            paused: *paused,
            killed: *killed,
        }),
    };
    let inputs = OrderCheckInputs {
        price_guard: super::order::PriceGuard::EitherSide,
        selector: &request.selector,
        ltp: request.ltp,
        positions: &positions,
        waiting: 0,
        used_margin: request.used_margin,
        total_balance: request.total_balance,
        net_delta: request.net_delta,
        net_vega: request.net_vega,
        daily_pnl: request.daily_pnl,
        starting_capital: request.starting_capital,
        daily_state,
        daily_latch_faulted: request.daily_latch_faulted,
        market: MarketContext {
            calendar,
            at: IstDateTime::from_offset(at),
            expiry_calendar: expiry.as_deref(),
            risk_increasing: true,
        },
    };
    Ok(answer(check_order(&config, &switch, &order, &inputs)))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{RequestError, parse, run};
    use crate::session::Calendar;

    fn config() -> Value {
        json!({
            "price_deviation_pct": 5.0,
            "qty_limits": {"NSE": 100_000, "NFO": 1800},
            "max_positions": 5,
            "max_margin_pct": 60.0,
            "max_net_delta": 500.0,
            "max_net_vega": 10_000.0,
            "pnl_pause_pct": 3.0,
            "pnl_kill_pct": 15.0,
            "check_market_hours": false,
        })
    }

    fn request(overrides: &[(&str, Value)]) -> String {
        let mut base = json!({
            "config": config(),
            "kill": {"active": false, "reason": ""},
            "order": {
                "exchange": "NSE", "symbol": "SBIN", "action": "BUY", "product": "MIS",
                "pricetype": "LIMIT", "quantity": "10", "price": "800.5",
            },
            "selector": "dhan:main",
            "ltp": 800.0,
            "positions": [],
            "used_margin": 0.0,
            "total_balance": 100_000.0,
            "net_delta": 0.0,
            "net_vega": 0.0,
            "daily_pnl": 0.0,
            "starting_capital": 100_000.0,
            "daily_state": {"kind": "missing"},
            "at": "2026-12-21T10:30:00+05:30",
        });
        for (key, value) in overrides {
            base[*key] = value.clone();
        }
        base.to_string()
    }

    fn check(text: &str) -> super::Answer {
        let request = parse(text).expect("request");
        run(&request, &Calendar::default()).expect("answer")
    }

    #[test]
    fn a_clean_order_passes_every_layer_and_freezes_the_capital() {
        let answer = check(&request(&[]));
        assert!(answer.passed);
        let layers: Vec<&str> = answer.results.iter().map(|r| r.layer).collect();
        assert_eq!(
            layers,
            [
                "L5_KILL",
                "L4_PNL",
                "L1_ORDER",
                "L2_POSITION",
                "L3_PORTFOLIO"
            ]
        );
        assert_eq!(answer.refusal, None);
        assert_eq!(answer.daily_effect.freeze.as_deref(), Some("100000"));
        assert_eq!(answer.daily_effect.latch, None);
    }

    #[test]
    fn the_first_refusal_is_reported_with_its_layer_and_code() {
        let answer = check(&request(&[(
            "kill",
            json!({"active": true, "reason": "manual"}),
        )]));
        assert!(!answer.passed);
        let refusal = answer.refusal.expect("refusal");
        assert_eq!(
            (refusal.layer, refusal.code),
            ("L5_KILL", Some("kill_switch_active"))
        );
        assert_eq!(answer.results.len(), 1);

        let answer = check(&request(&[("daily_pnl", json!(-3000.0))]));
        let refusal = answer.refusal.expect("refusal");
        assert_eq!(
            (refusal.layer, refusal.code),
            ("L4_PNL", Some("daily_loss_pause"))
        );
        assert_eq!(answer.daily_effect.latch, Some("pause"));

        let present = json!({"kind": "present", "opening_risk_capital": "100000", "paused": false, "killed": true});
        let answer = check(&request(&[("daily_state", present)]));
        assert_eq!(
            answer.refusal.expect("refusal").code,
            Some("daily_loss_hard_stop_active")
        );
        assert_eq!(answer.daily_effect.freeze, None);

        let answer = check(&request(&[("ltp", json!(700.0))]));
        assert_eq!(
            answer.refusal.expect("refusal").code,
            Some("price_outside_band")
        );
    }

    #[test]
    fn an_unreadable_quantity_is_an_answer_that_keeps_l4s_change() {
        let mut order = json!({
            "exchange": "NSE", "symbol": "SBIN", "action": "BUY", "product": "MIS",
            "pricetype": "MARKET", "quantity": "10.5", "price": "0",
        });
        let answer = check(&request(&[("order", order.clone())]));
        assert!(!answer.passed);
        assert_eq!(answer.input_error, Some("quantity_not_integer"));
        assert_eq!(answer.daily_effect.freeze.as_deref(), Some("100000"));
        order["quantity"] = json!("10");
        assert!(check(&request(&[("order", order)])).passed);
    }

    #[test]
    fn requests_that_cannot_be_read_are_refused_with_a_code() {
        assert_eq!(parse("{}").map(|_| ()), Err(RequestError::Malformed));
        assert_eq!(
            parse(&request(&[("surprise", json!(1))])).map(|_| ()),
            Err(RequestError::Malformed)
        );
        let bad_config =
            parse(&request(&[("config", json!({"max_positions": 5}))])).expect("parse");
        assert_eq!(
            run(&bad_config, &Calendar::default()).map(|_| ()),
            Err(RequestError::Config("fields"))
        );
        let bad_at = parse(&request(&[("at", json!("10:30"))])).expect("parse");
        assert_eq!(
            run(&bad_at, &Calendar::default())
                .map(|_| ())
                .map_err(|e| e.code()),
            Err("invalid_instant")
        );
    }
}
