//! The order tools an AI agent calls: `place_order`, `modify_order`,
//! `cancel_order`, `get_positions` and `get_orders`.
//!
//! [`tool_specs`] gives each tool's name, words and JSON schema for the
//! model. [`call_tool`] runs one call and answers a [`ToolResult`] the model
//! can read, with what the caller must store beside it ([`ToolOutcome`]).
//!
//! A write runs every step, in this order, and stops at the first refusal:
//!
//! 1. **Arguments**: read again whatever the schema said; prices are
//!    decimal text, lots a whole number.
//! 2. **The AI policy** ([`AiOrderPolicy`]): off by default, bound to the
//!    AI's actor type and intent source, its instruments, products, lot
//!    limit, orders per symbol and its daily loss limit (half the account's
//!    cap).
//! 3. **Admission**: for a place or a modify the five safety layers (kill
//!    switch, daily P&L, the order's fields, positions, Greeks) and the
//!    gate; for a cancel the kill switch and the gate. The gate signs the
//!    AI's actor type and intent source.
//! 4. **The router** ([`WriteRouter`]): the gate check that spends the
//!    context once, the Practice refusal, the Live LIMIT-with-band rule, the
//!    order rules and budget, the exit cap, the algo tag and the rate cap,
//!    then the write.
//!
//! Each step's output is the only input the next takes: the policy makes the
//! cleared order, only a cleared order is admitted, and only an admitted
//! order's context reaches the router. There is no other way to a write in
//! this module. The reads are answered only while AI orders are on and the
//! request is the AI's.
//!
//! Nothing here calls a model or reaches a network: the caller supplies the
//! broker, the book and every clock and secret.

mod args;
mod specs;

use std::future::Future;

use flinttrade_core::ai_orders::{
    AI_STRATEGY_TAG, AiAdmission, AiAdmissionRefusal, AiFacts, AiGate, AiOrderPolicy, AiRefusal,
    AiSource, account_daily_loss_cap,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::gate::{
    AdmissionRefusal, Boundary, GateOrder, GateSecret, Minting, RequestIdentity,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::MtmLatches;
use flinttrade_core::safety::{OrderCheckInputs, SafetyConfig, daily};
use rust_decimal::Decimal;
use serde_json::{Value, json};

pub use specs::{
    CANCEL_ORDER, GET_ORDERS, GET_POSITIONS, MODIFY_ORDER, PLACE_ORDER, TOOL_NAMES, ToolSpec,
    tool_specs,
};

use crate::broker::Broker;
use crate::router::{AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter};

/// A read the book could not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadFailed;

/// What the caller knows about instruments, the AI's day and the account's
/// books. The reads answer rows already normalised for the model.
pub trait AiBook {
    /// The contract's lot size in units, from the instrument master.
    fn lot_size(&self, exchange: &str, symbol: &str) -> Option<u64>;

    /// The contract's last traded price.
    fn last_price(&self, exchange: &str, symbol: &str) -> Option<Decimal>;

    /// New AI orders for the contract already placed today.
    fn ai_orders_today(&self, exchange: &str, symbol: &str) -> u64;

    /// The P&L of the AI's own orders today.
    fn ai_day_pnl(&self) -> Option<Decimal>;

    /// The account's open positions.
    fn positions(&self) -> impl Future<Output = Result<Value, ReadFailed>>;

    /// The account's orders today.
    fn orders(&self) -> impl Future<Output = Result<Value, ReadFailed>>;
}

/// Everything one call is checked against: the policy and its AI, the
/// account's safety settings and state, the request and where it goes, and
/// the process's secret, lease, random gate bytes and clocks.
#[derive(Debug, Clone)]
pub struct AiDesk<'a> {
    /// The AI policy.
    pub policy: &'a AiOrderPolicy,
    /// The AI the call comes from.
    pub source: AiSource,
    /// The account's L1 to L4 settings.
    pub safety: &'a SafetyConfig,
    /// The kill switch.
    pub kill_switch: &'a KillSwitch,
    /// Which actors may write to which account; the router checks it
    /// before any write.
    pub acls: &'a AccountAcls,
    /// The MTM circuit breaker's per-account latches, read by the router
    /// before any write.
    pub mtm: &'a MtmLatches,
    /// The MTM circuit breaker's loss limit for the account (negative).
    pub mtm_loss_limit: Decimal,
    /// The five layers' inputs; the last price is replaced by the book's
    /// for the order's contract.
    pub inputs: OrderCheckInputs<'a>,
    /// The request's verified identity.
    pub request: &'a RequestIdentity,
    /// The adapter the write goes to.
    pub adapter_id: &'a str,
    /// The account within it.
    pub account_id: &'a str,
    /// The gate secret.
    pub secret: &'a GateSecret,
    /// The backend's incarnation once its lease is proven.
    pub backend_incarnation: Option<&'a str>,
    /// Fresh random bytes for this call's gate id.
    pub gate_bytes: [u8; 18],
    /// Now.
    pub now: IstDateTime,
    /// Monotonic seconds, for the router's guards.
    pub monotonic: Decimal,
}

/// The step that refused a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// No such tool.
    Tool,
    /// The arguments.
    Arguments,
    /// The AI policy.
    Policy,
    /// One of the five safety layers.
    Safety,
    /// The order gate.
    Gate,
    /// The broker router or the broker.
    Router,
    /// A read.
    Read,
}

impl Step {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Arguments => "arguments",
            Self::Policy => "policy",
            Self::Safety => "safety",
            Self::Gate => "gate",
            Self::Router => "router",
            Self::Read => "read",
        }
    }
}

/// What a call answers the model.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolResult {
    /// The call did what it asked.
    Done {
        /// The tool.
        tool: &'static str,
        /// What came of it.
        data: Value,
    },
    /// A step refused it.
    Refused {
        /// The tool, or `unknown` for an unknown tool.
        tool: &'static str,
        /// The step.
        step: Step,
        /// The step's stable code.
        code: &'static str,
        /// Numbers the refusal was decided on, when it has any.
        detail: Value,
        /// The write may have reached the broker: check the order book
        /// before anything else for this contract.
        outcome_unknown: bool,
    },
}

impl ToolResult {
    /// The result as JSON for the model. A refusal is never safe to retry
    /// as it stands.
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            Self::Done { tool, data } => json!({"status": "ok", "tool": tool, "data": data}),
            Self::Refused {
                tool,
                step,
                code,
                detail,
                outcome_unknown,
            } => json!({
                "status": "refused",
                "tool": tool,
                "step": step.code(),
                "code": code,
                "detail": detail,
                "outcome_unknown": outcome_unknown,
                "retry_safe": false,
            }),
        }
    }

    /// The refusal's code, when it is one.
    #[must_use]
    pub const fn refusal_code(&self) -> Option<&'static str> {
        match self {
            Self::Done { .. } => None,
            Self::Refused { code, .. } => Some(code),
        }
    }

    /// The refusal's step, when it is one.
    #[must_use]
    pub const fn refusal_step(&self) -> Option<Step> {
        match self {
            Self::Done { .. } => None,
            Self::Refused { step, .. } => Some(*step),
        }
    }
}

/// A call's result and what the caller must store.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    /// What the model is answered.
    pub result: ToolResult,
    /// What L4 asks the caller to store, when the layers ran.
    pub daily_effect: Option<daily::Effect>,
    /// A new order was acknowledged by the broker: count it for the
    /// contract.
    pub placed: bool,
}

impl ToolOutcome {
    fn result(result: ToolResult) -> Self {
        Self {
            result,
            daily_effect: None,
            placed: false,
        }
    }

    fn refused(tool: &'static str, step: Step, code: &'static str) -> Self {
        Self::result(ToolResult::Refused {
            tool,
            step,
            code,
            detail: Value::Null,
            outcome_unknown: false,
        })
    }
}

fn policy_refused(tool: &'static str, refusal: &AiRefusal) -> ToolOutcome {
    let detail = match refusal {
        AiRefusal::LotsAboveLimit { lots, limit } => json!({"lots": lots, "limit": limit}),
        AiRefusal::SymbolOrderLimit { placed, limit } => {
            json!({"placed": placed, "limit": limit})
        }
        AiRefusal::DailyLossLimit { pnl, limit } => {
            json!({"pnl": pnl.to_string(), "limit": limit.to_string()})
        }
        _ => Value::Null,
    };
    ToolOutcome::result(ToolResult::Refused {
        tool,
        step: Step::Policy,
        code: refusal.code(),
        detail,
        outcome_unknown: false,
    })
}

fn admission_refused(
    tool: &'static str,
    daily_effect: daily::Effect,
    refusal: &AiAdmissionRefusal,
) -> ToolOutcome {
    let step = match refusal {
        AiAdmissionRefusal::RequestChanged => Step::Policy,
        AiAdmissionRefusal::Admission(AdmissionRefusal::Gate(_)) => Step::Gate,
        AiAdmissionRefusal::Admission(_) => Step::Safety,
    };
    let detail = match refusal {
        AiAdmissionRefusal::Admission(AdmissionRefusal::Blocked(layer)) => {
            json!({"layer": layer.layer().code()})
        }
        _ => Value::Null,
    };
    ToolOutcome {
        result: ToolResult::Refused {
            tool,
            step,
            code: refusal.code(),
            detail,
            outcome_unknown: false,
        },
        daily_effect: Some(daily_effect),
        placed: false,
    }
}

/// Whether a refusal from the router may have followed a write the broker
/// took: any broker error that does not prove nothing was sent.
const fn outcome_unknown(refusal: &RouterRefusal) -> bool {
    matches!(
        refusal,
        RouterRefusal::Broker(error) if !error.sent_nothing()
    )
}

fn router_refused(
    tool: &'static str,
    daily_effect: daily::Effect,
    refusal: &RouterRefusal,
) -> ToolOutcome {
    ToolOutcome {
        result: ToolResult::Refused {
            tool,
            step: Step::Router,
            code: refusal.code(),
            detail: Value::Null,
            outcome_unknown: outcome_unknown(refusal),
        },
        daily_effect: Some(daily_effect),
        placed: false,
    }
}

impl AiDesk<'_> {
    fn gate(&self) -> AiGate<'_> {
        AiGate {
            request: self.request,
            adapter_id: self.adapter_id,
            account_id: self.account_id,
            minting: Minting {
                secret: self.secret,
                backend_incarnation: self.backend_incarnation,
                gate_bytes: self.gate_bytes,
                now: self.now,
            },
        }
    }

    fn write_call(&self, last_price: Option<Decimal>) -> WriteCall<'_> {
        WriteCall {
            latches: WriteLatches {
                kill_switch: self.kill_switch,
                mtm: self.mtm,
            },
            acls: self.acls,
            request: self.request,
            adapter_id: self.adapter_id,
            account_id: self.account_id,
            boundary: Boundary {
                secret: self.secret,
                backend_incarnation: self.backend_incarnation,
                now: self.now,
            },
            monotonic: self.monotonic,
            today: self.now.date(),
            last_price,
            shares: 0,
        }
    }

    fn inputs(&self, last_price: Option<Decimal>) -> OrderCheckInputs<'_> {
        OrderCheckInputs {
            ltp: last_price,
            ..self.inputs.clone()
        }
    }

    /// The account's daily loss cap: the MTM limit and the L4 pause of the
    /// day's frozen opening capital (or the one the caller sees, before it
    /// is frozen).
    fn account_loss_cap(&self) -> Option<Decimal> {
        let capital = match &self.inputs.daily_state {
            daily::StoredState::Present(state) => Some(state.opening_risk_capital),
            daily::StoredState::Missing => self.inputs.starting_capital,
            daily::StoredState::Unavailable => None,
        };
        account_daily_loss_cap(self.mtm_loss_limit, self.safety.pnl_pause_pct, capital)
    }

    fn facts<K: AiBook>(&self, book: &K, exchange: &str, symbol: &str) -> AiFacts {
        AiFacts {
            lot_size: book.lot_size(exchange, symbol),
            account_qty_limit: self.safety.order_limits().qty_limit(exchange),
            ai_day_pnl: book.ai_day_pnl(),
            account_loss_cap: self.account_loss_cap(),
            orders_today_for_symbol: book.ai_orders_today(exchange, symbol),
        }
    }
}

/// The order the arguments describe, tagged as the AI's.
fn gate_order(
    args: &args::OrderArgs,
    lot_size: Option<u64>,
) -> Result<GateOrder, args::BadArgument> {
    let units = args
        .lots
        .checked_mul(lot_size.unwrap_or(0))
        .ok_or(args::BadArgument("lots"))?;
    let mut order = GateOrder::new(args.symbol.clone(), args.action.clone());
    order.exchange.clone_from(&args.exchange);
    order.product.clone_from(&args.product);
    order.pricetype.clone_from(&args.pricetype);
    order.quantity = units.to_string();
    order.price.clone_from(&args.price);
    order.trigger_price.clone_from(&args.trigger_price);
    order.validity.clone_from(&args.validity);
    order.exit_only = args.exit_only;
    order.strategy = AI_STRATEGY_TAG.to_owned();
    Ok(order)
}

fn bad_arguments(tool: &'static str, bad: args::BadArgument) -> ToolOutcome {
    ToolOutcome::result(ToolResult::Refused {
        tool,
        step: Step::Arguments,
        code: "bad_arguments",
        detail: json!({"argument": bad.0}),
        outcome_unknown: false,
    })
}

/// Runs one tool call. `name` and `args` are the model's; everything else
/// is the caller's. Unknown tools and every refusal come back as a
/// [`ToolResult::Refused`]; nothing is retried.
pub async fn call_tool<B: Broker, K: AiBook>(
    router: &mut WriteRouter,
    broker: &B,
    book: &K,
    desk: &AiDesk<'_>,
    name: &str,
    args: &Value,
) -> ToolOutcome {
    let Some(&tool) = TOOL_NAMES.iter().find(|tool| **tool == name) else {
        return ToolOutcome::refused("unknown", Step::Tool, "unknown_tool");
    };
    match tool {
        PLACE_ORDER => place(router, broker, book, desk, args).await,
        MODIFY_ORDER => modify(router, broker, book, desk, args).await,
        CANCEL_ORDER => cancel(router, broker, desk, args).await,
        _ => read(book, desk, tool, args).await,
    }
}

async fn place<B: Broker, K: AiBook>(
    router: &mut WriteRouter,
    broker: &B,
    book: &K,
    desk: &AiDesk<'_>,
    args: &Value,
) -> ToolOutcome {
    let parsed = match args::order(args, &["validity", "exit_only"]) {
        Ok(parsed) => parsed,
        Err(bad) => return bad_arguments(PLACE_ORDER, bad),
    };
    let facts = desk.facts(book, &parsed.exchange, &parsed.symbol);
    let order = match gate_order(&parsed, facts.lot_size) {
        Ok(order) => order,
        Err(bad) => return bad_arguments(PLACE_ORDER, bad),
    };
    // 2. The AI policy.
    let cleared = match desk
        .policy
        .clear_place(order, desk.source, desk.request, &facts)
    {
        Ok(cleared) => cleared,
        Err(refusal) => return policy_refused(PLACE_ORDER, &refusal),
    };
    // 3. The five layers and the gate.
    let last_price = book.last_price(&parsed.exchange, &parsed.symbol);
    let AiAdmission {
        daily_effect,
        outcome,
    } = cleared.admit(
        desk.safety,
        desk.kill_switch,
        &desk.inputs(last_price),
        &desk.gate(),
    );
    let admitted = match outcome {
        Ok(admitted) => admitted,
        Err(refusal) => return admission_refused(PLACE_ORDER, daily_effect, &refusal),
    };
    // 4. The router and the write.
    let (context, payload) = admitted.into_parts();
    match router
        .place(broker, context, payload, &desk.write_call(last_price))
        .await
    {
        Ok(ack) => ToolOutcome {
            result: ToolResult::Done {
                tool: PLACE_ORDER,
                data: json!({"order_ids": ack.order_ids}),
            },
            daily_effect: Some(daily_effect),
            placed: true,
        },
        Err(refusal) => router_refused(PLACE_ORDER, daily_effect, &refusal),
    }
}

async fn modify<B: Broker, K: AiBook>(
    router: &mut WriteRouter,
    broker: &B,
    book: &K,
    desk: &AiDesk<'_>,
    args: &Value,
) -> ToolOutcome {
    let parsed = match args::order(args, &["order_id"]) {
        Ok(parsed) => parsed,
        Err(bad) => return bad_arguments(MODIFY_ORDER, bad),
    };
    let order_id = match args::text(args, "order_id") {
        Ok(order_id) => order_id,
        Err(bad) => return bad_arguments(MODIFY_ORDER, bad),
    };
    let facts = desk.facts(book, &parsed.exchange, &parsed.symbol);
    let order = match gate_order(&parsed, facts.lot_size) {
        Ok(order) => order,
        Err(bad) => return bad_arguments(MODIFY_ORDER, bad),
    };
    let cleared =
        match desk
            .policy
            .clear_modify(order_id.clone(), order, desk.source, desk.request, &facts)
        {
            Ok(cleared) => cleared,
            Err(refusal) => return policy_refused(MODIFY_ORDER, &refusal),
        };
    let last_price = book.last_price(&parsed.exchange, &parsed.symbol);
    let AiAdmission {
        daily_effect,
        outcome,
    } = cleared.admit(
        desk.safety,
        desk.kill_switch,
        &desk.inputs(last_price),
        &desk.gate(),
    );
    let admitted = match outcome {
        Ok(admitted) => admitted,
        Err(refusal) => return admission_refused(MODIFY_ORDER, daily_effect, &refusal),
    };
    let (context, payload) = admitted.into_parts();
    match router
        .modify(broker, context, payload, &desk.write_call(last_price))
        .await
    {
        Ok(note) => ToolOutcome {
            result: ToolResult::Done {
                tool: MODIFY_ORDER,
                data: note.map_or_else(
                    || json!({"order_id": order_id}),
                    |note| json!({"order_id": order_id, "warning": note.rule_id}),
                ),
            },
            daily_effect: Some(daily_effect),
            placed: false,
        },
        Err(refusal) => router_refused(MODIFY_ORDER, daily_effect, &refusal),
    }
}

async fn cancel<B: Broker>(
    router: &mut WriteRouter,
    broker: &B,
    desk: &AiDesk<'_>,
    args: &Value,
) -> ToolOutcome {
    let order_id = match args::order_id(args) {
        Ok(order_id) => order_id,
        Err(bad) => return bad_arguments(CANCEL_ORDER, bad),
    };
    let cleared = match desk
        .policy
        .clear_cancel(order_id.clone(), desk.source, desk.request)
    {
        Ok(cleared) => cleared,
        Err(refusal) => return policy_refused(CANCEL_ORDER, &refusal),
    };
    let AiAdmission {
        daily_effect,
        outcome,
    } = cleared.admit(desk.kill_switch, &desk.gate());
    let admitted = match outcome {
        Ok(admitted) => admitted,
        Err(refusal) => return admission_refused(CANCEL_ORDER, daily_effect, &refusal),
    };
    let (context, payload) = admitted.into_parts();
    match router
        .cancel(broker, context, payload, &desk.write_call(None))
        .await
    {
        Ok(()) => ToolOutcome::result(ToolResult::Done {
            tool: CANCEL_ORDER,
            data: json!({"order_id": order_id}),
        }),
        Err(refusal) => router_refused(CANCEL_ORDER, daily_effect, &refusal),
    }
}

async fn read<K: AiBook>(
    book: &K,
    desk: &AiDesk<'_>,
    tool: &'static str,
    args: &Value,
) -> ToolOutcome {
    if let Err(bad) = args::none(args) {
        return bad_arguments(tool, bad);
    }
    if let Err(refusal) = desk.policy.check_access(desk.source, desk.request) {
        return policy_refused(tool, &refusal);
    }
    let answer = if tool == GET_POSITIONS {
        book.positions().await
    } else {
        book.orders().await
    };
    match answer {
        Ok(rows) => ToolOutcome::result(ToolResult::Done { tool, data: rows }),
        Err(ReadFailed) => ToolOutcome::refused(tool, Step::Read, "read_failed"),
    }
}
