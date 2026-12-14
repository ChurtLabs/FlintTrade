"""The Rust order maths give the recorded answers over the golden vectors.

Inputs and answers come from ``crates/core/tests/vectors/orders/``, recorded
from the Python copies before they were deleted. Every caller now reaches
these functions through ``flinttrade_native``, so the vectors are the record
of what the Python answered.

Where the Rust refuses an input the Python guessed at (an unknown exchange, a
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
from flinttrade_core import order_rules as rules

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "orders"
TABLES = ROOT / "packages" / "core" / "core" / "src" / "flinttrade_core" / "data"


@cache
def _vectors(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / name).read_text(encoding="utf-8"))


def _code(error: ValueError) -> str:
    return error.args[0]


# ---------------------------------------------------------------------------
# Tables: the embedded copies hold what the recorded answers need
# ---------------------------------------------------------------------------


def test_freeze_tables_hold_the_index_limits() -> None:
    tables = native.freeze_tables()
    assert set(tables) == {"nse_index", "bse_index_options", "bse_index_futures"}
    for case in _vectors("freeze.json")["resolve"]:
        if case["broker_freeze_qty"] is None and case["freeze"] is not None:
            assert native.freeze_quantity(case["symbol"], None) == case["freeze"], case


def test_lot_table_answers_the_recorded_lookups() -> None:
    table = native.lot_sizes()
    for case in _vectors("lots.json")["lookups"]:
        assert table.get(case["symbol"].strip().upper()) == case["lot_size"], case


def test_expiry_weekdays_match_the_recording() -> None:
    assert native.expiry_weekdays() == _vectors("expiry.json")["weekdays"]


def test_charge_rates_match_the_shared_table() -> None:
    table = json.loads((TABLES / "indian_charges.json").read_text(encoding="utf-8"))["rates"]
    rust = native.charges_rates()
    assert len(rust) == len(table)
    for found, expected in zip(rust, table, strict=True):
        for key in ("exchange", "segment", "component", "side", "basis", "citation", "effective_from"):
            assert found[key] == str(expected[key]), (key, expected)
        assert found["effective_to"] == expected.get("effective_to")
        # Same values; the Rust may write a rate with fewer trailing zeros.
        assert Decimal(found["rate"]) == Decimal(str(expected["rate"]))
        assert Decimal(found["per_contract_inr"]) == Decimal(str(expected["per_contract_inr"]))


def test_charge_rate_lookup_picks_the_row_in_force() -> None:
    sebi = native.charges_rate("ANY", "any", "sebi", "buy", "2026-12-14")
    assert sebi is not None and Decimal(sebi["rate"]) == Decimal("0.000001")
    stt = native.charges_rate("NSE", "equity_options", "stt", "sell", "2026-12-14")
    assert stt is not None and stt["segment"] == "equity_options"
    with pytest.raises(ValueError, match="unknown_exchange"):
        native.charges_rate("CDS", "any", "sebi", "buy", "2026-12-14")


def test_status_codes_cover_the_recorded_answers() -> None:
    codes = dict(native.order_status_codes())
    assert {case["status"] for case in _vectors("status.json")["cases"]} <= set(codes)
    assert set(dict(native.order_status_aliases()).values()) <= set(codes)
    assert {code for code, terminal in codes.items() if terminal} == {
        "COMPLETE",
        "CANCELLED",
        "REJECTED",
        "EXPIRED",
        "CLOSED",
    }


def test_rule_ids_match_the_table() -> None:
    table = json.loads((TABLES / "order_rules.json").read_text(encoding="utf-8"))
    assert native.order_rule_ids() == [row["id"] for row in table["rules"]]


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
def test_rules_match_the_recording(section: str) -> None:
    cases = _vectors("rules.json")[section]
    if section == "cases":
        assert len(cases) == 37
    for case in cases:
        # Through the order_rules adapter every caller uses, and straight.
        adapter = rules.results_payload(
            rules.evaluate(rules.facts_from_order(case["order"], **case["context"]), on=date.fromisoformat(case["on"]))
        )
        assert _evaluate(case["facts"], case["on"]) == adapter == case["expected"], case["name"]


def test_stop_loss_limits_match_the_recording() -> None:
    for case in _vectors("rules.json")["stop_loss_limits"]:
        extra = {key: case[key] for key in ("broker", "product") if key in case}
        adapter = rules.stop_loss_limit_price(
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
        assert rust == str(adapter) == case["limit"], case


def test_market_price_caps_match_the_recording() -> None:
    for case in _vectors("rules.json")["market_price_caps"]:
        adapter = rules.market_price_cap(Decimal(case["reference"]), case["action"])
        assert native.order_market_price_cap(case["reference"], case["action"]) == str(adapter) == case["cap"]


FAIL_CLOSED_KINDS = {("RELIANCE", "NFO"), ("", "NFO"), ("NIFTY", "NSE_INDEX")}


def test_instrument_kinds_match_or_fail_closed() -> None:
    for case in _vectors("rules.json")["classify"]:
        symbol, exchange = case["symbol"], case["exchange"]
        if (symbol, exchange) in FAIL_CLOSED_KINDS:
            with pytest.raises(ValueError) as refused:
                native.order_instrument_kind(symbol, exchange)
            assert _code(refused.value) in {"unknown_instrument", "quote_only"}
        else:
            assert native.order_instrument_kind(symbol, exchange) == case["kind"]


def test_order_types_match_or_fail_closed() -> None:
    for case in _vectors("rules.json")["order_types"]:
        python = case["normalised"]
        if python in {"MARKET", "LIMIT", "SL", "SL-M"}:
            assert native.order_normalise_type(case["raw"]) == python
        else:
            with pytest.raises(ValueError, match="unknown_order_type"):
                native.order_normalise_type(case["raw"])


def test_exit_open_quantities_match_the_recording() -> None:
    for case in _vectors("rules.json")["exit_open_quantities"]:
        python = case["open_quantity"]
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


def _recorded(expected: dict[str, str]) -> dict[str, str]:
    found = {key: value for key, value in expected.items() if key != "exchange_label"}
    found["exchange"] = expected["exchange_label"].removesuffix(" transaction")
    return found


def _same_money(rust: dict[str, str], expected: dict[str, str]) -> bool:
    recorded = _recorded(expected)
    return rust.keys() == recorded.keys() and all(
        rust[key] == recorded[key] if key == "exchange" else Decimal(rust[key]) == Decimal(recorded[key])
        for key in recorded
    )


def test_charge_legs_match_the_recording() -> None:
    for case in _vectors("charges.json")["legs"]:
        rust = native.charges_leg(
            case["exchange"],
            case["segment"],
            case["trade_value"],
            "BUY" if case["is_buy"] else "SELL",
            case["on"],
            brokerage=case["brokerage"],
            contracts=case["contracts"],
        )
        assert _same_money(rust, case["expected"]), case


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
        python = (case["rate_exchange"], case["segment"])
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
        assert _same_money(native.charges_practice_fill(*args), case["expected"]), case


def test_exercise_stt_matches_the_recording() -> None:
    for case in _vectors("charges.json")["exercise_stt"]:
        rust = native.charges_exercise_stt(case["segment"], case["settlement_value"], case["on"])
        assert Decimal(rust) == Decimal(case["stt"]), case


def test_break_even_points_match_the_recording() -> None:
    for case in _vectors("charges.json")["break_even"]:
        rust = native.charges_break_even(
            case["statutory_round_trip"], case["spread"], case["brokerage"], case["lot_size"]
        )
        # The Python divided to 28 significant digits; compare to 20 places.
        assert round(Decimal(rust), 20) == round(Decimal(case["points"]), 20), case
    with pytest.raises(ValueError, match="invalid_lot_size"):
        native.charges_break_even("1", "1", "1", 0)


# ---------------------------------------------------------------------------
# Freeze, lots, expiry, status
# ---------------------------------------------------------------------------


def test_freeze_quantities_match_the_recording() -> None:
    freeze = _vectors("freeze.json")
    for case in freeze["resolve"]:
        assert native.freeze_quantity(case["symbol"], case["broker_freeze_qty"]) == case["freeze"], case
    for case in freeze["placeable"]:
        found = native.freeze_max_placeable(case["symbol"], case["lot_size"], case["broker_freeze_qty"])
        assert found == case["placeable"], case


def test_freeze_slices_match_the_recording() -> None:
    for case in _vectors("freeze.json")["slices"]:
        try:
            rust = native.freeze_slices(case["symbol"], case["quantity"], case["lot_size"], case["broker_freeze_qty"])
        except ValueError:
            # The Python answered [] for anything it could not slice.
            rust = []
        assert rust == case["slices"], case
        if rust:
            assert sum(rust) == case["quantity"]


# The Python let these through without knowing the quantity was valid. An
# unknown freeze passes on stock F&O, as in the Python, until NSE's freeze
# file is loaded daily; it is refused on every other contract.
FAIL_CLOSED_ADMISSION = {"not_positive", "lot_unknown", "freeze_unknown"}


def test_quantity_admission_matches_or_fails_closed() -> None:
    for case in _vectors("freeze.json")["admission"]:
        symbol, quantity, lot, broker = case["symbol"], case["quantity"], case["lot_size"], case["broker_freeze_qty"]
        rust = native.freeze_admit(symbol, quantity, lot, broker)
        if rust is not None and rust[0] == "freeze_unknown":
            assert native.freeze_contract_underlying(symbol) != "stock", case
        if case["outcome"] == "allow":
            assert rust is None or rust[0] in FAIL_CLOSED_ADMISSION, case
        else:
            assert rust == (case["outcome"], case["value"]), case


def test_stock_contracts_pass_without_a_known_freeze() -> None:
    assert native.freeze_contract_underlying("RELIANCE26DEC261500CE") == "stock"
    assert native.freeze_admit("RELIANCE26DEC261500CE", 500, 500, None) is None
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
        return native.charges_leg("NSE", "equity_intraday", value, "SELL", "2026-12-14")["stt"]

    # Half a paisa rounds up, per fill: two fills of 20 owe 2 paise, one of 40 owes 1.
    assert stt("20") == "0.01"
    assert stt("19.98") == "0.00"
    assert stt("40") == "0.01"


def test_lot_lookups_match_the_recording() -> None:
    for case in _vectors("lots.json")["lookups"]:
        assert native.lot_size(case["symbol"]) == case["lot_size"], case


def test_contract_expiry_dates_match_the_recording() -> None:
    for case in _vectors("expiry.json")["contract_expiry"]:
        assert native.contract_expiry_date(case["expiry"], case["exchange"]) == case["date"], case


def test_order_statuses_match_the_recording() -> None:
    for case in _vectors("status.json")["cases"]:
        assert native.order_status(case["raw"], case["quantity"], case["filled_quantity"]) == case["status"], case
