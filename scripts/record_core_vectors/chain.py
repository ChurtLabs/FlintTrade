"""Record golden vectors for flinttrade-core's option-chain analytics.

``flinttrade_core::options::chain`` holds the pure maths of the screener's
option-chain analytics: open-interest positioning (``oi_analysis``,
``oi_profile``, ``oi_analytics``), the IV smile, skew, rank and term
structure (``iv_smile``, ``iv_analysis``), the straddle simulations
(``straddle_pnl``, ``straddle_simulator``), the futures basis
(``synthetic_future``, ``cash_future_arbitrage``), the OI walls, top gamma
strikes and gamma density (``gex``, ``gamma_density``) and the portfolio
aggregates (``greeks``, ``portfolio_greeks``). This script runs today's
Python on made-up chains (a NIFTY-like weekly, a bank-index monthly, sparse
and unsorted strikes, zero open interest, missing IVs, deep in and out of
the money strikes, expiry day) and on the edges the Python handles, and
writes ``crates/core/tests/vectors/chain/``:

    positioning.json  PCR, OI change, support and resistance, OI spurts, top
                      OI strikes and the OI profile
    analytics.json    the OI heatmap, OI change signals, levels, unusual OI
                      and the multi-session trend
    smile.json        the IV smile, skew, percentile and rank, term structure
    straddle.json     the straddle P&L simulation, the short straddle, iron
                      condor and iron butterfly, the P&L curve
    basis.json        the synthetic future, carry, implied basis, the
                      cash-future and cross-exchange scan
    gamma.json        OI walls, top gamma strikes and gamma density
    portfolio.json    position exposures, IV percentile and rank, Greeks P&L
                      attribution, portfolio PCR and the pain surface

Each case holds ``fn``, ``args`` and the Python answer under ``python``,
normalised to the layout the Rust port answers in: a Python object handed
back from the input (a strike row) is written as its position. Where Rust
deliberately differs the case also holds ``rust`` and the ``register`` row
in docs/RUST.md. A float that JSON cannot hold is written ``{"$f": "nan"}``
(or ``"inf"``, ``"-inf"``).

No text written in these vectors holds the digits of the default session
open: a generated case whose JSON would is recorded again from the next
seed.

The screener now calls the Rust port, so this recorder must be run against
the Python bodies it was written for (commit 8ce6261, before the cut-over)::

    uv run python scripts/record_core_vectors/chain.py
"""

from __future__ import annotations

import dataclasses
import json
import math
import random
from collections.abc import Callable
from datetime import date
from fractions import Fraction
from pathlib import Path
from typing import Any

import numpy as np

from flinttrade_core.models import OptionGreek
from flinttrade_core.risk_free_rate import RiskFreeRate
from flinttrade_screener import (
    cash_future_arbitrage,
    gamma_density,
    gex,
    greeks,
    iv_analysis,
    iv_smile,
    oi_analysis,
    oi_analytics,
    oi_profile,
    portfolio_greeks,
    straddle_pnl,
    straddle_simulator,
    synthetic_future,
)
from flinttrade_screener.option_chain import OptionChainSnapshot, StrikeData

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "chain"
# The digits no vector may hold (see the module docstring).
FORBIDDEN = "9" + "15"


# ---------------------------------------------------------------------------
# Encoding
# ---------------------------------------------------------------------------


def enc(value: Any) -> Any:  # noqa: ANN401
    """A value as vector JSON: non-finite floats tagged, numpy scalars plain."""
    if isinstance(value, bool) or value is None or isinstance(value, str):
        return value
    if isinstance(value, np.generic):
        value = value.item()
    if isinstance(value, float):
        if math.isnan(value):
            return {"$f": "nan"}
        if math.isinf(value):
            return {"$f": "inf" if value > 0 else "-inf"}
        return value
    if isinstance(value, int):
        return value
    if isinstance(value, dict):
        return {str(k): enc(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [enc(v) for v in value]
    raise TypeError(f"cannot encode {type(value)!r}")


def clean(case: dict[str, Any]) -> bool:
    return FORBIDDEN not in json.dumps(case, allow_nan=False)


def write(name: str, cases: list[dict[str, Any]]) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for case in cases:
        if not clean(case):
            raise SystemExit(f"{name}: case {case['fn']} {json.dumps(case['args'])[:300]} holds the forbidden digits")
    body = ",\n  ".join(json.dumps(case, ensure_ascii=False, allow_nan=False) for case in cases)
    (OUT / name).write_text('{\n "cases": [\n  ' + body + "\n ]\n}\n", encoding="utf-8")
    print(f"{name}: {len(cases)} cases")


def seeded(make: Callable[[int], dict[str, Any] | None], seeds: int, tries: int = 40) -> list[dict[str, Any]]:
    """``seeds`` clean cases from ``make(seed)``, skipping seeds whose JSON is not clean."""
    out: list[dict[str, Any]] = []
    seed = 0
    while len(out) < seeds and seed < seeds * tries:
        case = make(seed)
        seed += 1
        if case is not None and clean(case):
            out.append(case)
    if len(out) < seeds:
        raise SystemExit("could not record enough clean cases")
    return out


def case(fn: str, args: dict[str, Any], python: Any) -> dict[str, Any]:  # noqa: ANN401
    return {"fn": fn, "args": enc(args), "python": enc(python)}


def outcome(call: Callable[[], Any]) -> Any:  # noqa: ANN401
    """The answer, or ``{"error": type, "message": text}`` when the call raises."""
    try:
        return call()
    except (ValueError, OverflowError, ZeroDivisionError) as exc:
        return {"error": type(exc).__name__, "message": str(exc)}


# ---------------------------------------------------------------------------
# Fixture chains
# ---------------------------------------------------------------------------

ROW_FIELDS = (
    "strike",
    "ce_oi",
    "pe_oi",
    "ce_volume",
    "pe_volume",
    "ce_iv",
    "pe_iv",
    "ce_delta",
    "pe_delta",
    "ce_gamma",
    "pe_gamma",
    "ce_ltp",
    "pe_ltp",
)


def _ncdf(x: float) -> float:
    return 0.5 * math.erfc(-x / math.sqrt(2.0))


def _row(rng: random.Random, strike: float, spot: float, years: float, kind: str) -> dict[str, Any]:
    """One strike's quotes: OI peaked away from spot, a smile, plausible Greeks."""
    m = (strike - spot) / spot
    iv = 12.0 + 180.0 * m * m - (15.0 * m if kind != "flat" else 0.0) + rng.uniform(-0.6, 0.6)
    iv = round(max(iv, 4.0), 2)
    sigma = iv / 100.0
    t = max(years, 1e-6)
    d1 = (math.log(spot / strike) + 0.5 * sigma * sigma * t) / (sigma * math.sqrt(t))
    gamma = math.exp(-0.5 * d1 * d1) / (math.sqrt(2 * math.pi) * spot * sigma * math.sqrt(t))
    scale = {"weekly": 1, "monthly": 3, "sparse": 1, "deep": 1, "expiry": 2, "flat": 1}.get(kind, 1)
    ce_oi = int(scale * rng.randint(0, 40) * 1_000 * (1.6 if strike > spot else 0.6))
    pe_oi = int(scale * rng.randint(0, 40) * 1_000 * (1.6 if strike < spot else 0.6))
    ce_ltp = max(spot - strike, 0.0) + spot * sigma * math.sqrt(t) * 0.4 * math.exp(-abs(m) * 20)
    pe_ltp = max(strike - spot, 0.0) + spot * sigma * math.sqrt(t) * 0.4 * math.exp(-abs(m) * 20)
    return {
        "strike": strike,
        "ce_oi": ce_oi,
        "pe_oi": pe_oi,
        "ce_volume": rng.randint(0, 90) * 500,
        "pe_volume": rng.randint(0, 90) * 500,
        "ce_iv": iv,
        "pe_iv": round(iv + rng.uniform(-0.5, 1.5), 2),
        "ce_delta": round(_ncdf(d1), 4),
        "pe_delta": round(_ncdf(d1) - 1.0, 4),
        "ce_gamma": round(gamma, 8),
        "pe_gamma": round(gamma, 8),
        "ce_ltp": round(ce_ltp, 2),
        "pe_ltp": round(pe_ltp, 2),
    }


def chain(kind: str, seed: int) -> dict[str, Any]:
    """A fixture chain: spot, ATM strike, days to expiry and its rows."""
    rng = random.Random(f"{kind}-{seed}")
    if kind == "weekly":
        spot, step, width, days = round(24_037.4 + rng.uniform(-80, 80), 2), 50.0, 12, 3.0
    elif kind == "monthly":
        spot, step, width, days = round(51_240.6 + rng.uniform(-200, 200), 2), 100.0, 10, 24.0
    elif kind == "sparse":
        spot, step, width, days = round(2_847.3 + rng.uniform(-20, 20), 2), 20.0, 5, 10.0
    elif kind == "deep":
        spot, step, width, days = round(6_480.5 + rng.uniform(-30, 30), 2), 250.0, 9, 40.0
    elif kind == "expiry":
        spot, step, width, days = round(24_102.2 + rng.uniform(-40, 40), 2), 50.0, 8, 0.0
    else:
        spot, step, width, days = 24_000.0, 100.0, 4, 7.0
    centre = round(spot / step) * step
    strikes = [centre + step * i for i in range(-width, width + 1)]
    years = days / 365.0
    rows = [_row(rng, k, spot, years, kind) for k in strikes]
    if kind == "sparse":
        rng.shuffle(rows)
        rows = [r for i, r in enumerate(rows) if i % 3 != 1]
        rows.append(dict(rows[0]))  # a duplicate strike
        rows[-1]["ce_oi"] += 7_000
    if kind == "zero":
        for r in rows:
            r["ce_oi"] = r["pe_oi"] = 0
    if kind == "noiv":
        for i, r in enumerate(rows):
            if i % 2 == 0:
                r["ce_iv"] = 0.0
            if i % 3 == 0:
                r["pe_iv"] = 0.0
            if i == 1:
                r["pe_iv"] = -3.5
            r["ce_delta"] = r["pe_delta"] = 0.0
    if kind == "expiry":
        for r in rows:
            r["ce_gamma"] = round(r["ce_gamma"] * 3, 8)
    return {"kind": kind, "spot": spot, "atm": centre, "days": days, "rows": rows}


def clean_chain(kind: str, seed: int) -> dict[str, Any]:
    """The first fixture chain from ``seed`` on whose JSON is clean."""
    while True:
        fx = chain(kind, seed)
        if FORBIDDEN not in json.dumps(fx):
            return fx
        seed += 1


KINDS = ("weekly", "monthly", "sparse", "deep", "expiry", "zero", "noiv")


def strike_data(rows: list[dict[str, Any]]) -> list[StrikeData]:
    return [
        StrikeData(
            strike_price=r["strike"],
            ce_ltp=r["ce_ltp"],
            ce_oi=r["ce_oi"],
            ce_volume=r["ce_volume"],
            ce_iv=r["ce_iv"],
            ce_delta=r["ce_delta"],
            ce_gamma=r["ce_gamma"],
            pe_ltp=r["pe_ltp"],
            pe_oi=r["pe_oi"],
            pe_volume=r["pe_volume"],
            pe_iv=r["pe_iv"],
            pe_delta=r["pe_delta"],
            pe_gamma=r["pe_gamma"],
        )
        for r in rows
    ]


def snapshot(fixture: dict[str, Any], rows: list[dict[str, Any]] | None = None) -> OptionChainSnapshot:
    return OptionChainSnapshot(
        underlying="NIFTY",
        exchange="NFO",
        spot_price=fixture["spot"],
        atm_strike=fixture["atm"],
        strikes=strike_data(fixture["rows"] if rows is None else rows),
        oi_unit="CONTRACTS",
    )


def evolve(rng: random.Random, rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """A later snapshot: OI moved, one strike gone, one new."""
    later = []
    for i, r in enumerate(rows):
        if i == 2:
            continue
        n = dict(r)
        n["ce_oi"] = max(0, r["ce_oi"] + rng.choice((-1, 1)) * rng.randint(0, 12) * 1_000)
        n["pe_oi"] = max(0, r["pe_oi"] + rng.choice((-1, 1)) * rng.randint(0, 12) * 1_000)
        later.append(n)
    if rows:
        extra = dict(rows[-1])
        extra["strike"] = rows[-1]["strike"] + 1_000.0
        later.append(extra)
    return later


def index_of(items: list[Any], obj: Any) -> int:  # noqa: ANN401
    return next(i for i, item in enumerate(items) if item is obj)


# ---------------------------------------------------------------------------
# positioning.json: oi_analysis and oi_profile
# ---------------------------------------------------------------------------


def positioning_cases() -> list[dict[str, Any]]:
    A = oi_analysis.OIAnalysis  # noqa: N806
    cases: list[dict[str, Any]] = []

    def pcr(rows: list[dict[str, Any]]) -> dict[str, Any]:
        r = A.pcr(snapshot({"spot": 1.0, "atm": 0.0}, rows))
        out = dataclasses.asdict(r)
        out["sentiment"] = r.sentiment
        return case("pcr", {"rows": rows}, out)

    def changes(cur: list[dict[str, Any]], prev: list[dict[str, Any]]) -> dict[str, Any]:
        out = A.oi_change(snapshot({"spot": 1.0, "atm": 0.0}, cur), snapshot({"spot": 1.0, "atm": 0.0}, prev))
        rows = [
            {
                "strike": e.strike_price,
                "ce_oi": e.ce_oi,
                "ce_oi_prev": e.ce_oi_prev,
                "ce_oi_change": e.ce_oi_change,
                "pe_oi": e.pe_oi,
                "pe_oi_prev": e.pe_oi_prev,
                "pe_oi_change": e.pe_oi_change,
            }
            for e in out
        ]
        return case("oi_change", {"current": cur, "previous": prev}, rows)

    def levels(rows: list[dict[str, Any]]) -> dict[str, Any]:
        out = A.support_resistance(snapshot({"spot": 1.0, "atm": 0.0}, rows))
        return case("support_resistance", {"rows": rows}, dataclasses.asdict(out))

    def spurt(cur: list[dict[str, Any]], prev: list[dict[str, Any]], threshold: float) -> dict[str, Any]:
        out = A.oi_spurt(
            snapshot({"spot": 1.0, "atm": 0.0}, cur), snapshot({"spot": 1.0, "atm": 0.0}, prev), threshold_pct=threshold
        )
        rows = [
            {
                "strike": s.strike_price,
                "option_type": s.option_type,
                "oi": s.oi,
                "oi_change": s.oi_change,
                "change_pct": s.change_pct,
            }
            for s in out
        ]
        return case("oi_spurt", {"current": cur, "previous": prev, "threshold": threshold}, rows)

    def top(rows: list[dict[str, Any]], n: int) -> dict[str, Any]:
        snap = snapshot({"spot": 1.0, "atm": 0.0}, rows)
        out = A.top_oi_strikes(snap, n=n)
        return case(
            "top_oi_strikes",
            {"rows": rows, "n": n},
            {
                "top_ce": [index_of(snap.strikes, s) for s in out["top_ce_oi"]],
                "top_pe": [index_of(snap.strikes, s) for s in out["top_pe_oi"]],
            },
        )

    def profile(cur: list[dict[str, Any]], prev: list[dict[str, Any]] | None) -> dict[str, Any]:
        snap = snapshot({"spot": 1.0, "atm": 0.0}, cur)
        before = None if prev is None else snapshot({"spot": 1.0, "atm": 0.0}, prev)
        out = oi_profile.calculate_oi_profile(snap, [], previous_snapshot=before)
        rows = [
            {
                "strike": p.strike_price,
                "ce_oi": p.ce_oi,
                "pe_oi": p.pe_oi,
                "oi_butterfly": p.oi_butterfly,
                "ce_oi_change": p.ce_oi_change,
                "pe_oi_change": p.pe_oi_change,
                "oi_change": net,
                "ce_volume": p.ce_volume,
                "pe_volume": p.pe_volume,
            }
            for p, net in zip(out.profile_strikes, out.oi_change, strict=True)
        ]
        return case(
            "oi_profile",
            {"current": cur, "previous": prev},
            {
                "rows": rows,
                "oi_change_available": out.oi_change_available,
                "max_ce_strike": out.max_ce_strike,
                "max_pe_strike": out.max_pe_strike,
            },
        )

    for kind in KINDS:

        def make(seed: int, kind: str = kind) -> dict[str, Any]:
            fx = chain(kind, seed)
            rng = random.Random(f"later-{kind}-{seed}")
            later = evolve(rng, fx["rows"])
            group = [
                pcr(fx["rows"]),
                changes(later, fx["rows"]),
                levels(fx["rows"]),
                spurt(later, fx["rows"], 20.0),
                spurt(later, fx["rows"], 0.0),
                top(fx["rows"], 5),
                profile(later, fx["rows"]),
                profile(fx["rows"], None),
            ]
            return {"fn": "group", "cases": group}

        for group in seeded(make, 2):
            cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        # Edges.
        empty: list[dict[str, Any]] = []
        one = clean_chain("weekly", 99 + seed)["rows"][:1]
        neg = [dict(r) for r in clean_chain("flat", 0 + seed)["rows"]]
        neg[0]["ce_oi"], neg[1]["pe_oi"], neg[2]["ce_volume"] = -4_000, -2_000, -500
        ties = [dict(r) for r in clean_chain("flat", 0 + seed)["rows"]]
        for r in ties:
            r["ce_oi"], r["pe_oi"] = 5_000, 5_000
        cases += [
            pcr(empty),
            pcr(one),
            pcr(neg),
            pcr(ties),
            changes(empty, ties),
            changes(ties, empty),
            changes(ties, ties),
            levels(empty),
            levels(neg),
            levels(ties),
            spurt(ties, neg, 20.0),
            spurt(neg, ties, -5.0),
            top(ties, 3),
            top(ties, 0),
            top(ties, -2),
            top(ties, 50),
            top(empty, 5),
            profile(empty, None),
            profile(empty, ties),
            profile(ties, ties),
            profile(neg, ties),
        ]
        zero_prev = [dict(r) for r in ties]
        for r in zero_prev:
            r["ce_oi"] = 0
        cases.append(spurt(ties, zero_prev, 20.0))
        # Exact PCR thresholds.
        for ce, pe in ((1_000, 1_000), (1_000, 700), (1_000, 699), (1_000, 1_001), (0, 1_000)):
            r = dict(one[0])
            r["ce_oi"], r["pe_oi"] = ce, pe
            cases.append(pcr([r]))
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


# ---------------------------------------------------------------------------
# analytics.json: oi_analytics
# ---------------------------------------------------------------------------


def snap_rows(rows: list[dict[str, Any]], rng: random.Random) -> list[dict[str, Any]]:
    out = []
    for i, r in enumerate(rows):
        ce_change = None if i % 7 == 3 else rng.randint(-20, 20) * 500
        pe_change = None if i % 5 == 4 else rng.randint(-20, 20) * 500
        out.append(
            {
                "strike": r["strike"],
                "ce_oi": r["ce_oi"],
                "pe_oi": r["pe_oi"],
                "ce_change": ce_change,
                "pe_change": pe_change,
                "ce_volume": r["ce_volume"],
                "pe_volume": r["pe_volume"],
                "ce_ltp": r["ce_ltp"],
                "pe_ltp": r["pe_ltp"],
            }
        )
    return out


def oisnap(rows: list[dict[str, Any]]) -> list[oi_analytics.OISnapshot]:
    return [oi_analytics.OISnapshot(**r) for r in rows]


def exact_trend(points: list[tuple[int, float]]) -> str:
    """The sign of the least-squares slope, computed exactly."""
    if len(points) < 2:
        return "flat"
    xs = [Fraction(x) for x, _ in points]
    ys = [Fraction(y) for _, y in points]
    mx = sum(xs) / len(xs)
    num = sum((x - mx) * y for x, y in zip(xs, ys, strict=True))
    return "up" if num > 0 else "down" if num < 0 else "flat"


SIGNALS = {
    "Long Build-up": "LONG_BUILDUP",
    "Short Covering": "SHORT_COVERING",
    "Short Build-up": "SHORT_BUILDUP",
    "Long Unwinding": "LONG_UNWINDING",
    "OI Addition": "OI_ADDITION",
    "OI Reduction": "OI_REDUCTION",
    "Price Up, No OI": "PRICE_UP_FLAT_OI",
    "Price Down, No OI": "PRICE_DOWN_FLAT_OI",
    "Neutral": "NEUTRAL",
}


def analytics_cases() -> list[dict[str, Any]]:
    an = oi_analytics.OIAnalytics()
    cases: list[dict[str, Any]] = []

    def heatmap(rows: list[dict[str, Any]], n: int, spot: float | None) -> dict[str, Any]:
        out = outcome(lambda: an.oi_heatmap(oisnap(rows), n_strikes=n, spot=spot).model_dump())
        return case("oi_heatmap", {"rows": rows, "n_strikes": n, "spot": spot}, out)

    def signals(rows: list[dict[str, Any]], move: str) -> dict[str, Any]:
        out = an.oi_change_analysis(oisnap(rows), price_change=move)
        return case(
            "oi_change_analysis",
            {"rows": rows, "price_change": move},
            {
                "signals": [
                    {
                        "strike": s.strike,
                        "option_type": s.option_type,
                        "oi": s.oi,
                        "oi_change": s.oi_change,
                        "signal": SIGNALS[s.signal],
                    }
                    for s in out.signals
                ],
                "long_buildups": out.long_buildups,
                "short_coverings": out.short_coverings,
                "short_buildups": out.short_buildups,
                "long_unwindings": out.long_unwindings,
                "summary": [[SIGNALS[k], v] for k, v in out.summary.items()],
            },
        )

    def levels(rows: list[dict[str, Any]]) -> dict[str, Any]:
        return case(
            "support_resistance_levels", {"rows": rows}, an.support_resistance_from_oi(oisnap(rows)).model_dump()
        )

    def unusual(rows: list[dict[str, Any]], threshold: float) -> dict[str, Any]:
        out = an.unusual_oi_activity(oisnap(rows), threshold=threshold)
        return case("unusual_oi", {"rows": rows, "threshold": threshold}, [e.model_dump() for e in out])

    def trend(history: list[list[dict[str, Any]]], n: int) -> dict[str, Any]:
        out = an.oi_trend([oisnap(h) for h in history], n_sessions=n)
        recorded = case("oi_trend", {"history": history, "n_sessions": n}, out)
        exact = dict(out)
        sessions = out["sessions"]
        exact["ce_trend"] = exact_trend([(s["session_idx"], s["total_ce_oi"]) for s in sessions])
        exact["pe_trend"] = exact_trend([(s["session_idx"], s["total_pe_oi"]) for s in sessions])
        exact["pcr_trend"] = exact_trend(
            [(s["session_idx"], s["overall_pcr"]) for s in sessions if s["overall_pcr"] is not None]
        )
        if exact != out:
            recorded["rust"] = enc(exact)
            recorded["register"] = "chain-trend-flat"
        return recorded

    for kind in KINDS:

        def make(seed: int, kind: str = kind) -> dict[str, Any]:
            fx = chain(kind, seed)
            rng = random.Random(f"an-{kind}-{seed}")
            rows = snap_rows(fx["rows"], rng)
            hist = [snap_rows(evolve(rng, fx["rows"]), rng) for _ in range(6)]
            group = [
                heatmap(rows, 20, fx["spot"]),
                heatmap(rows, 6, fx["spot"]),
                heatmap(rows, 8, None),
                signals(rows, "up"),
                signals(rows, "down"),
                signals(rows, "flat"),
                signals(rows, "sideways"),
                levels(rows),
                unusual(rows, 2.0),
                unusual(rows, 0.5),
                trend(hist, 5),
                trend(hist, 2),
            ]
            return {"fn": "group", "cases": group}

        for group in seeded(make, 2):
            cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        flat = clean_chain("flat", 0 + seed)
        rows = snap_rows(flat["rows"], random.Random(3 + seed))
        same = [dict(r, ce_change=1_000, pe_change=-1_000) for r in rows]
        zero = [dict(r, ce_oi=0, pe_oi=0, ce_change=0, pe_change=None) for r in rows]
        neg = [dict(r) for r in rows]
        neg[0]["ce_oi"] = -5_000
        one_change = [dict(r, ce_change=None, pe_change=None) for r in rows]
        one_change[2]["ce_change"] = 3_000
        flat_hist = [rows, rows, rows, rows]
        cases += [
            heatmap([], 20, None),
            heatmap(zero, 20, 24_000.0),
            heatmap(rows, 0, 24_000.0),
            heatmap(rows, -3, None),
            heatmap(rows, 20, 0.0),
            heatmap(rows, 20, -1.0),
            heatmap(rows, 3, 24_050.0),
            heatmap(neg, 20, None),
            signals([], "up"),
            signals(zero, "down"),
            levels([]),
            levels(zero),
            levels(rows[:1]),
            unusual([], 2.0),
            unusual(zero, 2.0),
            unusual(same, 2.0),
            unusual(same, -1.0),
            unusual(one_change, 0.0),
            unusual(one_change, 2.0),
            trend([], 5),
            trend(flat_hist, 5),
            trend(flat_hist, 0),
            trend(flat_hist, -1),
            trend([rows], 5),
            trend([zero, zero, rows], 5),
            trend([zero, rows], 3),
        ]
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


# ---------------------------------------------------------------------------
# smile.json: iv_smile and iv_analysis
# ---------------------------------------------------------------------------


def smile_cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    IV = iv_analysis.IVAnalysis  # noqa: N806

    def smile(rows: list[dict[str, Any]], spot: float) -> dict[str, Any]:
        out = iv_smile.calculate_iv_smile(snapshot({"spot": spot, "atm": 0.0}, rows), spot=spot)
        return case(
            "iv_smile",
            {"rows": rows, "spot": spot},
            {
                "points": [
                    {
                        "strike": p.strike_price,
                        "moneyness": p.moneyness,
                        "call_iv": p.call_iv,
                        "put_iv": p.put_iv,
                        "mid_iv": p.mid_iv,
                        "call_delta": p.call_delta,
                        "put_delta": p.put_delta,
                    }
                    for p in out.points
                ],
                "atm_iv": out.atm_iv,
                "atm_strike": out.atm_strike,
                "skew": out.skew,
            },
        )

    def skew(rows: list[dict[str, Any]], spot: float, atm: float, count: int) -> dict[str, Any]:
        snap = snapshot({"spot": spot, "atm": atm}, rows)
        near = snap.strikes_near_atm(count)
        near_rows = [rows[index_of(snap.strikes, s)] for s in near]
        out = IV.skew(snap, num_strikes=count)
        return case(
            "iv_skew",
            {"rows": near_rows, "spot": spot, "atm_strike": atm},
            {
                "points": [
                    {"strike": p.strike_price, "ce_iv": p.ce_iv, "pe_iv": p.pe_iv, "moneyness": p.moneyness}
                    for p in out.points
                ],
                "atm_iv": out.atm_iv,
                "skew_slope": out.skew_slope,
            },
        )

    def percentile(current: float, history: list[float]) -> dict[str, Any]:
        out = IV.iv_percentile(current, history)
        return case(
            "iv_percentile",
            {"current": current, "history": history},
            {
                "percentile": out.percentile,
                "iv_rank": out.iv_rank,
                "iv_min": out.iv_min,
                "iv_max": out.iv_max,
                "iv_mean": out.iv_mean,
                "is_high": out.is_high,
                "is_low": out.is_low,
            },
        )

    def term(points: list[tuple[float, float | None, float | None]]) -> dict[str, Any]:
        snaps = []
        for i, (dte, ce, pe) in enumerate(points):
            atm = 24_000.0
            rows = [] if ce is None else [dict(clean_chain("flat", 0)["rows"][0], strike=atm, ce_iv=ce, pe_iv=pe)]
            snaps.append((f"E{i}", dte, snapshot({"spot": atm, "atm": atm}, rows)))
        out = IV.term_structure(snaps)
        labels = [label for label, _, _ in snaps]
        return case(
            "iv_term_structure",
            {"points": [list(p) for p in points]},
            {
                "points": [
                    {
                        "index": labels.index(p.expiry),
                        "atm_ce_iv": p.atm_ce_iv,
                        "atm_pe_iv": p.atm_pe_iv,
                        "avg_iv": p.avg_iv,
                    }
                    for p in out.points
                ],
                "is_contango": out.is_contango,
                "is_backwardation": out.is_backwardation,
            },
        )

    for kind in KINDS:

        def make(seed: int, kind: str = kind) -> dict[str, Any]:
            fx = chain(kind, seed)
            rows = fx["rows"]
            group = [
                smile(rows, fx["spot"]),
                skew(rows, fx["spot"], fx["atm"], 10),
                skew(rows, fx["spot"], fx["atm"], 3),
            ]
            rng = random.Random(f"iv-{kind}-{seed}")
            hist = [round(rng.uniform(9, 30), 2) for _ in range(rng.randint(2, 40))]
            group.append(percentile(round(rng.uniform(8, 32), 2), hist))
            return {"fn": "group", "cases": group}

        for group in seeded(make, 2):
            cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        rows = clean_chain("weekly", 5 + seed)["rows"]
        no_otm_call = [dict(r, ce_delta=0.0) if r["strike"] > 24_000 else r for r in rows]
        no_deltas = [dict(r, ce_delta=0.0, pe_delta=0.0) for r in rows]
        cases += [
            smile([], 24_000.0),
            smile(rows, 0.0),
            smile(rows, -5.0),
            smile(no_otm_call, 24_037.0),
            smile(no_deltas, 24_037.0),
            smile(rows[:1], 24_037.0),
            skew(rows, 0.0, 24_000.0, 10),
            skew(rows, 24_037.0, 0.0, 10),
            skew(rows[:2], 24_037.0, 24_000.0, 10),
            skew([dict(r, ce_iv=0.0, pe_iv=0.0) for r in rows], 24_037.0, 24_000.0, 4),
            percentile(18.5, []),
            percentile(18.5, [12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 25.0]),
            percentile(15.0, [15.0, 15.0, 15.0]),
            percentile(40.0, [10.0, 20.0]),
            percentile(5.0, [10.0, 20.0]),
            percentile(0.1, [0.1, 0.2, 0.30000000000000004, 1e16, 1.0]),
            term([]),
            term([(30.0, 14.0, 15.0), (7.0, 16.0, 17.0), (14.0, None, None)]),
            term([(7.0, 0.0, 0.0), (7.0, 12.0, 0.0)]),
            term([(3.0, 15.0, 15.0), (10.0, 15.0, 15.0)]),
            term([(3.0, 18.0, 18.0), (10.0, 14.0, 14.0)]),
            term([(3.0, -2.0, 1.0)]),
        ]
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


# ---------------------------------------------------------------------------
# straddle.json: straddle_pnl and straddle_simulator
# ---------------------------------------------------------------------------


def candles(rng: random.Random, start: float, n: int, drift: float, vol: float) -> list[dict[str, Any]]:
    out = []
    price = start
    t = 1_765_000_000 + rng.randint(0, 50) * 60
    for _ in range(n):
        o = price
        c = round(o + drift + rng.gauss(0, vol), 2)
        h = round(max(o, c) + abs(rng.gauss(0, vol / 2)), 2)
        lo = round(min(o, c) - abs(rng.gauss(0, vol / 2)), 2)
        out.append({"time": t, "open": round(o, 2), "high": h, "low": lo, "close": c})
        price = c
        t += 300
    return out


def straddle_cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    S = straddle_simulator  # noqa: N806

    def sim(cs: list[dict[str, Any]], strike: float, ce: float, pe: float, adj: float, lot: int) -> dict[str, Any]:
        out = straddle_pnl.simulate_straddle_pnl(cs, strike, ce, pe, adj, lot)
        return case(
            "straddle_pnl",
            {"candles": cs, "strike": strike, "ce_premium": ce, "pe_premium": pe, "adjustment_points": adj},
            {
                "timestamps": out.timestamps,
                "pnl_series": out.pnl_series,
                "adjustments": [dataclasses.asdict(a) for a in out.adjustments],
                "max_pnl": out.max_pnl,
                "min_pnl": out.min_pnl,
                "final_pnl": out.final_pnl,
                "initial_premium": out.initial_premium,
            },
        )

    def short(spot: float, strike: float, ce: float, pe: float, lot: int, adj: float) -> dict[str, Any]:
        out = S.simulate_short_straddle(spot, strike, ce, pe, lot, adj)
        keys = (
            "total_premium",
            "max_profit",
            "max_profit_per_unit",
            "breakeven_low",
            "breakeven_high",
            "loss_at_plus_n",
            "loss_at_minus_n",
            "is_atm",
        )
        return case(
            "short_straddle",
            {
                "spot": spot,
                "strike": strike,
                "call_premium": ce,
                "put_premium": pe,
                "lot_size": lot,
                "adjustment_points": adj,
            },
            {k: out[k] for k in keys},
        )

    def condor(args: list[float], lot: int) -> dict[str, Any]:
        out = S.simulate_iron_condor(*args, lot_size=lot)
        keys = (
            "net_premium",
            "max_profit",
            "max_loss_call",
            "max_loss_put",
            "max_loss",
            "breakeven_low",
            "breakeven_high",
        )
        names = (
            "spot",
            "sell_call_strike",
            "buy_call_strike",
            "sell_put_strike",
            "buy_put_strike",
            "sell_call_premium",
            "buy_call_premium",
            "sell_put_premium",
            "buy_put_premium",
        )
        return case("iron_condor", dict(zip(names, args, strict=True), lot_size=lot), {k: out[k] for k in keys})

    def fly(args: list[float], lot: int) -> dict[str, Any]:
        out = S.simulate_iron_butterfly(*args, lot_size=lot)
        keys = (
            "net_premium",
            "max_profit",
            "max_loss_upside",
            "max_loss_downside",
            "max_loss",
            "breakeven_low",
            "breakeven_high",
        )
        names = (
            "spot",
            "atm_strike",
            "buy_call_strike",
            "buy_put_strike",
            "sell_call_premium",
            "sell_put_premium",
            "buy_call_premium",
            "buy_put_premium",
        )
        return case("iron_butterfly", dict(zip(names, args, strict=True), lot_size=lot), {k: out[k] for k in keys})

    def curve(spots: list[float], legs: list[dict[str, Any]]) -> dict[str, Any]:
        out = S.straddle_pnl_curve(np.array(spots, dtype=np.float64), legs)
        native = [
            {
                "is_call": str(leg.get("option_type", "CE")).upper() == "CE",
                "is_sell": str(leg.get("action", "SELL")).upper() == "SELL",
                "strike": float(leg.get("strike", 0)),
                "premium": float(leg.get("premium", 0)),
                "quantity": float(leg.get("quantity", 1) or 1),
            }
            for leg in legs
        ]
        return case("pnl_curve", {"spots": spots, "legs": native}, [float(v) for v in out])

    def make(seed: int) -> dict[str, Any]:
        rng = random.Random(f"straddle-{seed}")
        spot = round(rng.uniform(22_000, 26_000), 2)
        strike = round(spot / 50) * 50.0
        ce, pe = round(rng.uniform(60, 260), 2), round(rng.uniform(60, 260), 2)
        cs = candles(rng, spot, rng.randint(5, 60), rng.choice((-6.0, 0.0, 6.0)), rng.uniform(5, 40))
        lot = rng.choice((25, 30, 65, 75))
        adj = rng.choice((0.0, 25.0, 50.0, 100.0))
        legs = [
            {"option_type": "CE", "action": "SELL", "strike": strike, "premium": ce},
            {"option_type": "PE", "action": "SELL", "strike": strike, "premium": pe},
            {"option_type": "ce", "action": "buy", "strike": strike + 300, "premium": round(ce / 4, 2), "quantity": 2},
        ]
        spots = [round(strike * (0.9 + 0.01 * i), 2) for i in range(21)]
        group = [
            sim(cs, strike, ce, pe, adj, lot),
            sim(cs, strike, ce, pe, 10.0, lot),
            short(spot, strike, ce, pe, lot, rng.choice((50, 100, 200))),
            condor(
                [
                    spot,
                    strike + 500,
                    strike + 700,
                    strike - 500,
                    strike - 700,
                    round(ce / 2, 2),
                    round(ce / 5, 2),
                    round(pe / 2, 2),
                    round(pe / 5, 2),
                ],
                lot,
            ),
            fly([spot, strike, strike + 300, strike - 300, ce, pe, round(ce / 3, 2), round(pe / 3, 2)], lot),
            curve(spots, legs),
        ]
        return {"fn": "group", "cases": group}

    for group in seeded(make, 12):
        cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        base = candles(random.Random(1 + seed), 24_000.0, 8, 0.0, 20.0)
        missing = [dict(c) for c in base]
        del missing[0]["open"]
        del missing[1]["high"]
        del missing[2]["low"]
        del missing[3]["close"]
        del missing[4]["time"]
        cases += [
            sim([], 24_000.0, 100.0, 100.0, 50.0, 65),
            sim(base, 24_000.0, 0.0, 100.0, 50.0, 65),
            sim(base, 24_000.0, 100.0, -1.0, 50.0, 65),
            sim(missing, 24_000.0, 100.0, 120.0, 30.0, 65),
            sim(base, 24_000.0, 100.0, 120.0, -5.0, 65),
            sim(base, 24_025.0, 100.0, 120.0, 1.0, 65),
            short(0.0, 24_000.0, 180.0, 175.0, 65, 100),
            short(24_000.0, 24_000.0, 180.0, 175.0, 65, 0),
            short(24_500.0, 24_000.0, 180.0, 175.0, 65, 100),
            short(24_480.0, 24_000.0, 180.0, 175.0, 65, 100),
            condor([24_000.0, 24_500.0, 24_700.0, 23_500.0, 23_300.0, 80.0, 40.0, 75.0, 35.0], 65),
            fly([24_000.0, 24_000.0, 24_300.0, 23_700.0, 180.0, 175.0, 60.0, 55.0], 75),
            curve(
                [23_000.0, 24_000.0, 25_000.0],
                [
                    {"option_type": "CE", "action": "SELL", "strike": 24_000, "premium": 180},
                    {"option_type": "PE", "action": "SELL", "strike": 24_000, "premium": 175},
                ],
            ),
            curve([23_000.0, 24_000.0], [{"option_type": "PE", "action": "BUY", "strike": 0, "premium": 1}]),
            curve(
                [23_000.0, 24_000.0],
                [{"option_type": "XX", "action": "HOLD", "strike": 24_000, "premium": 1, "quantity": 0}],
            ),
            curve([0.125, 1.005, 2.675], [{"option_type": "CE", "action": "BUY", "strike": 0.5, "premium": 0.0}]),
        ]
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


# ---------------------------------------------------------------------------
# basis.json: synthetic_future and cash_future_arbitrage
# ---------------------------------------------------------------------------


def basis_cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    F = synthetic_future  # noqa: N806
    X = cash_future_arbitrage  # noqa: N806

    def synth(c: float, p: float, k: float, d: float, r: float) -> dict[str, Any]:
        return case(
            "synthetic_future_price",
            {"call_price": c, "put_price": p, "strike": k, "days_to_expiry": d, "risk_free_rate": r},
            outcome(lambda: F.synthetic_future_price(c, p, k, d, r)),
        )

    def spread(s: float, a: float) -> dict[str, Any]:
        return case(
            "synthetic_spread",
            {"synthetic": s, "actual_future": a},
            outcome(lambda: F.synthetic_vs_actual_spread(s, a)),
        )

    def carry(k: float, d: float, r: float) -> dict[str, Any]:
        return case(
            "cost_of_carry",
            {"strike": k, "days_to_expiry": d, "risk_free_rate": r},
            outcome(lambda: F.cost_of_carry(k, d, r)),
        )

    def implied(c: float, p: float, s: float, d: float, r: float) -> dict[str, Any]:
        return case(
            "implied_basis",
            {"call_price": c, "put_price": p, "spot": s, "days_to_expiry": d, "risk_free_rate": r},
            outcome(lambda: F.implied_basis(c, p, s, d, r)),
        )

    def cash(s: float, f: float, d: float, r: float, edge: float) -> dict[str, Any]:
        out = X.evaluate_cash_future("X", s, f, d, r, "NFO", edge)
        python = (
            None
            if out is None
            else {
                k: v
                for k, v in dataclasses.asdict(out).items()
                if k not in ("underlying", "exchange", "days_to_expiry")
            }
        )
        return case(
            "cash_future",
            {"spot": s, "future_price": f, "days_to_expiry": d, "risk_free_rate": r, "edge_threshold_pct": edge},
            python,
        )

    def cross(a: float, b: float) -> dict[str, Any]:
        out = X.evaluate_cross_exchange("X", "NSE", a, "BSE", b)
        python = (
            None
            if out is None
            else {
                "price_a": out.price_a,
                "price_b": out.price_b,
                "spread": out.spread,
                "spread_pct": out.spread_pct,
                "buy_on_a": out.buy_on == "NSE",
            }
        )
        return case("cross_exchange", {"price_a": a, "price_b": b}, python)

    def scan(cf: list[dict[str, Any]], cx: list[dict[str, Any]], r: float, edge: float) -> dict[str, Any]:
        out = X.scan_arbitrage(cf, cx, r, edge)
        cf_names = [row["underlying"] for row in cf]
        cx_names = [row["symbol"] for row in cx]
        native_cf = [
            {
                "spot": float(row.get("spot", 0) or 0),
                "future_price": float(row.get("future_price", 0) or 0),
                "days_to_expiry": int(row.get("days_to_expiry", 0) or 0),
            }
            for row in cf
        ]
        native_cx = [
            {"price_a": float(row.get("price_a", 0) or 0), "price_b": float(row.get("price_b", 0) or 0)} for row in cx
        ]
        return case(
            "arbitrage_scan",
            {"cash_future": native_cf, "cross_exchange": native_cx, "risk_free_rate": r, "edge_threshold_pct": edge},
            {
                "cash_future": [cf_names.index(o.underlying) for o in out.cash_future],
                "cross_exchange": [cx_names.index(o.symbol) for o in out.cross_exchange],
            },
        )

    def make(seed: int) -> dict[str, Any]:
        rng = random.Random(f"basis-{seed}")
        spot = round(rng.uniform(100, 60_000), 2)
        k = round(spot / 50) * 50.0 if spot > 1_000 else round(spot)
        c, p = round(rng.uniform(5, 400), 2), round(rng.uniform(5, 400), 2)
        d = rng.choice((0, 1, 3, 7, 14, 30, 45, 90))
        r = rng.choice((0.0, 0.061449, 0.065, 0.07))
        fut = round(spot * (1 + rng.uniform(-0.01, 0.02)), 2)
        names = [f"U{i}" for i in range(6)]
        cf = [
            {
                "underlying": n,
                "spot": round(rng.uniform(100, 30_000), 2),
                "future_price": 0,
                "days_to_expiry": rng.choice((0, 5, 12, 26)),
            }
            for n in names
        ]
        for row in cf:
            row["future_price"] = round(row["spot"] * (1 + rng.uniform(-0.01, 0.015)), 2)
        cx = [
            {
                "symbol": n,
                "exchange_a": "NSE",
                "price_a": round(rng.uniform(100, 3_000), 2),
                "exchange_b": "BSE",
                "price_b": 0.0,
            }
            for n in names
        ]
        for row in cx:
            row["price_b"] = round(row["price_a"] + rng.uniform(-3, 3), 2)
        group = [
            synth(c, p, k, d, r),
            spread(round(k + c - p, 2), fut),
            carry(k, d, r),
            implied(c, p, spot, d, r),
            cash(spot, fut, d, r, 1.0),
            cash(spot, fut, d, r, 0.25),
            cross(cx[0]["price_a"], cx[0]["price_b"]),
            scan(cf, cx, r, 1.0),
        ]
        return {"fn": "group", "cases": group}

    for group in seeded(make, 12):
        cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        cases += [
            synth(-1.0, 10.0, 24_000.0, 7, 0.07),
            synth(10.0, -0.5, 24_000.0, 7, 0.07),
            synth(10.0, 5.0, 0.0, 7, 0.07),
            synth(10.0, 5.0, 24_000.0, -1, 0.07),
            synth(10.0, 5.0, 24_000.0, 7, -0.01),
            synth(0.0, 0.0, 24_000.0, 0, 0.0),
            synth(285.5, 270.0, 24_500.0, 21, 0.065),
            synth(10.0, 5.0, 24_000.0, 7.5, 0.07),
            spread(0.0, 10.0),
            spread(10.0, -1.0),
            spread(24_515.5, 24_523.75),
            carry(0.0, 7, 0.07),
            carry(100.0, -1, 0.07),
            carry(100.0, 1, -0.07),
            carry(24_000.0, 365, 0.07),
            implied(10.0, 5.0, 0.0, 7, 0.07),
            implied(10.0, 5.0, -3.0, 7, 0.07),
            implied(-1.0, 5.0, 100.0, 7, 0.07),
            cash(0.0, 100.0, 5, 0.07, 1.0),
            cash(100.0, 0.0, 5, 0.07, 1.0),
            cash(100.0, 101.0, -1, 0.07, 1.0),
            cash(100.0, 101.0, 0, 0.07, 1.0),
            cash(24_000.0, 24_055.0, 5, 0.07, 1.0),
            cash(165.0, 164.2, 12, 0.07, 1.0),
            cash(100.0, 100.0, 30, 0.0, 0.0),
            cash(100.0, 100.5, 30, 0.07, -1.0),
            cross(0.0, 10.0),
            cross(10.0, -1.0),
            cross(10.0, 10.0),
            cross(2_850.0, 2_851.4),
            cross(165.0, 164.8),
            scan([], [], 0.07, 1.0),
            scan(
                [
                    {"underlying": "A", "spot": 0, "future_price": 10, "days_to_expiry": 3},
                    {"underlying": "B", "spot": 100, "future_price": 101, "days_to_expiry": None},
                    {"underlying": "C", "spot": 100, "future_price": 101.5, "days_to_expiry": 7},
                ],
                [
                    {"symbol": "A", "price_a": 0, "price_b": 3},
                    {"symbol": "B", "price_a": 10, "price_b": 10},
                    {"symbol": "C", "price_a": 10.02, "price_b": 10},
                ],
                0.07,
                1.0,
            ),
            # Equal rounded keys keep the input order.
            scan(
                [
                    {"underlying": "A", "spot": 100, "future_price": 101, "days_to_expiry": 30},
                    {"underlying": "B", "spot": 200, "future_price": 202, "days_to_expiry": 30},
                ],
                [{"symbol": "A", "price_a": 100, "price_b": 101}, {"symbol": "B", "price_a": 200, "price_b": 202}],
                0.07,
                1.0,
            ),
        ]
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


# ---------------------------------------------------------------------------
# gamma.json: gex walls and top strikes, gamma density
# ---------------------------------------------------------------------------


def gamma_cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []

    def walls(rows: list[dict[str, Any]]) -> dict[str, Any]:
        snap = snapshot({"spot": 1.0, "atm": 0.0}, rows)
        out = gex._detect_oi_walls(snap)  # noqa: SLF001
        positions = []
        for w in out:
            match = next(
                i
                for i, s in enumerate(snap.strikes)
                if s.strike_price == w.strike_price and (s.ce_oi if w.option_type == "CE" else s.pe_oi) == w.oi
            )
            positions.append({"index": match, "option_type": w.option_type})
        return case("oi_walls", {"rows": rows, "n": 3}, positions)

    def top(rows: list[dict[str, Any]], spot: float, lot: int) -> dict[str, Any] | None:
        snap = snapshot({"spot": spot, "atm": 0.0}, rows)
        out = gex.calculate_gex(snap, spot, lot)
        if not out.available:
            return None
        nets = [g.net_gex for g in out.strikes]
        return case("top_gamma", {"nets": nets, "n": 5}, [index_of(out.strikes, g) for g in out.top_gamma_strikes])

    def density(
        fx: dict[str, Any], rows: list[dict[str, Any]], spot: float, dte: float, rate: tuple[float, str] | None
    ) -> dict[str, Any]:
        snap = snapshot(fx, rows)
        dated = None if rate is None else RiskFreeRate(rate=rate[0], applies_from=date.fromisoformat(rate[1]))
        out = outcome(lambda: gamma_density.calculate_gamma_density(snap, spot, dte, dated).to_dict())
        if isinstance(out, dict) and "error" not in out:
            if not rows or spot <= 0:
                out = None
            else:
                out = {
                    k: v
                    for k, v in out.items()
                    if k not in ("underlying", "exchange", "spot_price", "dte_days", "rate", "rate_applies_from")
                }
        return case(
            "gamma_density",
            {
                "rows": rows,
                "atm_strike": fx["atm"],
                "spot": spot,
                "days": dte,
                "rate": None if rate is None else {"rate": rate[0], "from": rate[1]},
            },
            out,
        )

    rate = (0.061449, "2026-12-09")
    for kind in KINDS:

        def make(seed: int, kind: str = kind) -> dict[str, Any]:
            fx = chain(kind, seed)
            group = [
                walls(fx["rows"]),
                density(fx, fx["rows"], fx["spot"], fx["days"], rate),
                density(fx, fx["rows"], fx["spot"], fx["days"], None),
            ]
            t = top(fx["rows"], fx["spot"], 65)
            if t is not None:
                group.append(t)
            return {"fn": "group", "cases": group}

        for group in seeded(make, 2):
            cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        fx = clean_chain("flat", 0 + seed)
        rows = fx["rows"]
        no_quotes = [dict(r, ce_ltp=0.0, pe_ltp=0.0) for r in rows]
        neg_iv = [dict(r) for r in rows]
        neg_iv[2]["ce_iv"] = -4.0
        no_iv = [dict(r, ce_iv=0.0, pe_iv=0.0) for r in rows]
        bad_strike = [dict(r) for r in rows]
        bad_strike[0]["strike"] = 0.0
        offatm = dict(fx, atm=12_345.0)
        cases += [
            walls([]),
            walls([dict(r, ce_oi=0, pe_oi=0) for r in rows]),
            walls(rows[:2]),
            density(fx, [], 24_000.0, 7.0, rate),
            density(fx, rows, 0.0, 7.0, rate),
            density(fx, no_quotes, 24_000.0, 7.0, rate),
            density(fx, neg_iv, 24_000.0, 7.0, rate),
            density(fx, no_iv, 24_000.0, 7.0, rate),
            density(fx, bad_strike, 24_000.0, 7.0, rate),
            density(offatm, rows, 24_000.0, 7.0, rate),
            density(fx, rows, 24_000.0, 0.0, rate),
            density(fx, rows, 24_000.0, 0.2, rate),
            density(fx, rows, 24_000.0, -3.0, rate),
            case("top_gamma", {"nets": [], "n": 5}, []),
            case("top_gamma", {"nets": [3.0, -3.0, 0.0, -0.0, 5.0, -5.0, 1.0], "n": 5}, [4, 5, 0, 1, 6]),
        ]
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


# ---------------------------------------------------------------------------
# portfolio.json: greeks and portfolio_greeks
# ---------------------------------------------------------------------------


def portfolio_cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    P = portfolio_greeks  # noqa: N806

    def exposures(obs: list[dict[str, Any]]) -> dict[str, Any]:
        positions = [
            greeks.OptionPosition(
                symbol=f"S{i}", option_type="CE", action=o["action"], lots=o["lots"], lot_size=o["lot_size"]
            )
            for i, o in enumerate(obs)
        ]
        override = {
            f"S{i}": OptionGreek(delta=o["delta"], gamma=o["gamma"], theta=o["theta"], vega=o["vega"], iv=o["iv"])
            for i, o in enumerate(obs)
        }
        out = outcome(lambda: greeks.PortfolioGreeks().calculate(positions, override))
        if isinstance(out, dict):
            python = out
        else:
            python = {
                "positions": [{k: getattr(p, k) for k in ("delta", "gamma", "theta", "vega")} for p in out.positions],
                "net_delta": out.net_delta,
                "net_gamma": out.net_gamma,
                "net_theta": out.net_theta,
                "net_vega": out.net_vega,
                "is_delta_neutral": out.is_delta_neutral,
            }
        weights = [(1 if o["action"].upper() == "BUY" else -1) * o["lots"] * o["lot_size"] for o in obs]
        native = [
            {k: o[k] for k in ("delta", "gamma", "theta", "vega")} | {"weight": w}
            for o, w in zip(obs, weights, strict=True)
        ]
        return case("exposures", {"positions": native}, python)

    def pct(values: list[float]) -> dict[str, Any]:
        return case(
            "iv_percentile_series",
            {"history": values},
            outcome(lambda: P.iv_percentile(np.array(values, dtype=np.float64))),
        )

    def rank(values: list[float]) -> dict[str, Any]:
        return case(
            "iv_rank_series", {"history": values}, outcome(lambda: P.iv_rank(np.array(values, dtype=np.float64)))
        )

    def attribution(d: float, g: float, t: float, v: float, move: float, iv: float, days: float) -> dict[str, Any]:
        out = P.greeks_pnl_attribution(d, g, t, v, move, iv, days)
        return case(
            "pnl_attribution",
            {
                "net_delta": d,
                "net_gamma": g,
                "net_theta": t,
                "net_vega": v,
                "spot_move": move,
                "iv_change": iv,
                "days": days,
            },
            list(out),
        )

    def pcr(rows: list[tuple[str, str, int]]) -> dict[str, Any]:
        positions = [greeks.OptionPosition(symbol="X", option_type=k, action=a, lots=n, lot_size=1) for k, a, n in rows]
        native = [{"option_type": k.upper(), "is_buy": a.upper() == "BUY", "lots": n} for k, a, n in rows]
        return case("portfolio_pcr", {"positions": native}, P.portfolio_pcr(positions))

    def pain(strikes: list[float], ce: list[int], pe: list[int], lot: int) -> dict[str, Any]:
        def run() -> dict[str, Any]:
            out = P.max_pain_enhanced(strikes, ce, pe, lot)
            return {
                "max_pain_strike": out.max_pain_strike,
                "pain_by_strike": list(out.pain_by_strike.items()),
                "min_pain_strike": out.min_pain_strike,
            }

        return case("pain_surface", {"strikes": strikes, "ce_oi": ce, "pe_oi": pe, "lot_size": lot}, outcome(run))

    def make(seed: int) -> dict[str, Any]:
        rng = random.Random(f"portfolio-{seed}")
        obs = [
            {
                "delta": round(rng.uniform(-1, 1), 4),
                "gamma": round(rng.uniform(0, 0.002), 6),
                "theta": round(rng.uniform(-30, 0), 2),
                "vega": round(rng.uniform(0, 25), 2),
                "iv": round(rng.uniform(9, 30), 2),
                "action": rng.choice(("BUY", "SELL", "sell")),
                "lots": rng.randint(1, 6),
                "lot_size": rng.choice((25, 65, 75)),
            }
            for _ in range(rng.randint(1, 8))
        ]
        hist = [round(rng.uniform(9, 30), 2) for _ in range(rng.randint(2, 30))]
        fx = chain(rng.choice(KINDS), seed)
        strikes = [r["strike"] for r in fx["rows"]]
        group = [
            exposures(obs),
            pct(hist),
            rank(hist),
            attribution(
                round(rng.uniform(-200, 200), 3),
                round(rng.uniform(-2, 2), 5),
                round(rng.uniform(-900, 0), 2),
                round(rng.uniform(-600, 600), 2),
                round(rng.uniform(-300, 300), 2),
                round(rng.uniform(-3, 3), 2),
                rng.choice((0.5, 1.0, 2.0)),
            ),
            pcr(
                [
                    (rng.choice(("CE", "PE", "pe")), rng.choice(("BUY", "SELL")), rng.randint(1, 9))
                    for _ in range(rng.randint(1, 8))
                ]
            ),
            pain(strikes, [r["ce_oi"] for r in fx["rows"]], [r["pe_oi"] for r in fx["rows"]], rng.choice((1, 65))),
        ]
        return {"fn": "group", "cases": group}

    for group in seeded(make, 12):
        cases.extend(group["cases"])

    def edges(seed: int) -> dict[str, Any]:
        cases: list[dict[str, Any]] = []
        cases += [
            exposures([]),
            exposures(
                [
                    {
                        "delta": 0.5,
                        "gamma": 0.001,
                        "theta": -5.0,
                        "vega": 10.0,
                        "iv": 15.0,
                        "action": "BUY",
                        "lots": 1,
                        "lot_size": 65,
                    },
                    {
                        "delta": 0.5,
                        "gamma": 0.001,
                        "theta": -5.0,
                        "vega": 10.0,
                        "iv": 15.0,
                        "action": "SELL",
                        "lots": 1,
                        "lot_size": 65,
                    },
                ]
            ),
            exposures(
                [
                    {
                        "delta": 1e16,
                        "gamma": 0.0,
                        "theta": 0.0,
                        "vega": 0.0,
                        "iv": 0.0,
                        "action": "BUY",
                        "lots": 1,
                        "lot_size": 1,
                    },
                    {
                        "delta": 1.0,
                        "gamma": 0.0,
                        "theta": 0.0,
                        "vega": 0.0,
                        "iv": 0.0,
                        "action": "BUY",
                        "lots": 1,
                        "lot_size": 1,
                    },
                    {
                        "delta": -1e16,
                        "gamma": 0.0,
                        "theta": 0.0,
                        "vega": 0.0,
                        "iv": 0.0,
                        "action": "BUY",
                        "lots": 1,
                        "lot_size": 1,
                    },
                ]
            ),
            pct([]),
            pct([20.0]),
            pct([10.0, 20.0, 20.0, 20.0]),
            pct([10.0, float("nan")]),
            pct([10.0, float("inf")]),
            rank([]),
            rank([20.0]),
            rank([15.0, 15.0]),
            rank([10.0, 30.0, 20.0]),
            rank([float("nan"), 1.0]),
            attribution(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
            attribution(10.0, 1.0, -5.0, 3.0, 0.005, 0.125, 1.0),
            attribution(0.1, 0.2, 0.3, 0.0, 1.0, 0.0, 1.0),
            pcr([]),
            pcr([("CE", "SELL", 3)]),
            pcr([("PE", "BUY", 2)]),
            pcr([("CE", "BUY", 3), ("PE", "BUY", 2)]),
            pcr([("CE", "BUY", 3), ("CE", "BUY", -3), ("PE", "BUY", 2)]),
            pcr([("XX", "BUY", 3), ("CE", "buy", 1)]),
            pain([], [], [], 1),
            pain([100.0], [1, 2], [3], 1),
            pain([100.0], [5], [5], 65),
            pain([100.0, 100.0, 110.0], [5, 10, 2], [1, 8, 3], 1),
            pain([100.0, 110.0, 120.0], [0, 0, 0], [0, 0, 0], 1),
            pain([120.0, 100.0, 110.0], [3, 4, 5], [6, 7, 8], 2),
        ]
        return {"fn": "group", "cases": cases}

    cases.extend(seeded(edges, 1)[0]["cases"])
    return cases


def main() -> None:
    write("positioning.json", positioning_cases())
    write("analytics.json", analytics_cases())
    write("smile.json", smile_cases())
    write("straddle.json", straddle_cases())
    write("basis.json", basis_cases())
    write("gamma.json", gamma_cases())
    write("portfolio.json", portfolio_cases())


if __name__ == "__main__":
    main()
