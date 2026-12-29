"""Dated order rules for Indian markets, decided by flinttrade-core.

One table, ``crates/core/data/orders/order_rules.json``, decides which orders
the exchange or broker will refuse, which ones may be refused, and what a broker does to an
order on the way. The evaluator, the stop-loss limit (on the tick grid) and
the Practice price cap run in Rust (``flinttrade_core::orders::rules``
through ``flinttrade_native``); the order ticket keeps its TypeScript mirror,
tested against the same cases.

This module is the Python side of that boundary: it reads the fields of an
order model, mapping or engine order, passes them across as strings, and fills
the results' message templates with rupee amounts the way the ticket writes
them. An order the Rust cannot read (an exchange that is not a FlintTrade
exchange, an index segment, an order type that is not MARKET, LIMIT, SL or
SL-M, a derivative symbol that is neither an option nor a future) gets one
block result, so it is never sent on a guess.

Three readings stay as they always were, so callers see today's answers: an
order with no order type gets only the rows that apply to every order type
(the broker adapters then send it as MARKET), an order that names no exchange
gets only the rows for every exchange, and a bare index or commodity name, or a ``FUT`` spelling, on a
derivatives exchange is read as a future (a modify names its contract that
way). The rules never read the order's side, so a side other than BUY or SELL
does not stop them.

It also keeps the broker order budget counter, which holds state, and the
docs-page generator.
"""

from __future__ import annotations

import json
import re
import threading
from collections.abc import Iterable, Mapping
from dataclasses import dataclass, replace
from datetime import date, datetime
from decimal import ROUND_HALF_UP, Decimal, InvalidOperation
from functools import cache
from typing import Any

import flinttrade_native._native as native

from flinttrade_core.market_timezone import IST as _IST

LEVELS: tuple[str, ...] = ("block", "warn", "info")

# The one result an order gets when the Rust cannot read it.
UNREADABLE_RULE_ID = "order-not-readable"
_UNREADABLE_SOURCE = "FlintTrade"


def ist_now() -> datetime:
    """Current wall-clock time in India; rule dates and session times are IST."""
    return datetime.now(_IST)


def ist_today() -> date:
    """Today's date in India."""
    return ist_now().date()


def ist_minutes() -> int:
    """Minutes since IST midnight, for session-time rules such as square-off."""
    now = ist_now()
    return now.hour * 60 + now.minute


@dataclass(frozen=True)
class RuleResult:
    """The one result shape every check returns."""

    level: str
    source: str
    rule_id: str
    message: str

    def as_dict(self) -> dict[str, str]:
        """JSON view used by the API, MCP tools, Practice and backtests."""
        return {
            "level": self.level,
            "source": self.source,
            "rule_id": self.rule_id,
            "message": self.message,
        }


@dataclass(frozen=True)
class OrderFacts:
    """What the evaluator needs to know about one order, as the order gives it.

    ``last_price`` is the desk's last traded price for the contract. The
    exchange measures its band from a moving reference it does not publish, so
    the band is a warning worked out from this price, never a hard refusal.
    """

    symbol: str
    exchange: str
    order_type: str
    action: str = "BUY"
    price: Decimal | None = None
    trigger_price: Decimal | None = None
    last_price: Decimal | None = None
    broker: str = "all"
    broker_name: str = ""
    expiry_day: bool | None = None
    has_stop_loss_or_target: bool = False
    instrument: str | None = None
    product: str = ""
    traded_today: bool | None = None
    at_minutes: int | None = None
    circuit_low: Decimal | None = None
    circuit_high: Decimal | None = None
    quantity: int | None = None
    exit_only: bool = False
    open_quantity: int | None = None


# ---------------------------------------------------------------------------
# The table's own sentences
# ---------------------------------------------------------------------------


@cache
def _table() -> Mapping[str, Any]:
    return json.loads(native.order_rules_table())


def table_messages() -> Mapping[str, str]:
    """Operator sentences kept in the table next to the rules."""
    return _table()["messages"]


def practice_refusal(key: str, symbol: object) -> str:
    """Fill a Practice refusal from the table with the contract's display name."""
    messages = table_messages()
    name = str(symbol or "").strip().upper() or messages["practice_symbol_fallback"]
    return messages[key].format(symbol=name)


# ---------------------------------------------------------------------------
# Words and rupees for the Rust results
# ---------------------------------------------------------------------------


def _money(value: Decimal) -> str:
    """Format rupees the way the ticket does: no trailing .00, else two places."""
    rounded = value.quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)
    if rounded == rounded.to_integral_value():
        return str(int(rounded))
    return f"{rounded:.2f}"


def _fill(template: str, values: Mapping[str, object]) -> str:
    text = template
    for key, value in values.items():
        text = text.replace("{" + key + "}", str(value))
    return text


def _value_text(kind: str, value: str) -> str:
    if kind == "rupees":
        return _money(Decimal(value))
    if kind == "band_rupees":
        return f"₹{value}"
    if kind == "band_percent":
        return f"{value}%"
    return value


def _render(found: Mapping[str, Any], broker_name: str) -> RuleResult:
    values = {name: _value_text(kind, value) for name, kind, value in found["values"]}
    return RuleResult(
        level=found["level"],
        source=_fill(found["source"], {"broker_name": broker_name or "Broker"}),
        rule_id=found["rule_id"],
        message=_fill(found["message"], values),
    )


def _unreadable(code: str, facts: OrderFacts) -> RuleResult:
    """The block an order gets when the Rust refuses to read it."""
    exchange = facts.exchange.strip().upper()
    symbol = facts.symbol.strip().upper()
    order_type = facts.order_type.strip().upper()
    if code == "unknown_exchange":
        message = (
            f"Exchange {exchange} is not one FlintTrade trades on. Order not sent."
            if exchange
            else "The order names no exchange. Order not sent."
        )
    elif code == "quote_only":
        message = f"{exchange} is an index segment. Indices can be quoted, not traded. Order not sent."
    elif code == "unknown_order_type":
        message = (
            f"Order type {order_type} is not MARKET, LIMIT, SL or SL-M. Order not sent."
            if order_type
            else "The order names no order type. Order not sent."
        )
    elif code == "unknown_instrument":
        message = (
            f"{symbol} on {exchange} is neither an option nor a future. Order not sent."
            if symbol
            else f"The order names no contract on {exchange}. Order not sent."
        )
    elif code == "invalid_decimal":
        message = "A price on this order could not be read. Order not sent."
    else:
        message = "This order could not be checked against the order rules. Order not sent."
    return RuleResult("block", _UNREADABLE_SOURCE, UNREADABLE_RULE_ID, message)


# ---------------------------------------------------------------------------
# Reading an order
# ---------------------------------------------------------------------------


def _field(order: object, *names: str) -> Any:
    for name in names:
        if isinstance(order, Mapping):
            if name in order and order[name] not in (None, ""):
                return order[name]
        else:
            value = getattr(order, name, None)
            if value not in (None, ""):
                return value
    return None


def _code(value: object) -> str:
    return str(getattr(value, "value", value) or "")


def _decimal(value: object) -> Decimal | None:
    if value is None or value == "":
        return None
    try:
        number = Decimal(str(value))
    except InvalidOperation, ValueError:
        return None
    if not number.is_finite():
        return None
    return number


def _price(value: object) -> Decimal | None:
    """A price field: absent, blank or zero means none (order models write 0 for no price)."""
    number = _decimal(value)
    return None if number is None or number == 0 else number


def _whole_quantity(value: object) -> int | None:
    number = _decimal(value)
    if number is None or number != number.to_integral_value():
        return None
    return int(number)


def facts_from_order(
    order: object,
    *,
    broker: str = "all",
    broker_name: str = "",
    last_price: object = None,
    expiry_day: bool | None = None,
    traded_today: bool | None = None,
    at_minutes: int | None = None,
    circuit_low: object = None,
    circuit_high: object = None,
    open_quantity: int | None = None,
) -> OrderFacts:
    """Build :class:`OrderFacts` from an Order model, a mapping or an engine order.

    ``open_quantity`` is what an exit ticket may still close, from
    :func:`exit_open_quantity`. Which side of zero a price may lie is the
    Rust's to decide (commodity futures may price below zero).
    """
    order_type = _field(order, "pricetype", "order_type", "price_type", "orderType")
    stop_loss = _decimal(_field(order, "stop_loss_price", "stoploss", "stop_loss"))
    target = _decimal(_field(order, "target_price", "target"))
    action = _field(order, "action", "side", "transaction_type")
    return OrderFacts(
        symbol=str(_field(order, "symbol", "tradingsymbol") or ""),
        exchange=_code(_field(order, "exchange")),
        order_type=_code(order_type),
        action=_code(action).upper(),
        price=_price(_field(order, "price", "limit_price")),
        trigger_price=_price(_field(order, "trigger_price", "stop_price", "triggerPrice")),
        last_price=_price(last_price),
        broker=native.order_rules_broker(str(broker or "")),
        broker_name=broker_name,
        expiry_day=expiry_day,
        has_stop_loss_or_target=bool((stop_loss and stop_loss > 0) or (target and target > 0)),
        product=_code(_field(order, "product")).upper(),
        traded_today=traded_today,
        at_minutes=at_minutes,
        circuit_low=_price(circuit_low),
        circuit_high=_price(circuit_high),
        quantity=_whole_quantity(_field(order, "quantity", "qty")),
        exit_only=_field(order, "exit_only") is True,
        open_quantity=open_quantity,
    )


def _text(value: Decimal | None) -> str | None:
    return None if value is None else format(value, "f")


# ---------------------------------------------------------------------------
# Readings kept from before the rules moved to Rust
# ---------------------------------------------------------------------------

# A traded exchange outside the table's NSE, BSE and MCX scopes: the Rust gives
# it only the rows for every exchange, which is what an order naming no
# exchange has always had.
_EVERY_EXCHANGE_ONLY = "CRYPTO"
_COMMODITY_VENUES = frozenset({"MCX", "NCO"})
_FUT_TOKEN = re.compile(r"(?:^|[^A-Z])FUT(?:[^A-Z]|$)")
_SIDES = frozenset({"BUY", "SELL"})


def _rules_exchange(exchange: str) -> str:
    """The exchange to pass to the Rust: an order naming none gets the every-exchange rows."""
    return exchange if exchange.strip() else _EVERY_EXCHANGE_ONLY


@cache
def _rows_for_every_order_type() -> frozenset[str]:
    return frozenset(raw["id"] for raw in _table()["rules"] if "all" in raw["scope"]["order_types"])


def _rules_order_type(order_type: str) -> str:
    """An order with no order type is evaluated as MARKET, then kept to the every-type rows."""
    return order_type if order_type.strip() else "MARKET"


def _rules_side(action: str) -> str:
    """BUY or SELL, else blank: the rules then never refuse the order for its side."""
    side = action.strip().upper()
    return side if side in _SIDES else ""


def _is_bare_derivative(symbol: str, exchange: str) -> bool:
    """A future named without a contract spelling the Rust reads.

    A ``FUT`` spelling (``NIFTY FUT 26 DEC 24``), or a bare index, commodity
    or currency name (``NIFTY``, ``CRUDEOIL``, ``USDINR``), on a derivatives
    exchange. On MCX and NCO a name that starts with a commodity (``GOLDM``)
    counts too. A stock name (``RELIANCE`` on NFO) does not.
    """
    name = symbol.strip().upper()
    if not name:
        return False
    try:
        if native.order_instrument_kind(name, exchange) != "equity":
            return False
    except ValueError as refused:
        if refused.args[0] != "unknown_instrument":
            return False
    else:
        return False
    if _FUT_TOKEN.search(name):
        return True
    compact = "".join(name.split())
    if native.classify_symbol(compact) in {"index", "commodity", "currency"}:
        return True
    if exchange.strip().upper() in _COMMODITY_VENUES:
        return any(native.classify_symbol(compact[:end]) == "commodity" for end in range(3, len(compact)))
    return False


def _rules_instrument(facts: OrderFacts) -> str | None:
    if facts.instrument:
        return facts.instrument
    if _is_bare_derivative(facts.symbol, _rules_exchange(facts.exchange)):
        return "future"
    return None


# ---------------------------------------------------------------------------
# Evaluator
# ---------------------------------------------------------------------------


def evaluate(facts: OrderFacts, *, on: date | None = None) -> list[RuleResult]:
    """Return every rule result for one order, most serious first."""
    day = on or ist_today()
    try:
        order_type = native.order_normalise_type(_rules_order_type(facts.order_type))
        found = native.order_rules_evaluate(
            facts.symbol,
            _rules_exchange(facts.exchange),
            order_type,
            _rules_side(facts.action),
            day.isoformat(),
            price=_text(facts.price),
            trigger_price=_text(facts.trigger_price),
            last_price=_text(facts.last_price),
            broker=facts.broker or "all",
            expiry_day=facts.expiry_day,
            has_stop_loss_or_target=facts.has_stop_loss_or_target,
            instrument=_rules_instrument(facts),
            product=facts.product,
            traded_today=facts.traded_today,
            at_minutes=facts.at_minutes,
            circuit_low=_text(facts.circuit_low),
            circuit_high=_text(facts.circuit_high),
            quantity=facts.quantity,
            exit_only=facts.exit_only,
            open_quantity=facts.open_quantity,
        )
    except ValueError as refused:
        return [_unreadable(str(refused.args[0]), facts)]
    if not facts.order_type.strip():
        # No order type: only the rows for every order type speak, as before.
        # No row family mixes typed rows with every-type rows, so dropping the
        # MARKET rows leaves exactly those results.
        every_type = _rows_for_every_order_type()
        found = [result for result in found if result["rule_id"] in every_type]
    return [_render(result, facts.broker_name) for result in found]


def evaluate_order(order: object, *, on: date | None = None, **kwargs: Any) -> list[RuleResult]:
    """Evaluate an Order model, mapping or engine order."""
    return evaluate(facts_from_order(order, **kwargs), on=on)


def stop_loss_limit_price(
    symbol: str,
    exchange: str,
    exit_action: str,
    trigger: Decimal,
    *,
    broker: str = "all",
    product: str = "",
    tick: Decimal = Decimal("0.05"),
    on: date | None = None,
) -> Decimal:
    """Limit price for a protective stop-loss leg, on the tick grid.

    The limit sits past ``trigger`` in the exit direction by the widest buffer
    every matching exchange row allows (see
    ``flinttrade_core::orders::rules::stop_loss_limit_price``).

    Raises:
        ValueError: The contract or tick cannot be read; the only argument
            is the stable code.
    """
    day = on or ist_today()
    rules_exchange = _rules_exchange(str(exchange or ""))
    rules_symbol = symbol
    if _is_bare_derivative(str(symbol or ""), rules_exchange):
        # Read as a future, as before; only the underlying scopes option rows.
        rules_symbol = "".join(str(symbol).upper().split()) + "FUT"
    found = native.order_stop_loss_limit_price(
        rules_symbol,
        rules_exchange,
        "SELL" if str(exit_action).upper() == "SELL" else "BUY",
        format(trigger, "f"),
        day.isoformat(),
        broker=native.order_rules_broker(str(broker or "")),
        product=str(product or "").upper(),
        tick=format(tick, "f"),
    )
    return Decimal(found)


def market_price_cap(reference: Decimal, action: str, on: date | None = None) -> Decimal:
    """Worst price a simulated market order may fill at (Practice and backtests)."""
    side = "BUY" if str(action).upper() == "BUY" else "SELL"
    return Decimal(native.order_market_price_cap(format(reference, "f"), side))


def exit_open_quantity(net_quantity: int, action: str) -> int:
    """Quantity an exit on ``action`` may close: the open size when it opposes the position, else 0.

    A side other than BUY or SELL closes nothing.
    """
    side = _code(action).upper()
    if side not in _SIDES:
        return 0
    return native.order_exit_open_quantity(int(net_quantity), side)


def exit_admission(order: object, net_quantity: int) -> tuple[int, list[RuleResult]]:
    """Quantity to send for an exit ticket and the rule results that explain it.

    Returns ``(0, [block])`` when the position is flat or on the same side, or
    the order cannot be read; ``(open, [warn])`` when the ticket asks for more
    than is open; otherwise the ticket's own quantity and no results.
    """
    facts = facts_from_order(order)
    open_quantity = exit_open_quantity(net_quantity, facts.action)
    results = evaluate(replace(facts, exit_only=True, open_quantity=open_quantity))
    if any(result.rule_id == UNREADABLE_RULE_ID for result in results):
        return 0, results
    results = [result for result in results if result.rule_id in {"exit-position-closed", "exit-quantity-capped"}]
    if open_quantity < 1:
        return 0, results
    quantity = facts.quantity or 0
    return min(quantity, open_quantity), results


def blocking(results: Iterable[RuleResult]) -> list[RuleResult]:
    """Only the results that refuse the order."""
    return [result for result in results if result.level == "block"]


def results_payload(results: Iterable[RuleResult]) -> list[dict[str, str]]:
    """JSON list for API and MCP responses."""
    return [result.as_dict() for result in results]


def headline(results: list[RuleResult]) -> str:
    """The ticket line: the most serious result prefixed by its source."""
    if not results:
        return ""
    top = results[0]
    return f"{top.source} · {top.message}"


class OrderRuleRefused(ValueError):
    """An order broke a block-level rule. Carries every result for the caller."""

    http_status = 400

    def __init__(self, results: list[RuleResult]) -> None:
        self.results = results
        blocks = blocking(results)
        super().__init__(headline(blocks or results))


class OrderBudgetExceeded(OrderRuleRefused):
    """A broker's order budget or modification cap would be exceeded."""

    http_status = 429


# ---------------------------------------------------------------------------
# Rows read directly: order rate, broker order budget and modification cap
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class _Row:
    id: str
    level: str
    source: str
    parameters: Mapping[str, Any]
    message: str


def _row(found: Mapping[str, Any]) -> _Row:
    return _Row(
        id=found["id"],
        level=found["level"],
        source=found["source"],
        parameters=json.loads(found["parameters"]),
        message=found["message"],
    )


def _broker_rows(check: str, broker: str, on: date) -> list[_Row]:
    return [_row(found) for found in native.order_rule_rows(check, on.isoformat(), broker=broker)]


ORDER_RATE_ACTION_LEAD = {
    "place": "Not placed.",
    "modify": "Not modified.",
    "cancel": "Not cancelled.",
}


def _lead_for_action(message: str, action: str) -> str:
    """Swap the first words of a ``Not placed.`` refusal for the action's own."""
    lead = ORDER_RATE_ACTION_LEAD.get(action)
    if lead is None:
        return message
    _old, _sep, rest = message.partition(". ")
    return f"{lead} {rest}" if rest else message


def order_rate_exceeded(*, action: str = "place") -> OrderBudgetExceeded:
    """Refusal for the eleventh order in one second on one exchange."""
    row = _row(native.order_rule("order-rate-threshold"))
    message = _lead_for_action(_fill(row.message, row.parameters), action)
    return OrderBudgetExceeded([RuleResult(row.level, row.source, row.id, message)])


def _wait_label(seconds: int) -> str:
    """``1 second``, ``40 seconds``, ``3 minutes`` or ``2 hours``, rounded up."""
    if seconds < 60:
        return "1 second" if seconds == 1 else f"{seconds} seconds"
    if seconds < 3600:
        minutes = -(-seconds // 60)
        return "1 minute" if minutes == 1 else f"{minutes} minutes"
    hours = -(-seconds // 3600)
    return "1 hour" if hours == 1 else f"{hours} hours"


_WINDOWS: tuple[tuple[str, str, float], ...] = (
    ("per_second", "second", 1.0),
    ("per_minute", "minute", 60.0),
    ("per_30_minutes", "30 minutes", 1800.0),
    ("per_hour", "hour", 3600.0),
    ("per_day", "day", 86400.0),
)


class OrderBudget:
    """Counts a broker's order writes against its published limits.

    One instance lives in the broker router. ``check_and_record`` refuses a
    write that would go over any window of a ``order_budget`` row, and a
    modify that would go over a ``modification_cap`` row. A refused write is
    not counted. Timestamps are monotonic seconds supplied by the caller so
    tests can drive the clock.
    """

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._writes: dict[str, list[float]] = {}
        self._modifications: dict[tuple[str, str], int] = {}

    def check_and_record(
        self,
        broker: str,
        *,
        now: float,
        on: date | None = None,
        modify_order_id: str | None = None,
        broker_name: str = "",
    ) -> RuleResult | None:
        """Return a block result, or record the write and return None."""
        day = on or ist_today()
        key = str(broker or "").strip().lower()
        budget_rows = _broker_rows("order_budget", key, day)
        cap_rows = _broker_rows("modification_cap", key, day) if modify_order_id else []
        # A row that only warns is the Rust router's to report.
        cap_rows = [row for row in cap_rows if row.level == "block"]
        if not budget_rows and not cap_rows:
            return None
        with self._lock:
            history = [stamp for stamp in self._writes.get(key, []) if now - stamp < 86400.0]
            for row in budget_rows:
                source = _fill(row.source, {"broker_name": broker_name or key})
                for param, window, seconds in _WINDOWS:
                    if param not in row.parameters:
                        continue
                    limit = int(row.parameters[param])
                    recent = [stamp for stamp in history if now - stamp < seconds]
                    if len(recent) >= limit:
                        wait = max(1, int(-(-(seconds - (now - min(recent))) // 1)))
                        message = _fill(row.message, {"limit": limit, "window": window, "wait": _wait_label(wait)})
                        message = _lead_for_action(message, "modify" if modify_order_id else "place")
                        return RuleResult(row.level, source, row.id, message)
            for row in cap_rows:
                limit = int(row.parameters["max_modifications"])
                count = self._modifications.get((key, str(modify_order_id)), 0)
                if count >= limit:
                    source = _fill(row.source, {"broker_name": broker_name or key})
                    return RuleResult(row.level, source, row.id, _fill(row.message, {"limit": limit}))
            history.append(now)
            self._writes[key] = history
            if modify_order_id:
                mod_key = (key, str(modify_order_id))
                self._modifications[mod_key] = self._modifications.get(mod_key, 0) + 1
        return None

    def record(self, broker: str, *, now: float, on: date | None = None) -> None:
        """Count a write that must never be refused, such as a cancel."""
        key = str(broker or "").strip().lower()
        if not _broker_rows("order_budget", key, on or ist_today()):
            return
        with self._lock:
            history = [stamp for stamp in self._writes.get(key, []) if now - stamp < 86400.0]
            history.append(now)
            self._writes[key] = history


# ---------------------------------------------------------------------------
# Docs generator
# ---------------------------------------------------------------------------


_BROKER_LABELS = {"dhan": "Dhan", "kotakneo": "Kotak Neo", "practice": "Practice", "upstox": "Upstox"}

_LEVEL_LABELS = {"block": "Blocks", "warn": "Warns", "info": "Info"}


def _scope_label(raw: Mapping[str, Any]) -> str:
    scope = raw["scope"]
    exchange, broker, instrument = scope["exchange"], scope["broker"], scope["instrument"]
    parts = [
        "all exchanges" if exchange == "all" else exchange,
        "all brokers" if broker == "all" else _BROKER_LABELS.get(broker, broker),
        {"all": "all instruments", "derivative": "futures and options", "equity": "shares"}.get(instrument, f"{instrument}s"),
    ]
    order_types = [str(item) for item in scope["order_types"]]
    if "all" not in order_types:
        parts.append(", ".join(order_types))
    unless = scope.get("unless_broker") or ()
    if unless:
        parts.append("not " + ", ".join(_BROKER_LABELS.get(b, b) for b in unless))
    if scope.get("underlying"):
        parts.append(", ".join(str(name).upper() for name in scope["underlying"]))
    if scope.get("product"):
        parts.append(str(scope["product"]).upper())
    if scope.get("expiry_day") is True:
        parts.append("expiry day")
    elif scope.get("expiry_day") is False:
        parts.append("not expiry day")
    return " · ".join(parts)


def rules_markdown() -> str:
    """Markdown table of every rule: id, level, scope, effective-from, description and message."""
    lines = [
        "| Rule id | Level | Scope | Effective from | Description | Message |",
        "|---|---|---|---|---|---|",
    ]
    for raw in _table()["rules"]:
        until = f" to {raw['effective_to']}" if raw.get("effective_to") else ""
        message = _fill(raw["message"], raw.get("parameters") or {}).replace("|", "\\|")
        description = str(raw["description"]).replace("|", "\\|")
        lines.append(
            f"| `{raw['id']}` | {_LEVEL_LABELS[raw['level']]} | {_scope_label(raw)} | "
            f"{raw['effective_from']}{until} | {description} | {message} |"
        )
    return "\n".join(lines) + "\n"


__all__ = [
    "LEVELS",
    "ORDER_RATE_ACTION_LEAD",
    "UNREADABLE_RULE_ID",
    "OrderBudget",
    "OrderBudgetExceeded",
    "OrderFacts",
    "OrderRuleRefused",
    "RuleResult",
    "blocking",
    "evaluate",
    "evaluate_order",
    "exit_admission",
    "exit_open_quantity",
    "facts_from_order",
    "headline",
    "ist_minutes",
    "ist_now",
    "ist_today",
    "market_price_cap",
    "order_rate_exceeded",
    "practice_refusal",
    "results_payload",
    "rules_markdown",
    "stop_loss_limit_price",
    "table_messages",
]
