from typing import TypedDict

CORE_VERSION: str

def codes() -> list[tuple[str, list[str]]]: ...
def exchange_is_quote_only(code: str) -> bool: ...
def opposite_side(code: str) -> str: ...

# Order maths (flinttrade_core::orders). Prices, rupees and rates are decimal
# strings, dates ISO strings, quantities integers. A refusal raises ValueError
# whose only argument is the stable code.

class RuleResult(TypedDict):
    rule_id: str
    level: str
    authority: str
    source: str
    message: str
    values: list[tuple[str, str, str]]

def order_rules_evaluate(
    symbol: str,
    exchange: str,
    order_type: str,
    action: str,
    on: str,
    *,
    price: str | None = None,
    trigger_price: str | None = None,
    last_price: str | None = None,
    broker: str = "all",
    expiry_day: bool | None = None,
    has_stop_loss_or_target: bool = False,
    instrument: str | None = None,
    product: str = "",
    traded_today: bool | None = None,
    at_minutes: int | None = None,
    circuit_low: str | None = None,
    circuit_high: str | None = None,
    quantity: int | None = None,
    exit_only: bool = False,
    open_quantity: int | None = None,
) -> list[RuleResult]: ...
def order_stop_loss_limit_price(
    symbol: str,
    exchange: str,
    exit_action: str,
    trigger: str,
    on: str,
    *,
    broker: str = "all",
    product: str = "",
    tick: str = "0.05",
) -> str: ...
def order_market_price_cap(reference: str, action: str) -> str: ...
def order_instrument_kind(symbol: str, exchange: str) -> str: ...
def order_normalise_type(raw: str) -> str: ...
def order_exit_open_quantity(net_quantity: int, action: str) -> int: ...
def order_rule_ids() -> list[str]: ...
def tick_round(price: str, tick_size: str, rounding: str) -> str: ...
def charges_leg(
    exchange: str,
    segment: str,
    trade_value: str,
    action: str,
    on: str,
    *,
    brokerage: str = "0",
    contracts: int = 0,
) -> dict[str, str]: ...
def charges_classify_fill(symbol: str, exchange: str, product: str) -> tuple[str, str]: ...
def charges_practice_fill(
    symbol: str, exchange: str, product: str, action: str, quantity: int, price: str, on: str
) -> dict[str, str]: ...
def charges_exercise_stt(segment: str, settlement_value: str, on: str) -> str: ...
def charges_rates() -> list[dict[str, str | None]]: ...
def freeze_quantity(symbol: str, broker_freeze_qty: int | None = None) -> int | None: ...
def freeze_max_placeable(
    symbol: str, lot_size: int | None = None, broker_freeze_qty: int | None = None
) -> int | None: ...
def freeze_slices(
    symbol: str, quantity: int, lot_size: int | None = None, broker_freeze_qty: int | None = None
) -> list[int]: ...
def freeze_admit(
    symbol: str, quantity: int, lot_size: int | None = None, broker_freeze_qty: int | None = None
) -> tuple[str, int | None] | None: ...
def freeze_tables() -> dict[str, dict[str, int]]: ...
def lot_sizes() -> dict[str, int]: ...
def lot_size(underlying: str) -> int | None: ...
def expiry_weekdays() -> dict[str, int]: ...
def contract_expiry_date(expiry_text: str, exchange: str) -> str | None: ...
def order_status(raw: str, quantity: int = 0, filled_quantity: int = 0) -> str: ...
def order_status_aliases() -> list[tuple[str, str]]: ...
def order_status_codes() -> list[tuple[str, bool]]: ...
