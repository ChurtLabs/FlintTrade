"""The Rust option-chain analytics against the golden vectors.

``scripts/record_core_vectors/chain.py`` recorded the screener's Python
answers into ``crates/core/tests/vectors/chain/`` before the Python copies
were deleted. Each case is replayed here through ``flinttrade_native.chain``
with rows built as plain attribute objects, the way the screener hands its
``StrikeData`` and ``OISnapshot`` rows over. Where Rust differs on purpose
the case holds ``rust`` and its row in the known-failures register in
docs/RUST.md, and that answer is the one checked. Floats compare by bits.
"""

from __future__ import annotations

import json
import math
import struct
from functools import cache
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import flinttrade_native._native as native
import flinttrade_native.chain as public
import pytest

pytestmark = pytest.mark.unit

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "chain"

COUNTS = {
    "positioning.json": 139,
    "analytics.json": 194,
    "smile.json": 78,
    "straddle.json": 88,
    "basis.json": 130,
    "gamma.json": 71,
    "portfolio.json": 100,
}


@cache
def _cases(name: str) -> list[dict[str, Any]]:
    return json.loads((VECTORS / name).read_text(encoding="utf-8"))["cases"]


def _f(value: Any) -> Any:  # noqa: ANN401
    """A vector value with ``{"$f": ...}`` read back into a float."""
    if isinstance(value, dict):
        if set(value) == {"$f"}:
            return float(value["$f"])
        return {k: _f(v) for k, v in value.items()}
    if isinstance(value, list):
        return [_f(v) for v in value]
    return value


def _bits(x: float) -> bytes:
    return struct.pack("<d", x)


def _same(want: Any, got: Any) -> bool:  # noqa: ANN401
    """Floats by bits (NaN equal to NaN), a float and an int by value,
    tuples as lists, the rest structurally."""
    if isinstance(want, dict) and set(want) == {"$f"}:
        want = float(want["$f"])
    if isinstance(want, bool) or isinstance(got, bool):
        return want is got
    if isinstance(want, float) and isinstance(got, float):
        if math.isnan(want):
            return math.isnan(got)
        return _bits(want) == _bits(got)
    if isinstance(want, (int, float)) and isinstance(got, (int, float)):
        return want == got
    if isinstance(want, list) and isinstance(got, (list, tuple)):
        return len(want) == len(got) and all(_same(w, g) for w, g in zip(want, got, strict=True))
    if isinstance(want, dict) and isinstance(got, dict):
        return want.keys() == got.keys() and all(_same(want[k], got[k]) for k in want)
    return want == got


def _expected(case: dict[str, Any]) -> Any:  # noqa: ANN401
    if "rust" in case:
        assert isinstance(case.get("register"), str), "a rust answer needs its register row"
        return case["rust"]
    return case["python"]


def _error(case: dict[str, Any]) -> dict[str, Any] | None:
    want = _expected(case)
    return want if isinstance(want, dict) and "error" in want else None


def _check(case: dict[str, Any], got: Any) -> None:  # noqa: ANN401
    want = _expected(case)
    assert _same(want, got), f"{case['fn']} {json.dumps(case['args'])[:400]}\n want {want}\n  got {got}"


def _strikes(rows: list[dict[str, Any]]) -> list[SimpleNamespace]:
    out = []
    for row in rows:
        fields = _f(row)
        fields["strike_price"] = fields.pop("strike")
        out.append(SimpleNamespace(**fields))
    return out


def _snapshots(rows: list[dict[str, Any]]) -> list[SimpleNamespace]:
    return [SimpleNamespace(**_f(row)) for row in rows]


def test_every_binding_is_public() -> None:
    names = sorted(n for n in dir(native) if n.startswith("chain_"))
    assert names == sorted(public.__all__)
    assert all(getattr(public, n) is getattr(native, n) for n in names)


@pytest.mark.parametrize(("name", "count"), sorted(COUNTS.items()))
def test_vector_counts(name: str, count: int) -> None:
    assert len(_cases(name)) == count


@pytest.mark.parametrize("case", _cases("positioning.json"))
def test_positioning(case: dict[str, Any]) -> None:
    a = case["args"]
    match case["fn"]:
        case "pcr":
            got = public.chain_pcr(_strikes(a["rows"]))
        case "oi_change":
            got = public.chain_oi_change(_strikes(a["current"]), _strikes(a["previous"]))
        case "support_resistance":
            got = public.chain_support_resistance(_strikes(a["rows"]))
        case "oi_spurt":
            got = public.chain_oi_spurt(_strikes(a["current"]), _strikes(a["previous"]), _f(a["threshold"]))
        case "top_oi_strikes":
            got = public.chain_top_oi_strikes(_strikes(a["rows"]), a["n"])
        case "oi_profile":
            previous = None if a["previous"] is None else _strikes(a["previous"])
            got = public.chain_oi_profile(_strikes(a["current"]), previous)
        case other:
            raise AssertionError(f"unknown fn {other}")
    _check(case, got)


@pytest.mark.parametrize("case", _cases("analytics.json"))
def test_analytics(case: dict[str, Any]) -> None:
    a = case["args"]
    rows = _snapshots(a.get("rows", []))
    match case["fn"]:
        case "oi_heatmap":
            got = public.chain_oi_heatmap(rows, a["n_strikes"], _f(a["spot"]))
            in_range = all(0.0 <= c[k] <= 100.0 for c in got["entries"] for k in ("ce_oi_pct", "pe_oi_pct"))
            if _error(case):
                # The screener's pydantic model refuses a percentage outside 0 to 100.
                assert not in_range
                return
            assert in_range
        case "oi_change_analysis":
            got = public.chain_oi_change_analysis(rows, a["price_change"])
        case "support_resistance_levels":
            got = public.chain_support_resistance_levels(rows)
        case "unusual_oi":
            got = public.chain_unusual_oi(rows, _f(a["threshold"]))
        case "oi_trend":
            got = public.chain_oi_trend([_snapshots(s) for s in a["history"]], a["n_sessions"])
        case other:
            raise AssertionError(f"unknown fn {other}")
    _check(case, got)


@pytest.mark.parametrize("case", _cases("smile.json"))
def test_smile(case: dict[str, Any]) -> None:
    a = _f(case["args"])
    match case["fn"]:
        case "iv_smile":
            got = public.chain_iv_smile(_strikes(case["args"]["rows"]), a["spot"])
        case "iv_skew":
            got = public.chain_iv_skew(_strikes(case["args"]["rows"]), a["spot"], a["atm_strike"])
        case "iv_percentile":
            got = public.chain_iv_percentile(a["current"], a["history"])
        case "iv_term_structure":
            expiries = [(d, None if ce is None or pe is None else (ce, pe)) for d, ce, pe in a["points"]]
            got = public.chain_iv_term_structure(expiries)
        case other:
            raise AssertionError(f"unknown fn {other}")
    _check(case, got)


@pytest.mark.parametrize("case", _cases("straddle.json"))
def test_straddles(case: dict[str, Any]) -> None:
    a = _f(case["args"])
    match case["fn"]:
        case "straddle_pnl":
            candles = [(c.get("time", 0), c.get("close"), c.get("high"), c.get("low")) for c in a["candles"]]
            opening = a["candles"][0].get("open") if a["candles"] else None
            got = public.chain_straddle_pnl(
                candles, opening, a["strike"], a["ce_premium"], a["pe_premium"], a["adjustment_points"]
            )
        case "short_straddle":
            got = public.chain_short_straddle(
                a["spot"], a["strike"], a["call_premium"], a["put_premium"], a["lot_size"], a["adjustment_points"]
            )
        case "iron_condor":
            got = public.chain_iron_condor(
                a["sell_call_strike"],
                a["buy_call_strike"],
                a["sell_put_strike"],
                a["buy_put_strike"],
                a["sell_call_premium"],
                a["buy_call_premium"],
                a["sell_put_premium"],
                a["buy_put_premium"],
                a["lot_size"],
            )
        case "iron_butterfly":
            got = public.chain_iron_butterfly(
                a["atm_strike"],
                a["buy_call_strike"],
                a["buy_put_strike"],
                a["sell_call_premium"],
                a["sell_put_premium"],
                a["buy_call_premium"],
                a["buy_put_premium"],
                a["lot_size"],
            )
        case "pnl_curve":
            legs = [(g["is_call"], g["is_sell"], g["strike"], g["premium"], g["quantity"]) for g in a["legs"]]
            got = public.chain_pnl_curve(a["spots"], legs)
        case other:
            raise AssertionError(f"unknown fn {other}")
    _check(case, got)


BASIS = {
    "synthetic_future_price": (
        public.chain_synthetic_future_price,
        ("call_price", "put_price", "strike", "days_to_expiry", "risk_free_rate"),
    ),
    "synthetic_spread": (public.chain_synthetic_spread, ("synthetic", "actual_future")),
    "cost_of_carry": (public.chain_cost_of_carry, ("strike", "days_to_expiry", "risk_free_rate")),
    "implied_basis": (
        public.chain_implied_basis,
        ("call_price", "put_price", "spot", "days_to_expiry", "risk_free_rate"),
    ),
}


@pytest.mark.parametrize("case", _cases("basis.json"))
def test_basis(case: dict[str, Any]) -> None:
    a = _f(case["args"])
    fn = case["fn"]
    if fn in BASIS:
        call, keys = BASIS[fn]
        error = _error(case)
        if error:
            with pytest.raises(ValueError, match=r"^[a-z_]+$") as refused:
                call(*(a[k] for k in keys))
            assert error["message"].startswith(f"{refused.value.args[0]} must be")
            return
        got: Any = call(*(a[k] for k in keys))
    elif fn == "cash_future":
        got = public.chain_cash_future(
            a["spot"], a["future_price"], a["days_to_expiry"], a["risk_free_rate"], a["edge_threshold_pct"]
        )
    elif fn == "cross_exchange":
        got = public.chain_cross_exchange(a["price_a"], a["price_b"])
    elif fn == "arbitrage_scan":
        scan = public.chain_arbitrage_scan(
            [(r["spot"], r["future_price"], r["days_to_expiry"]) for r in a["cash_future"]],
            [(r["price_a"], r["price_b"]) for r in a["cross_exchange"]],
            a["risk_free_rate"],
            a["edge_threshold_pct"],
        )
        got = {k: [i for i, _ in scan[k]] for k in ("cash_future", "cross_exchange")}
    else:
        raise AssertionError(f"unknown fn {fn}")
    _check(case, got)


@pytest.mark.parametrize("case", _cases("gamma.json"))
def test_gamma(case: dict[str, Any]) -> None:
    a = case["args"]
    match case["fn"]:
        case "oi_walls":
            # The recorder wrote each wall as the first row with its strike and
            # OI, so compare those figures rather than positions.
            rows = a["rows"]
            got = public.chain_oi_walls(_strikes(rows), a["n"])

            def figure(wall: dict[str, Any]) -> tuple[float, int, str]:
                row = rows[wall["index"]]
                kind = wall["option_type"]
                return row["strike"], row["ce_oi" if kind == "CE" else "pe_oi"], kind

            assert [figure(w) for w in _expected(case)] == [figure(w) for w in got]
            return
        case "top_gamma":
            got = public.chain_top_gamma(_f(a["nets"]), a["n"])
        case "gamma_density":
            rate = a.get("rate")
            call = (
                _strikes(a["rows"]),
                _f(a["atm_strike"]),
                _f(a["spot"]),
                _f(a["days"]),
                None if rate is None else rate["rate"],
                None if rate is None else rate["from"],
            )
            error = _error(case)
            if error:
                with pytest.raises(ValueError) as refused:
                    public.chain_gamma_density(*call)
                assert refused.value.args[0] == error["message"]
                return
            got = public.chain_gamma_density(*call)
        case other:
            raise AssertionError(f"unknown fn {other}")
    _check(case, got)


@pytest.mark.parametrize("case", _cases("portfolio.json"))
def test_portfolio(case: dict[str, Any]) -> None:
    a = _f(case["args"])
    error = _error(case)
    match case["fn"]:
        case "exposures":
            positions = [(p["delta"], p["gamma"], p["theta"], p["vega"], p["weight"]) for p in a["positions"]]
            got: Any = public.chain_exposures(positions)
        case "iv_percentile_series" | "iv_rank_series" as fn:
            call = public.chain_iv_percentile_series if fn == "iv_percentile_series" else public.chain_iv_rank_series
            if error:
                with pytest.raises(ValueError, match="^IV history must contain finite readings$"):
                    call(a["history"])
                assert error["message"] == "IV history must contain finite readings"
                return
            got = call(a["history"])
        case "pnl_attribution":
            got = public.chain_pnl_attribution(
                a["net_delta"],
                a["net_gamma"],
                a["net_theta"],
                a["net_vega"],
                a["spot_move"],
                a["iv_change"],
                a["days"],
            )
        case "portfolio_pcr":
            got = public.chain_portfolio_pcr([(p["option_type"], p["is_buy"], p["lots"]) for p in a["positions"]])
        case "pain_surface":
            call_args = (a["strikes"], a["ce_oi"], a["pe_oi"], a["lot_size"])
            if error:
                with pytest.raises(ValueError) as refused:
                    public.chain_pain_surface(*call_args)
                assert str(refused.value) == error["message"]
                return
            got = public.chain_pain_surface(*call_args)
        case other:
            raise AssertionError(f"unknown fn {other}")
    _check(case, got)


def test_float_open_interest_is_refused() -> None:
    row = SimpleNamespace(
        strike_price=100.0,
        ce_oi=1.5,
        pe_oi=1,
        ce_volume=0,
        pe_volume=0,
        ce_iv=0.0,
        pe_iv=0.0,
        ce_delta=0.0,
        pe_delta=0.0,
        ce_gamma=0.0,
        pe_gamma=0.0,
        ce_ltp=0.0,
        pe_ltp=0.0,
    )
    with pytest.raises(TypeError):
        public.chain_pcr([row])


def test_one_signal_matches_the_analysis() -> None:
    seen = 0
    for case in _cases("analytics.json"):
        if case["fn"] != "oi_change_analysis":
            continue
        for signal in _expected(case)["signals"]:
            got = public.chain_oi_signal(case["args"]["price_change"], signal["oi_change"])
            assert got == signal["signal"]
            seen += 1
    assert seen > 0
