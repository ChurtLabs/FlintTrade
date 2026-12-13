"""Record golden vectors for flinttrade-core's ``orders`` module from today's Python.

Run from the repository root:

    uv run python scripts/record_core_vectors/orders.py

It writes JSON files under ``crates/core/tests/vectors/orders/``. Each file
holds inputs and the answers today's Python gives for them. The Rust tests in
``crates/core/tests/orders_vectors.rs`` replay them, and
``packages/core/native/tests/test_native_orders.py`` checks Rust against the
same Python functions. Recording again must give byte-identical files unless
the Python behaviour or a table changed; review any diff before committing.

Sources recorded:

* ``flinttrade_core.order_rules`` with its 37-case fixture, as-is
* ``flinttrade_core.indian_charges``
* ``flinttrade_engine.qty_freeze``
* ``flinttrade_screener.lot_sizes`` (the static table only)
* ``flinttrade_core.index_expiry``
* ``flinttrade_gateway.reconciliation.normalise_order_status``
"""

from __future__ import annotations

import itertools
import json
from datetime import date, timedelta
from decimal import Decimal
from pathlib import Path
from typing import Any

from flinttrade_core import index_expiry, indian_charges, order_rules as rules
from flinttrade_engine import qty_freeze
from flinttrade_gateway import reconciliation
from flinttrade_screener import lot_sizes

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "orders"
FIXTURE = ROOT / "packages" / "core" / "core" / "tests" / "fixtures" / "order_rules_cases.json"


def _dec(value: Decimal | None) -> str | None:
    return None if value is None else str(value)


def _write(name: str, payload: dict[str, Any]) -> None:
    """Write one vector file: one top-level key per line, one list item per line."""
    OUT.mkdir(parents=True, exist_ok=True)
    parts = []
    for key, value in payload.items():
        head = json.dumps(key, ensure_ascii=False) + ": "
        if isinstance(value, list):
            items = ",\n  ".join(json.dumps(item, ensure_ascii=False) for item in value)
            parts.append(head + ("[\n  " + items + "\n ]" if value else "[]"))
        else:
            parts.append(head + json.dumps(value, ensure_ascii=False))
    (OUT / name).write_text("{\n " + ",\n ".join(parts) + "\n}\n", encoding="utf-8")


def _facts_json(facts: rules.OrderFacts) -> dict[str, Any]:
    return {
        "symbol": facts.symbol,
        "exchange": facts.exchange,
        "order_type": facts.order_type,
        "action": facts.action,
        "price": _dec(facts.price),
        "trigger_price": _dec(facts.trigger_price),
        "last_price": _dec(facts.last_price),
        "broker": facts.broker,
        "broker_name": facts.broker_name,
        "expiry_day": facts.expiry_day,
        "has_stop_loss_or_target": facts.has_stop_loss_or_target,
        "instrument": facts.instrument,
        "product": facts.product,
        "traded_today": facts.traded_today,
        "at_minutes": facts.at_minutes,
        "circuit_low": _dec(facts.circuit_low),
        "circuit_high": _dec(facts.circuit_high),
        "quantity": facts.quantity,
        "exit_only": facts.exit_only,
        "open_quantity": facts.open_quantity,
    }


def _case(name: str, on: str, order: dict[str, Any], context: dict[str, Any]) -> dict[str, Any]:
    facts = rules.facts_from_order(order, **context)
    results = rules.evaluate(facts, on=date.fromisoformat(on))
    return {
        "name": name,
        "on": on,
        "order": order,
        "context": context,
        "facts": _facts_json(facts),
        "expected": rules.results_payload(results),
    }


# ---------------------------------------------------------------------------
# Order rules
# ---------------------------------------------------------------------------


def record_rules() -> None:
    fixture = json.loads(FIXTURE.read_text(encoding="utf-8"))
    cases = []
    for raw in fixture["cases"]:
        recorded = _case(raw["name"], raw["on"], raw["order"], raw["context"])
        assert recorded["expected"] == raw["expected"], raw["name"]
        cases.append(recorded)
    assert len(cases) == 37

    # A grid beyond the fixture: every exchange, order type and broker the
    # table scopes, on dates either side of the rule changes.
    extra = []
    symbols = [
        ("NIFTY25NOV2624000CE", "NFO"),
        ("NIFTY26DEC2624000PE", "NSE_FO"),
        ("BANKNIFTY30DEC2652000CE", "NFO"),
        ("NIFTY26DECFUT", "NFO"),
        ("SENSEX27NOV2680000CE", "BFO"),
        ("SENSEX04DEC2680000PE", "BFO"),
        ("BANKEX26DECFUT", "BFO"),
        ("CRUDEOIL26DECFUT", "MCX"),
        ("RELIANCE", "NSE"),
        ("TATACONSUMCE", "NSE"),
        ("SBIN", "BSE"),
    ]
    order_types = ["MARKET", "LIMIT", "SL", "SL-M"]
    brokers = [("all", ""), ("dhan", "Dhan"), ("kotakneo", "Kotak Neo"), ("practice", "Practice"), ("upstox", "Upstox")]
    days = ["2025-08-03", "2026-04-28", "2026-11-27", "2026-12-04"]
    count = 0
    for (symbol, exchange), order_type, (broker, broker_name), on in itertools.product(
        symbols, order_types, brokers, days
    ):
        count += 1
        price = "105.5" if count % 3 else "160"
        order: dict[str, Any] = {
            "symbol": symbol,
            "exchange": exchange,
            "action": "BUY" if count % 2 else "SELL",
            "pricetype": order_type,
        }
        if order_type not in {"MARKET", "MKT"}:
            order["price"] = price
        if order_type in {"SL", "SL-M", "STOP_LIMIT"}:
            order["trigger_price"] = "100" if count % 4 else price
        if count % 5 == 0:
            order["stop_loss_price"] = "90"
        if count % 7 == 0:
            order["product"] = "MIS"
        context: dict[str, Any] = {
            "broker": broker,
            "broker_name": broker_name,
            "last_price": "100" if count % 6 else "4",
        }
        if count % 11 == 0:
            context["traded_today"] = False
        if count % 13 == 0:
            context["at_minutes"] = 15 * 60 + 22
        if count % 17 == 0:
            context.update({"circuit_low": "80", "circuit_high": "120"})
        extra.append(_case(f"grid {count}", on, order, context))

    # Exit tickets: position closed and quantity capped.
    for net, action, quantity in [
        (0, "SELL", 65),
        (130, "SELL", 65),
        (130, "SELL", 195),
        (-65, "BUY", 130),
        (65, "BUY", 65),
    ]:
        order = {
            "symbol": "NIFTY25NOV2624000CE",
            "exchange": "NFO",
            "action": action,
            "pricetype": "LIMIT",
            "price": "100",
            "quantity": quantity,
            "exit_only": True,
        }
        context = {"open_quantity": rules.exit_open_quantity(net, action)}
        extra.append(_case(f"exit {net} {action} {quantity}", "2026-11-20", order, context))

    stop_loss_limits = []
    for raw in fixture["stop_loss_limits"]:
        stop_loss_limits.append(dict(raw))
    for (symbol, exchange), side, trigger, on, tick in itertools.product(
        [
            ("SENSEX27NOV2680000CE", "BFO"),
            ("NIFTY25NOV2624000CE", "NFO"),
            ("NIFTY26DECFUT", "NFO"),
            ("RELIANCE", "NSE"),
            ("CRUDEOIL26DECFUT", "MCX"),
        ],
        ["SELL", "BUY"],
        ["0.35", "7.5", "33.33", "50", "50.05", "249.95", "1999.9", "22000"],
        ["2026-11-20", "2026-11-27"],
        ["0.05", "0.01", "0.10"],
    ):
        limit = rules.stop_loss_limit_price(
            symbol, exchange, side, Decimal(trigger), tick=Decimal(tick), on=date.fromisoformat(on)
        )
        stop_loss_limits.append(
            {
                "symbol": symbol,
                "exchange": exchange,
                "exit_action": side,
                "trigger": trigger,
                "on": on,
                "tick": tick,
                "limit": str(limit),
            }
        )
    for raw in stop_loss_limits:
        raw.setdefault("tick", "0.05")
        limit = rules.stop_loss_limit_price(
            raw["symbol"],
            raw["exchange"],
            raw["exit_action"],
            Decimal(raw["trigger"]),
            broker=raw.get("broker", "all"),
            product=raw.get("product", ""),
            tick=Decimal(raw["tick"]),
            on=date.fromisoformat(raw["on"]),
        )
        assert str(limit) == raw["limit"], raw

    price_bands = []
    for reference, pct, floor in itertools.product(
        ["0.05", "1", "4", "10", "33.33", "49.95", "50", "100", "1234.56"], [40, 20], [20, 10]
    ):
        low, high = rules.price_band(Decimal(reference), {"band_pct": pct, "min_band_inr": floor})
        price_bands.append(
            {
                "reference": reference,
                "band_pct": str(pct),
                "min_band_inr": str(floor),
                "low": str(low),
                "high": str(high),
            }
        )

    gaps = []
    for trigger in ["0.05", "10", "49.99", "50", "50.01", "123.45", "1000"]:
        gap = rules.max_stop_limit_gap(
            Decimal(trigger), {"max_gap_pct": 20, "min_gap_inr": 10, "flat_gap_up_to_trigger_inr": 50}
        )
        gaps.append(
            {
                "trigger": trigger,
                "max_gap_pct": "20",
                "min_gap_inr": "10",
                "flat_gap_up_to_trigger_inr": "50",
                "gap": str(gap),
            }
        )

    caps = []
    for reference, action in itertools.product(["0.05", "1", "33.33", "100", "24567.85"], ["BUY", "SELL"]):
        caps.append(
            {"reference": reference, "action": action, "cap": str(rules.market_price_cap(Decimal(reference), action))}
        )

    bands = []
    kotak = rules.rule_by_id("kotak-market-price-protection")
    for reference, option in itertools.product(
        ["0.5", "1", "4.99", "5", "9.99", "10", "99", "100", "499", "500", "1000"], [True, False]
    ):
        bands.append(
            {
                "reference": reference,
                "option": option,
                "label": rules.market_band_label(Decimal(reference), kotak.parameters, option=option),
            }
        )

    classify = []
    for symbol, exchange in [
        ("NIFTY25NOV2624000CE", "NFO"),
        ("NIFTY25NOV2624000CE", "NSE"),
        ("RELIANCE", "NSE"),
        ("RELIANCE", "NFO"),
        ("TATACONSUMCE", "NSE"),
        ("NIFTY 24000 CE", "NFO"),
        ("NIFTY24000PE", "NFO"),
        ("NIFTY26DECFUT", "NFO"),
        ("SENSEX27NOV2680000CE", "BFO"),
        ("SENSEX5027NOV2680000PE", "BSE_FO"),
        ("BANKNIFTY30DEC2652000CE", "NSE_FNO"),
        ("CRUDEOIL26DECFUT", "MCX"),
        ("GOLD26DEC2675000CE", "MCX"),
        ("USDINR26DECFUT", "CDS"),
        ("BSEPOWER26SEP26500CE", "BFO"),
        ("NIFTYNXT5026DECFUT", "NFO"),
        ("NIFTY26DEC24500.5CE", "NFO"),
        ("NIFTY 24500 PUT", "NFO"),
        ("SBIN", "BSE"),
        ("NIFTY", "NSE_INDEX"),
        ("", "NFO"),
        ("M&M26DECFUT", "NFO"),
        ("M&M26DEC263000CE", "NFO"),
        ("NIFTYDEC26FUT", "NFO"),
    ]:
        expiry = rules.contract_expiry(symbol)
        classify.append(
            {
                "symbol": symbol,
                "exchange": exchange,
                "family": rules.exchange_family(exchange),
                "kind": rules.instrument_kind(symbol, exchange),
                "underlying": rules.underlying_of(symbol),
                "contract_expiry": expiry.isoformat() if expiry else None,
            }
        )

    order_types_out = [
        {"raw": raw, "normalised": rules.normalise_order_type(raw)}
        for raw in [
            "MARKET",
            "mkt",
            "Limit",
            "LMT",
            "SL",
            "SL-L",
            "sl_limit",
            "STOP_LIMIT",
            "stop loss",
            "SL-M",
            "SLM",
            "sl_m",
            "STOP",
            "STOP_LOSS_MARKET",
            "",
            "BRACKET",
            "ICEBERG",
        ]
    ]
    exits = [
        {"net_quantity": net, "action": action, "open_quantity": rules.exit_open_quantity(net, action)}
        for net, action in itertools.product([-130, -1, 0, 1, 65], ["BUY", "SELL", "buy", ""])
    ]

    _write(
        "rules.json",
        {
            "source": "flinttrade_core.order_rules with packages/core/core/tests/fixtures/order_rules_cases.json",
            "cases": cases,
            "extra_cases": extra,
            "stop_loss_limits": stop_loss_limits,
            "price_bands": price_bands,
            "stop_limit_gaps": gaps,
            "market_price_caps": caps,
            "market_bands": bands,
            "classify": classify,
            "order_types": order_types_out,
            "exit_open_quantities": exits,
        },
    )


# ---------------------------------------------------------------------------
# Charges
# ---------------------------------------------------------------------------


def _breakdown(result: indian_charges.ChargeBreakdown) -> dict[str, str]:
    return {
        "stt": str(result.stt),
        "exchange_charges": str(result.exchange_charges),
        "exchange_label": result.exchange_label,
        "sebi_fee": str(result.sebi_fee),
        "stamp_duty": str(result.stamp_duty),
        "gst": str(result.gst),
        "brokerage": str(result.brokerage),
        "total": str(result.total),
    }


def record_charges() -> None:
    segments = {
        "NSE": ["equity_delivery", "equity_intraday", "equity_futures", "equity_options"],
        "BSE": [
            "equity_delivery",
            "equity_intraday",
            "equity_futures",
            "equity_options",
            "sensex_options",
            "bankex_options",
            "sensex50_options",
        ],
        "MCX": ["commodity_futures", "commodity_options"],
    }
    days = ["2004-01-01", "2024-09-30", "2024-10-01", "2026-02-28", "2026-03-01", "2026-04-01"]
    values = ["0.05", "1234.5", "1500000.75"]
    legs = []
    for (exchange, names), on, value, is_buy, brokerage in itertools.product(
        segments.items(), days, values, [True, False], ["0", "20"]
    ):
        for segment in names:
            result = indian_charges.calculate_leg(
                exchange=exchange,
                segment=segment,
                trade_value=Decimal(value),
                is_buy=is_buy,
                on=date.fromisoformat(on),
                brokerage=Decimal(brokerage),
            )
            legs.append(
                {
                    "exchange": exchange,
                    "segment": segment,
                    "trade_value": value,
                    "is_buy": is_buy,
                    "on": on,
                    "brokerage": brokerage,
                    "contracts": 0,
                    "expected": _breakdown(result),
                }
            )

    fills = []
    fill_inputs = [
        ("RELIANCE", "NSE", "CNC"),
        ("RELIANCE", "NSE", "MIS"),
        ("RELIANCE", "NSE", ""),
        ("SBIN", "BSE", "CNC"),
        ("SBIN", "BSE", "MIS"),
        ("NIFTY26DECFUT", "NFO", "NRML"),
        ("NIFTY26DECFUT", "NFO", "MIS"),
        ("NIFTY25NOV2624000CE", "NFO", "MIS"),
        ("BANKNIFTY30DEC2652000PE", "NSE_FO", "NRML"),
        ("SENSEX27NOV2680000CE", "BFO", "MIS"),
        ("BANKEX26DEC2660000PE", "BFO", "NRML"),
        ("SENSEX5027NOV2680000CE", "BFO", "MIS"),
        ("BANKEX26DECFUT", "BFO", "NRML"),
        ("RELIANCE26DEC261500CE", "BFO", "NRML"),
        ("CRUDEOIL26DECFUT", "MCX", "NRML"),
        ("CRUDEOIL26DEC266000CE", "MCX", "NRML"),
        ("TATACONSUMCE", "NSE", "CNC"),
        ("USDINR26DECFUT", "CDS", "NRML"),
        ("RELIANCE", "NSE_EQ", "CNC"),
    ]
    for (symbol, exchange, product), action, on, (price, quantity) in itertools.product(
        fill_inputs,
        ["BUY", "SELL"],
        ["2026-03-31", "2026-04-01", "2026-12-13"],
        [("101.35", 65), ("24567.8", 75), ("0.05", 1), ("2450", 1000)],
    ):
        rate_exchange, segment = indian_charges.classify_fill(symbol, exchange, product)
        result = indian_charges.estimate_practice_fill(
            symbol=symbol,
            exchange=exchange,
            product=product,
            action=action,
            quantity=quantity,
            price=price,
            on=date.fromisoformat(on),
        )
        fills.append(
            {
                "symbol": symbol,
                "exchange": exchange,
                "product": product,
                "action": action,
                "quantity": quantity,
                "price": price,
                "on": on,
                "rate_exchange": rate_exchange,
                "segment": segment,
                "expected": _breakdown(result),
            }
        )

    classify = []
    for symbol, exchange, product in fill_inputs + [
        ("NIFTY25NOV2624000CE", "XYZ", "MIS"),
        ("RELIANCE", "NSE_INDEX", "CNC"),
        ("GOLD", "MCX", "NRML"),
        ("NIFTY", "NFO", "NRML"),
    ]:
        rate_exchange, segment = indian_charges.classify_fill(symbol, exchange, product)
        classify.append(
            {
                "symbol": symbol,
                "exchange": exchange,
                "product": product,
                "rate_exchange": rate_exchange,
                "segment": segment,
            }
        )

    exercise = []
    for segment, value, on in itertools.product(
        ["equity_options", "sensex_options", "bankex_options", "sensex50_options"],
        ["100000", "2456789.55", "0.05"],
        ["2026-03-31", "2026-04-01"],
    ):
        exercise.append(
            {
                "segment": segment,
                "settlement_value": value,
                "on": on,
                "stt": str(
                    indian_charges.option_exercise_stt(
                        segment=segment, settlement_value=Decimal(value), on=date.fromisoformat(on)
                    )
                ),
            }
        )

    break_even = []
    for statutory, spread, brokerage, lot in [
        ("123.45", "6.5", "40", 65),
        ("10", "0", "0", 3),
        ("1", "1", "1", 7),
        ("99.99", "0.05", "20", 1),
    ]:
        points = indian_charges.break_even_points(
            statutory_round_trip=Decimal(statutory), spread=Decimal(spread), brokerage=Decimal(brokerage), lot_size=lot
        )
        break_even.append(
            {
                "statutory_round_trip": statutory,
                "spread": spread,
                "brokerage": brokerage,
                "lot_size": lot,
                "points": str(points),
            }
        )

    _write(
        "charges.json",
        {
            "source": "flinttrade_core.indian_charges with data/indian_charges.json",
            "legs": legs,
            "practice_fills": fills,
            "classify": classify,
            "exercise_stt": exercise,
            "break_even": break_even,
        },
    )


# ---------------------------------------------------------------------------
# Freeze quantities and lots
# ---------------------------------------------------------------------------


def _admission(symbol: str, quantity: int, lot: int | None, broker: int | None) -> dict[str, Any]:
    message = qty_freeze.quantity_admission_refusal(symbol, "", quantity, lot_size=lot, broker_freeze_qty=broker)
    if message is None:
        return {"outcome": "allow", "value": None, "message": None}
    if lot is not None and lot > 0:
        cap = qty_freeze.max_placeable_quantity(symbol, lot, broker)
        if cap is not None and message == qty_freeze.over_max_refusal(symbol, cap):
            return {"outcome": "over_max", "value": cap, "message": message}
        assert message == qty_freeze.lot_multiple_refusal(lot), message
        return {"outcome": "lot_multiple", "value": lot, "message": message}
    limit = qty_freeze.resolve_freeze_quantity(symbol, broker)
    assert limit is not None and message == qty_freeze.over_max_refusal(symbol, limit), message
    return {"outcome": "over_max", "value": limit, "message": message}


def record_freeze() -> None:
    symbols = [
        "NIFTY25NOV2624000CE",
        "NIFTY26DECFUT",
        "BANKNIFTY30DEC2652000PE",
        "FINNIFTY30DEC2624000CE",
        "MIDCPNIFTY30DEC2613000CE",
        "NIFTYNXT5030DEC2670000CE",
        "SENSEX27NOV2680000CE",
        "SENSEX26DECFUT",
        "SENSEX5027NOV2680000CE",
        "BANKEX26DECFUT",
        "RELIANCE26DEC261500CE",
        "nifty 24000 ce",
        "",
        "SENSEX",
    ]
    lots = [None, 0, 1, 20, 65, 75, 2000]
    brokers = [None, 0, 1755]
    quantities = [0, 1, 65, 1755, 1800, 3510, 3600, 6500]
    resolve = []
    for symbol, broker in itertools.product(symbols, brokers):
        resolve.append(
            {
                "symbol": symbol,
                "broker_freeze_qty": broker,
                "freeze": qty_freeze.resolve_freeze_quantity(symbol, broker),
            }
        )
    placeable = []
    slices = []
    admission = []
    for symbol, lot, broker in itertools.product(symbols, lots, brokers):
        placeable.append(
            {
                "symbol": symbol,
                "lot_size": lot,
                "broker_freeze_qty": broker,
                "placeable": qty_freeze.max_placeable_quantity(symbol, lot or 0, broker),
            }
        )
        for quantity in quantities:
            slices.append(
                {
                    "symbol": symbol,
                    "quantity": quantity,
                    "lot_size": lot,
                    "broker_freeze_qty": broker,
                    "slices": qty_freeze.slice_order_quantities(symbol, quantity, lot or 0, broker),
                }
            )
            admission.append(
                {
                    "symbol": symbol,
                    "quantity": quantity,
                    "lot_size": lot,
                    "broker_freeze_qty": broker,
                    **_admission(symbol, quantity, lot, broker),
                }
            )
    _write(
        "freeze.json",
        {
            "source": "flinttrade_engine.qty_freeze",
            "resolve": resolve,
            "placeable": placeable,
            "slices": slices,
            "admission": admission,
        },
    )

    lookups = [
        {"symbol": symbol, "lot_size": lot_sizes.get_lot_size_sync(symbol)}
        for symbol in sorted(lot_sizes.FALLBACK_LOT_SIZES) + ["gold ", "UNKNOWN", ""]
        if symbol not in {"NIFTY", "BANKNIFTY", "SENSEX"}
    ]
    _write(
        "lots.json", {"source": "flinttrade_screener.lot_sizes.get_lot_size_sync (static table)", "lookups": lookups}
    )


# ---------------------------------------------------------------------------
# Expiry dates
# ---------------------------------------------------------------------------


def record_expiry() -> None:
    codes = [
        "25NOV26",
        "5NOV26",
        "NOV26",
        "DEC26",
        "FEB28",
        "31FEB26",
        "29FEB28",
        "NOV2026",
        "XYZ26",
        "",
        "26dec26",
        "JAN27",
    ]
    exchanges = ["NFO", "NSE_FNO", "BFO", "BSE_FNO", "MCX", "NSE", ""]
    contract = []
    for code, exchange in itertools.product(codes, exchanges):
        found = index_expiry.contract_expiry_date(code, exchange)
        contract.append({"expiry": code, "exchange": exchange, "date": found.isoformat() if found else None})
    last = []
    for year, month, weekday in itertools.product([2024, 2026, 2027], range(1, 13), [1, 3]):
        last.append(
            {
                "year": year,
                "month": month,
                "weekday": weekday,
                "date": index_expiry.last_weekday_of_month(year, month, weekday).isoformat(),
            }
        )
    holidays = [date(2026, 11, 24), date(2026, 12, 25), date(2026, 12, 24)]
    previous = []
    start = date(2026, 11, 20)
    for offset in range(45):
        day = start + timedelta(days=offset)
        previous.append(
            {
                "day": day.isoformat(),
                "holidays": [h.isoformat() for h in holidays],
                "previous": index_expiry.previous_trading_day(day, holidays).isoformat(),
            }
        )
    _write(
        "expiry.json",
        {
            "source": "flinttrade_core.index_expiry",
            "weekdays": index_expiry.EXPIRY_WEEKDAY_BY_EXCHANGE,
            "contract_expiry": contract,
            "last_weekday": last,
            "previous_trading_day": previous,
        },
    )


# ---------------------------------------------------------------------------
# Order status
# ---------------------------------------------------------------------------


def record_status() -> None:
    raws = sorted(reconciliation._ORDER_STATUS_ALIASES)  # noqa: SLF001 - the table is the source
    raws += [
        "open",
        " Partially Filled ",
        "cancel-pending",
        "trigger/pending",
        "after market order req received",
        "",
        "  ",
        "BOGUS",
        "complete ",
        "Put Order Req Received",
    ]
    quantities = [(0, 0), (100, 0), (100, 50), (100, 100), (100, 150), (65, 1)]
    cases = []
    for raw, (quantity, filled) in itertools.product(raws, quantities):
        cases.append(
            {
                "raw": raw,
                "quantity": quantity,
                "filled_quantity": filled,
                "status": reconciliation.normalise_order_status(raw, quantity=quantity, filled_quantity=filled),
            }
        )
    _write("status.json", {"source": "flinttrade_gateway.reconciliation.normalise_order_status", "cases": cases})


def main() -> None:
    record_rules()
    record_charges()
    record_freeze()
    record_expiry()
    record_status()


if __name__ == "__main__":
    main()
