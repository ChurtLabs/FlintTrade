"""The Rust order maths give today's Python answers over the golden vectors.

Inputs come from ``crates/core/tests/vectors/orders/`` (recorded by
``scripts/record_core_vectors/orders.py``); every answer is checked against
the live Python function, not only the recorded one, so a Python change that
was not re-recorded shows up here too.

Where the Rust refuses an input the Python guesses at (an unknown exchange, a
derivative symbol that spells neither an option nor a future, a quantity the
freeze or lot size cannot vouch for), the test names the case and checks the
refusal code. Those cases are rows in the known-failures register in
docs/RUST.md.
"""

from __future__ import annotations

import json
from datetime import date
from decimal import Decimal
from functools import cache
from pathlib import Path
from typing import Any

import flinttrade_native._native as native
import pytest
from flinttrade_core import index_expiry, indian_charges
from flinttrade_core import order_rules as rules
from flinttrade_engine import qty_freeze
from flinttrade_gateway import reconciliation
from flinttrade_screener import lot_sizes

pytestmark = pytest.mark.unit

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "orders"


@cache
def _vectors(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / name).read_text(encoding="utf-8"))


def _code(error: ValueError) -> str:
    return error.args[0]


# ---------------------------------------------------------------------------
# Tables: the embedded copies hold what the Python holds
# ---------------------------------------------------------------------------


def test_freeze_tables_match_the_python() -> None:
    tables = native.freeze_tables()
    assert tables["nse_index"] == qty_freeze._NSE_INDEX_FREEZE
    assert tables["bse_index_options"] == qty_freeze._BSE_OPTION_FREEZE
    assert tables["bse_index_futures"] == qty_freeze._BSE_FUTURE_FREEZE


def test_lot_table_matches_the_static_python_table() -> None:
    expected = {
        symbol: lot
        for symbol, lot in lot_sizes.FALLBACK_LOT_SIZES.items()
        if symbol not in lot_sizes._MASTER_UNDERLYINGS
    }
    assert native.lot_sizes() == expected


def test_expiry_weekdays_match_the_python() -> None:
    assert native.expiry_weekdays() == index_expiry.EXPIRY_WEEKDAY_BY_EXCHANGE


def test_charge_rates_match_the_python() -> None:
    def as_text(rate: indian_charges.ChargeRate) -> dict[str, str | None]:
        return {
            "exchange": rate.exchange,
            "segment": rate.segment,
            "component": rate.component,
            "side": rate.side,
            "basis": rate.basis,
            "rate": str(rate.rate),
            "per_contract_inr": str(rate.per_contract_inr),
            "effective_from": rate.effective_from.isoformat(),
            "effective_to": rate.effective_to.isoformat() if rate.effective_to else None,
            "citation": rate.citation,
        }

    rust = native.charges_rates()
    python = [as_text(rate) for rate in indian_charges.load_rates()]
    assert len(rust) == len(python)
    for found, expected in zip(rust, python, strict=True):
        # Same values; the Rust may write a rate with fewer trailing zeros.
        assert {**found, "rate": None, "per_contract_inr": None} == {**expected, "rate": None, "per_contract_inr": None}
        assert Decimal(found["rate"]) == Decimal(expected["rate"])
        assert Decimal(found["per_contract_inr"]) == Decimal(expected["per_contract_inr"])


def test_status_aliases_match_the_python() -> None:
    assert dict(native.order_status_aliases()) == reconciliation._ORDER_STATUS_ALIASES
    codes = dict(native.order_status_codes())
    assert set(reconciliation._ORDER_STATUS_ALIASES.values()) <= set(codes)
    assert {code for code, terminal in codes.items() if terminal} == {
        "COMPLETE",
        "CANCELLED",
        "REJECTED",
        "EXPIRED",
        "CLOSED",
    }


def test_rule_ids_match_the_python_table() -> None:
    assert native.order_rule_ids() == [row.id for row in rules.load_rules()]


# ---------------------------------------------------------------------------
# Order rules
# ---------------------------------------------------------------------------


def _band(kind: str, value: str) -> str:
    return f"₹{value}" if kind == "band_rupees" else f"{value}%"


def _render(result: dict[str, Any], broker_name: str) -> dict[str, str]:
    """Fill a Rust result's templates the way order_rules does today."""
    values: dict[str, str] = {}
    for name, kind, value in result["values"]:
        if kind == "rupees":
            values[name] = rules._money(Decimal(value))
        elif kind.startswith("band_"):
            values[name] = _band(kind, value)
        else:
            values[name] = value
    return {
        "level": result["level"],
        "source": rules._fill(result["source"], {"broker_name": broker_name or "Broker"}),
        "rule_id": result["rule_id"],
        "message": rules._fill(result["message"], values),
    }


def _evaluate(facts: dict[str, Any], on: str) -> list[dict[str, str]]:
    keys = (
        "price",
        "trigger_price",
        "last_price",
        "broker",
        "expiry_day",
        "has_stop_loss_or_target",
        "instrument",
        "product",
        "traded_today",
        "at_minutes",
        "circuit_low",
        "circuit_high",
        "quantity",
        "exit_only",
        "open_quantity",
    )
    found = native.order_rules_evaluate(
        facts["symbol"],
        facts["exchange"],
        facts["order_type"],
        facts["action"],
        on,
        **{key: facts[key] for key in keys},
    )
    return [_render(result, facts["broker_name"]) for result in found]


@pytest.mark.parametrize("section", ["cases", "extra_cases"])
def test_rules_match_the_python(section: str) -> None:
    cases = _vectors("rules.json")[section]
    if section == "cases":
        assert len(cases) == 37
    for case in cases:
        python = rules.results_payload(
            rules.evaluate(rules.facts_from_order(case["order"], **case["context"]), on=date.fromisoformat(case["on"]))
        )
        assert _evaluate(case["facts"], case["on"]) == python == case["expected"], case["name"]


def test_stop_loss_limits_match_the_python() -> None:
    for case in _vectors("rules.json")["stop_loss_limits"]:
        extra = {key: case[key] for key in ("broker", "product") if key in case}
        python = rules.stop_loss_limit_price(
            case["symbol"],
            case["exchange"],
            case["exit_action"],
            Decimal(case["trigger"]),
            tick=Decimal(case["tick"]),
            on=date.fromisoformat(case["on"]),
            **extra,
        )
        rust = native.order_stop_loss_limit_price(
            case["symbol"],
            case["exchange"],
            case["exit_action"],
            case["trigger"],
            case["on"],
            tick=case["tick"],
            **extra,
        )
        assert rust == str(python), case


def test_market_price_caps_match_the_python() -> None:
    for case in _vectors("rules.json")["market_price_caps"]:
        python = rules.market_price_cap(Decimal(case["reference"]), case["action"])
        assert native.order_market_price_cap(case["reference"], case["action"]) == str(python)


FAIL_CLOSED_KINDS = {("RELIANCE", "NFO"), ("", "NFO"), ("NIFTY", "NSE_INDEX")}


def test_instrument_kinds_match_or_fail_closed() -> None:
    for case in _vectors("rules.json")["classify"]:
        symbol, exchange = case["symbol"], case["exchange"]
        python = rules.instrument_kind(symbol, exchange)
        if (symbol, exchange) in FAIL_CLOSED_KINDS:
            with pytest.raises(ValueError) as refused:
                native.order_instrument_kind(symbol, exchange)
            assert _code(refused.value) in {"unknown_instrument", "quote_only"}
        else:
            assert native.order_instrument_kind(symbol, exchange) == python


def test_order_types_match_or_fail_closed() -> None:
    for case in _vectors("rules.json")["order_types"]:
        python = rules.normalise_order_type(case["raw"])
        if python in {"MARKET", "LIMIT", "SL", "SL-M"}:
            assert native.order_normalise_type(case["raw"]) == python
        else:
            with pytest.raises(ValueError, match="unknown_order_type"):
                native.order_normalise_type(case["raw"])


def test_exit_open_quantities_match_the_python() -> None:
    for case in _vectors("rules.json")["exit_open_quantities"]:
        python = rules.exit_open_quantity(case["net_quantity"], case["action"])
        side = case["action"].upper()
        if side in {"BUY", "SELL"}:
            assert native.order_exit_open_quantity(case["net_quantity"], side) == python
        else:
            # No side, nothing to close: the Python answers 0, the Rust refuses.
            assert python == 0
            with pytest.raises(ValueError, match="unknown_side"):
                native.order_exit_open_quantity(case["net_quantity"], side)


@pytest.mark.parametrize(
    ("price", "tick", "rounding", "expected"),
    [
        ("101.337", "0.05", "up", "101.35"),
        ("101.337", "0.05", "down", "101.30"),
        ("101.325", "0.05", "nearest", "101.35"),
        ("40", "0.05", "down", "40.00"),
        ("7", "0.5", "nearest", "7.0"),
    ],
)
def test_tick_rounding(price: str, tick: str, rounding: str, expected: str) -> None:
    assert native.tick_round(price, tick, rounding) == expected
    assert native.tick_round(expected, tick, rounding) == expected


@pytest.mark.parametrize(
    ("tick", "code"), [("0", "invalid_tick"), ("-0.05", "invalid_tick"), ("abc", "invalid_decimal")]
)
def test_tick_rounding_refuses_a_bad_tick(tick: str, code: str) -> None:
    with pytest.raises(ValueError) as refused:
        native.tick_round("100", tick, "up")
    assert _code(refused.value) == code


# ---------------------------------------------------------------------------
# Charges
# ---------------------------------------------------------------------------


def _breakdown(result: indian_charges.ChargeBreakdown) -> dict[str, str]:
    return {
        "stt": str(result.stt),
        "exchange_charges": str(result.exchange_charges),
        "exchange": result.exchange_label.removesuffix(" transaction"),
        "sebi_fee": str(result.sebi_fee),
        "stamp_duty": str(result.stamp_duty),
        "gst": str(result.gst),
        "brokerage": str(result.brokerage),
        "total": str(result.total),
    }


def test_charge_legs_match_the_python() -> None:
    for case in _vectors("charges.json")["legs"]:
        python = indian_charges.calculate_leg(
            exchange=case["exchange"],
            segment=case["segment"],
            trade_value=Decimal(case["trade_value"]),
            is_buy=case["is_buy"],
            on=date.fromisoformat(case["on"]),
            brokerage=Decimal(case["brokerage"]),
            contracts=case["contracts"],
        )
        rust = native.charges_leg(
            case["exchange"],
            case["segment"],
            case["trade_value"],
            "BUY" if case["is_buy"] else "SELL",
            case["on"],
            brokerage=case["brokerage"],
            contracts=case["contracts"],
        )
        assert rust == _breakdown(python), case


# Python falls back to NSE rates or equity futures for these; Rust refuses.
FAIL_CLOSED_FILLS = {
    ("USDINR26DECFUT", "CDS"): "unknown_exchange",
    ("NIFTY25NOV2624000CE", "XYZ"): "unknown_exchange",
    ("RELIANCE", "NSE_INDEX"): "quote_only",
    ("GOLD", "MCX"): "unknown_instrument",
    ("NIFTY", "NFO"): "unknown_instrument",
}


def test_fill_classification_matches_or_fails_closed() -> None:
    for case in _vectors("charges.json")["classify"]:
        key = (case["symbol"], case["exchange"])
        python = indian_charges.classify_fill(case["symbol"], case["exchange"], case["product"])
        if key in FAIL_CLOSED_FILLS:
            with pytest.raises(ValueError) as refused:
                native.charges_classify_fill(case["symbol"], case["exchange"], case["product"])
            assert _code(refused.value) == FAIL_CLOSED_FILLS[key]
        else:
            assert native.charges_classify_fill(case["symbol"], case["exchange"], case["product"]) == python


def test_practice_fills_match_or_fail_closed() -> None:
    for case in _vectors("charges.json")["practice_fills"]:
        key = (case["symbol"], case["exchange"])
        args = (
            case["symbol"],
            case["exchange"],
            case["product"],
            case["action"],
            case["quantity"],
            case["price"],
            case["on"],
        )
        if key in FAIL_CLOSED_FILLS:
            with pytest.raises(ValueError) as refused:
                native.charges_practice_fill(*args)
            assert _code(refused.value) == FAIL_CLOSED_FILLS[key]
            continue
        python = indian_charges.estimate_practice_fill(
            symbol=case["symbol"],
            exchange=case["exchange"],
            product=case["product"],
            action=case["action"],
            quantity=case["quantity"],
            price=Decimal(case["price"]),
            on=date.fromisoformat(case["on"]),
        )
        assert native.charges_practice_fill(*args) == _breakdown(python), case


def test_exercise_stt_matches_the_python() -> None:
    for case in _vectors("charges.json")["exercise_stt"]:
        python = indian_charges.option_exercise_stt(
            segment=case["segment"],
            settlement_value=Decimal(case["settlement_value"]),
            on=date.fromisoformat(case["on"]),
        )
        assert native.charges_exercise_stt(case["segment"], case["settlement_value"], case["on"]) == str(python)


# ---------------------------------------------------------------------------
# Freeze, lots, expiry, status
# ---------------------------------------------------------------------------


def test_freeze_quantities_match_the_python() -> None:
    freeze = _vectors("freeze.json")
    for case in freeze["resolve"]:
        python = qty_freeze.resolve_freeze_quantity(case["symbol"], case["broker_freeze_qty"])
        assert native.freeze_quantity(case["symbol"], case["broker_freeze_qty"]) == python
    for case in freeze["placeable"]:
        python = qty_freeze.max_placeable_quantity(case["symbol"], case["lot_size"] or 0, case["broker_freeze_qty"])
        assert native.freeze_max_placeable(case["symbol"], case["lot_size"], case["broker_freeze_qty"]) == python


def test_freeze_slices_match_the_python() -> None:
    for case in _vectors("freeze.json")["slices"]:
        python = qty_freeze.slice_order_quantities(
            case["symbol"], case["quantity"], case["lot_size"] or 0, case["broker_freeze_qty"]
        )
        try:
            rust = native.freeze_slices(case["symbol"], case["quantity"], case["lot_size"], case["broker_freeze_qty"])
        except ValueError:
            # The Python answers [] for anything it cannot slice.
            rust = []
        assert rust == python, case
        if rust:
            assert sum(rust) == case["quantity"]


# The Python lets these through without knowing the quantity is valid. An
# unknown freeze passes on stock F&O, as in the Python, until NSE's freeze
# file is loaded daily; it is refused on every other contract.
FAIL_CLOSED_ADMISSION = {"not_positive", "lot_unknown", "freeze_unknown"}


def test_quantity_admission_matches_or_fails_closed() -> None:
    for case in _vectors("freeze.json")["admission"]:
        symbol, quantity, lot, broker = case["symbol"], case["quantity"], case["lot_size"], case["broker_freeze_qty"]
        python = qty_freeze.quantity_admission_refusal(symbol, "", quantity, lot_size=lot, broker_freeze_qty=broker)
        rust = native.freeze_admit(symbol, quantity, lot, broker)
        if rust is not None and rust[0] == "freeze_unknown":
            assert native.freeze_contract_underlying(symbol) != "stock", case
        if python is None:
            assert rust is None or rust[0] in FAIL_CLOSED_ADMISSION, case
        elif rust is not None and rust[0] == "over_max":
            assert python == qty_freeze.over_max_refusal(symbol, rust[1]), case
        else:
            assert rust is not None and rust[0] == "lot_multiple", case
            assert python == qty_freeze.lot_multiple_refusal(rust[1]), case


def test_stock_contracts_pass_without_a_known_freeze() -> None:
    assert native.freeze_contract_underlying("RELIANCE26DEC261500CE") == "stock"
    assert native.freeze_admit("RELIANCE26DEC261500CE", 500, 500, None) is None
    assert qty_freeze.quantity_admission_refusal("RELIANCE26DEC261500CE", "", 500, lot_size=500) is None
    for symbol, underlying in [("SENSEX", "other"), ("BSEPOWER26DECFUT", "index"), ("CRUDEOIL26DECFUT", "other")]:
        assert native.freeze_contract_underlying(symbol) == underlying, symbol
        assert native.freeze_admit(symbol, 100, 100, None) == ("freeze_unknown", None), symbol


# The layout of NSE's quantity-freeze file (qtyfreeze.csv): byte-order mark,
# padded fields, CRLF. The quantities are for illustration.
NSE_FREEZE_FILE = (
    "\ufeffS.No.,SYMBOL    ,VOL_FRZ_QTY    \r\n"
    "1    ,BANKNIFTY ,600            \r\n"
    "4    ,NIFTY     ,1800           \r\n"
    "8    ,BAJAJ-AUTO,3750           \r\n"
    "9    ,M&M       ,8400           \r\n"
    "\r\n"
)


def test_nse_freeze_file_reads_or_refuses_whole() -> None:
    assert native.freeze_parse_nse_file(NSE_FREEZE_FILE) == {
        "BANKNIFTY": 600,
        "NIFTY": 1800,
        "BAJAJ-AUTO": 3750,
        "M&M": 8400,
    }
    for text, code, line in [
        ("", "bad_header", 1),
        ("S.No.,SYMBOL,VOL_FRZ_QTY\n", "no_rows", 1),
        ("S.No.,SYMBOL,VOL_FRZ_QTY\n1,NIFTY,1800\n2,BANKNIFTY,0\n", "zero_limit", 3),
        ("S.No.,SYMBOL,VOL_FRZ_QTY\n1,NIFTY,1800\n2,NIFTY,1800\n", "duplicate_symbol", 3),
        ("S.No.,SYMBOL,VOL_FRZ_QTY\n1,NIFTY,1,800\n", "bad_row", 2),
    ]:
        with pytest.raises(ValueError) as refused:
            native.freeze_parse_nse_file(text)
        assert refused.value.args == (code, line), text


def test_commodity_futures_may_price_below_zero() -> None:
    on = "2026-12-14"
    # A protective sell on an MCX future priced below zero sits below its
    # trigger; on any other contract a sell limit never falls below a tick.
    assert native.order_stop_loss_limit_price("CRUDEOIL26DECFUT", "MCX", "SELL", "-20", on, tick="0.5") == "-21.00"
    assert native.order_stop_loss_limit_price("CRUDEOIL26DECFUT", "MCX", "BUY", "-20", on, tick="0.5") == "-19.00"
    assert native.order_stop_loss_limit_price("NIFTY26DECFUT", "NFO", "SELL", "0.05", on) == "0.05"
    # The Practice market cap moves against the order below zero too.
    assert native.order_market_price_cap("-10", "BUY") == "-9.70"
    assert native.order_market_price_cap("-10", "SELL") == "-10.30"


def test_stt_is_rounded_per_fill_to_the_paisa() -> None:
    def stt(value: str) -> str:
        rust = native.charges_leg("NSE", "equity_intraday", value, "SELL", "2026-12-14")
        python = indian_charges.calculate_leg(
            exchange="NSE",
            segment="equity_intraday",
            trade_value=Decimal(value),
            is_buy=False,
            on=date(2026, 12, 14),
        )
        assert rust["stt"] == str(python.stt), value
        return rust["stt"]

    # Half a paisa rounds up, per fill: two fills of 20 owe 2 paise, one of 40 owes 1.
    assert stt("20") == "0.01"
    assert stt("19.98") == "0.00"
    assert stt("40") == "0.01"


def test_lot_lookups_match_the_python() -> None:
    for case in _vectors("lots.json")["lookups"]:
        assert native.lot_size(case["symbol"]) == lot_sizes.get_lot_size_sync(case["symbol"])


def test_contract_expiry_dates_match_the_python() -> None:
    for case in _vectors("expiry.json")["contract_expiry"]:
        python = index_expiry.contract_expiry_date(case["expiry"], case["exchange"])
        rust = native.contract_expiry_date(case["expiry"], case["exchange"])
        assert rust == (python.isoformat() if python else None), case


def test_order_statuses_match_the_python() -> None:
    for case in _vectors("status.json")["cases"]:
        python = reconciliation.normalise_order_status(
            case["raw"], quantity=case["quantity"], filled_quantity=case["filled_quantity"]
        )
        assert native.order_status(case["raw"], case["quantity"], case["filled_quantity"]) == python, case
