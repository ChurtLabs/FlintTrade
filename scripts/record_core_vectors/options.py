"""Record golden vectors for flinttrade-core's ``options`` module.

Run from the repository root:

    uv run python scripts/record_core_vectors/options.py

It writes JSON files under ``crates/core/tests/vectors/options/`` holding
inputs and the answers today's copies of the option maths give for them. The
Rust tests in ``crates/core/tests/options_vectors.rs`` replay them, and
``packages/core/native/tests/test_native_options.py`` checks Rust against the
live Python. Recording again gives byte-identical files unless a copy changed;
review any diff before committing.

Copies recorded, one file each:

* ``screener_greeks.json``: ``flinttrade_screener.greeks`` (``_option_value``,
  ``_bs_greeks``), used by ``PortfolioGreeks.local_greeks`` and
  ``gamma_density``
* ``portfolio_rho.json``: ``flinttrade_screener.portfolio_greeks._bs_rho``
* ``payoff_engine.json``: ``flinttrade_screener.options_payoff`` (prices,
  Greeks and whole strategies through ``OptionsPayoffEngine``)
* ``vol_surface.json``: ``flinttrade_screener.vol_surface`` (Black-76 price and
  bisection IV, and the per-strike IV curve)
* ``tick_engine.json``: the tick engine's ``black_scholes_greeks``
* ``terminal.json``: the terminal's ``optionsMath.ts``, through Node (skipped
  with a note when Node is not installed)
* ``rates.json``: the risk-free rate each copy uses by default
* ``normal.json``: the standard normal from ``math.erfc``

The independent reference is recorded separately, from a throwaway
environment outside the repository that has ``py_vollib`` (never a project
dependency):

    uv venv /tmp/optref && uv pip install --python /tmp/optref py_vollib
    /tmp/optref/bin/python scripts/record_core_vectors/options.py --reference

which writes ``reference_black.json`` and ``reference_black_scholes.json``.
"""

from __future__ import annotations

import inspect
import json
import math
import random
import re
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "options"
TERMINAL_HELPER = Path(__file__).resolve().with_name("options_terminal.mjs")
TERMINAL_SOURCE = ROOT / "packages" / "apps" / "terminal" / "src" / "lib" / "optionsMath.ts"

# Underlyings at the scale of an index, a bank index, a stock and an MCX
# commodity future, so the maths is checked at the sizes it meets.
UNDERLYINGS = (24_000.0, 52_000.0, 100.0, 6_500.0)
DAYS = (1 / 24, 0.25, 1.0, 2.0, 7.0, 14.0, 30.0, 60.0, 90.0, 180.0, 365.0)
VOLS = (0.05, 0.1, 0.12, 0.15, 0.2, 0.3, 0.5, 1.0)
RATES = (0.0, 0.065, 0.07)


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


def _cases(seed: int, count: int) -> list[dict[str, Any]]:
    """Seeded option terms across the grids, plus the edges every copy meets."""
    rng = random.Random(seed)
    cases = []
    for _ in range(count):
        spot = rng.choice(UNDERLYINGS)
        step = 0.5 if spot < 1_000 else 50.0
        strike = round(spot * rng.uniform(0.8, 1.2) / step) * step
        cases.append(
            {
                "kind": rng.choice(("CE", "PE")),
                "spot": spot,
                "strike": strike,
                "years": rng.choice(DAYS) / 365.0,
                "rate": rng.choice(RATES),
                "vol": rng.choice(VOLS),
            }
        )
    for kind in ("CE", "PE"):
        for strike in (23_900.0, 24_000.0, 24_100.0):
            for years in (0.0, -1 / 365.0):
                cases.append(
                    {"kind": kind, "spot": 24_000.0, "strike": strike, "years": years, "rate": 0.065, "vol": 0.15}
                )
            cases.append(
                {"kind": kind, "spot": 24_000.0, "strike": strike, "years": 7 / 365.0, "rate": 0.065, "vol": 0.0}
            )
    return cases


def _flag(kind: str) -> str:
    return "c" if kind == "CE" else "p"


def _degenerate(case: dict[str, Any]) -> bool:
    return case["years"] <= 0 or case["vol"] <= 0


# ---------------------------------------------------------------------------
# Today's Python copies
# ---------------------------------------------------------------------------


def record_normal() -> None:
    xs = [round(-10 + 0.05 * i, 2) for i in range(401)] + [-38.0, -37.5, -30.0, -20.0, 20.0, 37.5, 38.0]
    rows = [
        {"x": x, "cdf": 0.5 * math.erfc(-x / math.sqrt(2)), "pdf": math.exp(-0.5 * x * x) / math.sqrt(2 * math.pi)}
        for x in xs
    ]
    _write("normal.json", {"source": "math.erfc", "cases": rows})


def record_screener_greeks() -> None:
    from flinttrade_screener.greeks import _bs_greeks, _option_value

    rows = []
    for case in _cases(101, 500):
        flag = _flag(case["kind"])
        args = (case["spot"], case["strike"], case["years"], case["rate"], case["vol"])
        greek = _bs_greeks(flag, *args)
        rows.append(
            {
                **case,
                "degenerate": _degenerate(case),
                "value": _option_value(flag, *args),
                "delta": greek.delta,
                "gamma": greek.gamma,
                "theta": greek.theta,
                "vega": greek.vega,
                "iv": greek.iv,
            }
        )
    # gamma_density's intraday horizon: one calendar day, rate 0 by default.
    for strike in (23_500.0, 23_900.0, 24_000.0, 24_100.0, 24_500.0):
        for kind in ("CE", "PE"):
            case = {"kind": kind, "spot": 24_000.0, "strike": strike, "years": 1 / 365.0, "rate": 0.0, "vol": 0.13}
            greek = _bs_greeks(_flag(kind), 24_000.0, strike, 1 / 365.0, 0.0, 0.13)
            rows.append(
                {
                    **case,
                    "degenerate": False,
                    "value": _option_value(_flag(kind), 24_000.0, strike, 1 / 365.0, 0.0, 0.13),
                    "delta": greek.delta,
                    "gamma": greek.gamma,
                    "theta": greek.theta,
                    "vega": greek.vega,
                    "iv": greek.iv,
                }
            )
    _write(
        "screener_greeks.json",
        {
            "copy": "flinttrade_screener.greeks._bs_greeks and _option_value",
            "rounding": {"delta": 4, "gamma": 6, "theta": 2, "vega": 2, "iv": 2},
            "cases": rows,
        },
    )


def record_portfolio_rho() -> None:
    from flinttrade_screener.portfolio_greeks import _bs_rho

    rows = []
    for case in _cases(202, 300):
        args = (case["spot"], case["strike"], case["years"], case["rate"], case["vol"])
        rows.append({**case, "degenerate": _degenerate(case), "rho": _bs_rho(_flag(case["kind"]), *args)})
    _write(
        "portfolio_rho.json",
        {
            "copy": "flinttrade_screener.portfolio_greeks._bs_rho (central difference, per rate point)",
            "rounding": {"rho": 4},
            "cases": rows,
        },
    )


STRATEGIES: list[dict[str, Any]] = [
    {"name": "long_call", "legs": [("BUY", "CE", 24_000, 1, 180.0, 65)]},
    {"name": "long_put", "legs": [("BUY", "PE", 24_000, 1, 160.0, 65)]},
    {"name": "short_put", "legs": [("SELL", "PE", 24_000, 1, 160.0, 65)]},
    {"name": "short_call", "legs": [("SELL", "CE", 24_000, 1, 180.0, 65)]},
    {"name": "short_straddle", "legs": [("SELL", "CE", 24_000, 1, 200.0, 75), ("SELL", "PE", 24_000, 1, 210.0, 75)]},
    {"name": "long_strangle", "legs": [("BUY", "CE", 24_500, 2, 60.0, 65), ("BUY", "PE", 23_500, 2, 55.0, 65)]},
    {"name": "bull_call_spread", "legs": [("BUY", "CE", 24_000, 1, 180.0, 65), ("SELL", "CE", 24_300, 1, 70.0, 65)]},
    {"name": "bear_put_spread", "legs": [("BUY", "PE", 24_000, 1, 160.0, 65), ("SELL", "PE", 23_700, 1, 60.0, 65)]},
    {
        "name": "iron_condor",
        "legs": [
            ("BUY", "PE", 23_400, 1, 20.0, 65),
            ("SELL", "PE", 23_700, 1, 55.0, 65),
            ("SELL", "CE", 24_300, 1, 60.0, 65),
            ("BUY", "CE", 24_600, 1, 22.0, 65),
        ],
    },
    {
        "name": "call_ratio_backspread",
        "legs": [("SELL", "CE", 24_000, 1, 180.0, 65), ("BUY", "CE", 24_300, 2, 70.0, 65)],
    },
    {
        "name": "stock_bear_put_spread",
        "spot": 100.0,
        "legs": [("BUY", "PE", 100, 3, 4.0, 1), ("SELL", "PE", 90, 3, 1.0, 1)],
    },
]


def record_payoff_engine() -> None:
    from flinttrade_screener import options_payoff as op

    prices, greeks = [], []
    for case in _cases(303, 400):
        flag = _flag(case["kind"])
        args = (case["spot"], case["strike"], case["years"], case["rate"], case["vol"])
        prices.append({**case, "degenerate": _degenerate(case), "price": op._bs_price(flag, *args)})
        delta, gamma, theta, vega = op._bs_greeks_full(flag, *args)
        greeks.append(
            {
                **case,
                "degenerate": _degenerate(case) or case["spot"] <= 0,
                "delta": delta,
                "gamma": gamma,
                "theta": theta,
                "vega": vega,
            }
        )

    engine = op.OptionsPayoffEngine()
    strategies = []
    for strategy in STRATEGIES:
        spot = strategy.get("spot", 24_000.0)
        legs = [
            op.OptionLeg(side=side, option_type=kind, strike=strike, lots=lots, premium=premium, lot_size=lot_size)
            for side, kind, strike, lots, premium, lot_size in strategy["legs"]
        ]
        for iv, days, rate in ((0.15, 7, 0.065), (0.2, 30, 0.065), (0.12, 2, 0.0)):
            result = engine.calculate(legs, spot=spot, iv=iv, days_to_expiry=days, risk_free_rate=rate)
            strategies.append(
                {
                    "name": strategy["name"],
                    "spot": spot,
                    "iv": iv,
                    "days": days,
                    "rate": rate,
                    "legs": [list(leg) for leg in strategy["legs"]],
                    "max_profit": result.max_profit,
                    "max_loss": result.max_loss,
                    "breakevens": result.breakevens,
                    "net_premium": result.net_premium,
                    "net_delta": result.net_delta,
                    "net_gamma": result.net_gamma,
                    "net_theta": result.net_theta,
                    "net_vega": result.net_vega,
                    "pop": result.pop,
                    "at_expiry": [
                        [p.spot, p.pnl]
                        for p in engine.payoff_at_expiry(legs, spot_range=(spot * 0.7, spot * 1.3), n_points=41)
                    ],
                    "before_expiry": [
                        [p.spot, p.pnl]
                        for p in engine.payoff_before_expiry(
                            legs, spot=spot, iv=iv, days=days, risk_free_rate=rate, n_points=21
                        )
                    ],
                }
            )
    _write(
        "payoff_engine.json",
        {
            "copy": "flinttrade_screener.options_payoff",
            "rounding": {
                "delta": 6,
                "gamma": 8,
                "theta": 4,
                "vega": 4,
                "summary": 2,
                "net_delta": 4,
                "net_gamma": 8,
                "net_theta": 4,
                "net_vega": 4,
                "pop": 4,
            },
            "default_rate": op._DEFAULT_RISK_FREE_RATE,
            "grid_points": op._DEFAULT_N_POINTS,
            "monte_carlo_samples": op._MC_SAMPLES,
            "prices": prices,
            "greeks": greeks,
            "strategies": strategies,
        },
    )


def record_vol_surface() -> None:
    from flinttrade_screener import vol_surface as vs

    prices, ivs = [], []
    rng = random.Random(404)
    for case in _cases(404, 300):
        if case["kind"] != "CE" or case["years"] <= 0:
            continue
        forward, strike, years, vol = case["spot"], case["strike"], case["years"], case["vol"]
        price = vs._black76_call(forward, strike, years, vol)
        prices.append({"forward": forward, "strike": strike, "years": years, "vol": vol, "price": price})
        # The solver's input: the model price, nudged by up to a tick, plus
        # prices it cannot solve (below intrinsic, above the upper bound).
        market = round(price + rng.choice((0.0, 0.05, -0.05)), 2)
        ivs.append(
            {
                "forward": forward,
                "strike": strike,
                "years": years,
                "price": market,
                "iv": vs._black76_iv(market, forward, strike, years),
            }
        )
    for forward, strike, years, market in (
        (24_000.0, 23_500.0, 7 / 365.0, 450.0),
        (24_000.0, 24_000.0, 7 / 365.0, 24_500.0),
        (24_000.0, 24_000.0, 7 / 365.0, 23_990.0),
        (24_000.0, 25_000.0, 7 / 365.0, 0.0),
        (24_000.0, 25_000.0, 7 / 365.0, 0.01),
    ):
        ivs.append(
            {
                "forward": forward,
                "strike": strike,
                "years": years,
                "price": market,
                "iv": vs._black76_iv(market, forward, strike, years),
            }
        )

    # A chain priced at one volatility with today's discounting, so a correct
    # solver gives that volatility back for calls and puts alike.
    forward, years, vol = 24_000.0, 7 / 365.0, 0.14
    discount = math.exp(-vs._RISK_FREE_RATE * years)
    chain = []
    for strike in range(23_500, 24_550, 100):
        call = vs._black76_call(forward, float(strike), years, vol)
        put = call - discount * (forward - strike)
        chain.append(
            {"strike": float(strike), "ce_ltp": round(call, 2), "pe_ltp": round(put, 2), "ce_iv": 0, "pe_iv": 0}
        )
    curve = vs._extract_iv_curve("7D", {"dte": 7, "spot": forward, "strikes": chain}, forward)
    _write(
        "vol_surface.json",
        {
            "copy": "flinttrade_screener.vol_surface",
            "discount_rate": vs._RISK_FREE_RATE,
            "forward_is_spot": True,
            "prices": prices,
            "ivs": ivs,
            "chain": {
                "forward": forward,
                "years": 7 / 365.0,
                "vol": vol,
                "strikes": chain,
                "call_ivs_percent": curve.call_ivs,
                "put_ivs_percent": curve.put_ivs,
            },
        },
    )


def record_tick_engine() -> None:
    try:
        import tick_engine
    except ImportError:
        print("tick_engine is not built; tick_engine.json left as it was", file=sys.stderr)
        return
    rows = []
    for case in _cases(505, 300):
        g = tick_engine.black_scholes_greeks(
            case["spot"], case["strike"], case["rate"], case["vol"], case["years"], case["kind"] == "CE"
        )
        rows.append(
            {
                **case,
                "degenerate": _degenerate(case),
                "delta": g.delta,
                "gamma": g.gamma,
                "theta": g.theta,
                "vega": g.vega,
                "rho": g.rho,
            }
        )
    _write(
        "tick_engine.json",
        {"copy": "packages/core/ticks/src/strategies/options.rs black_scholes_greeks", "cases": rows},
    )


def record_terminal() -> None:
    node = shutil.which("node")
    if node is None:
        print("node not found; terminal.json left as it was", file=sys.stderr)
        return
    cases = [{**case, "rate": None if i % 3 == 0 else case["rate"]} for i, case in enumerate(_cases(606, 300))]
    run = subprocess.run(
        [node, "--experimental-strip-types", "--no-warnings", str(TERMINAL_HELPER)],
        input=json.dumps(cases),
        capture_output=True,
        text=True,
        check=True,
        cwd=ROOT,
    )
    rows = []
    for answer in json.loads(run.stdout):
        greeks = answer.pop("greeks")
        rows.append({**answer, "degenerate": _degenerate(answer), **greeks})
    _write(
        "terminal.json",
        {
            "copy": "packages/apps/terminal/src/lib/optionsMath.ts bsGreeks",
            "note": "rate null means the call left the rate out (the module's default); gamma is per 1,000 units",
            "cases": rows,
        },
    )


def record_rates() -> None:
    from flinttrade_screener import gamma_density, options_payoff, vol_surface
    from flinttrade_screener.greeks import PortfolioGreeks
    from flinttrade_screener.portfolio_greeks import EnhancedPortfolioGreeks

    def default(function: Any, name: str) -> float:
        return inspect.signature(function).parameters[name].default

    rates: dict[str, Any] = {
        "greeks.PortfolioGreeks.local_greeks": default(PortfolioGreeks.local_greeks, "risk_free_rate"),
        "portfolio_greeks.EnhancedPortfolioGreeks.calculate_enhanced": default(
            EnhancedPortfolioGreeks.calculate_enhanced, "risk_free_rate"
        ),
        "options_payoff.OptionsPayoffEngine.calculate": default(
            options_payoff.OptionsPayoffEngine.calculate, "risk_free_rate"
        ),
        "vol_surface._black76_call (fixed, not an argument)": vol_surface._RISK_FREE_RATE,
        "gamma_density.calculate_gamma_density": default(gamma_density.calculate_gamma_density, "risk_free_rate"),
    }
    try:
        import tick_engine

        rates["tick_engine.OptionsConfig"] = tick_engine.OptionsConfig().risk_free_rate
    except ImportError:
        pass
    source = TERMINAL_SOURCE.read_text(encoding="utf-8")
    match = re.search(r"input\.rate \?\? ([0-9.]+);", source)
    if match is None:
        raise SystemExit("optionsMath.ts no longer defaults its rate the way this recorder reads it")
    rates["optionsMath.ts bsGreeks"] = float(match.group(1))
    _write("rates.json", {"rates": [{"copy": name, "rate": rate} for name, rate in rates.items()]})


# ---------------------------------------------------------------------------
# The independent reference (py_vollib, from a throwaway environment)
# ---------------------------------------------------------------------------


def record_reference() -> None:
    import warnings

    warnings.simplefilter("ignore")
    from py_vollib.black import black
    from py_vollib.black.greeks import analytical as black_greeks
    from py_vollib.black.implied_volatility import implied_volatility
    from py_vollib.black_scholes import black_scholes
    from py_vollib.black_scholes.greeks import analytical as bs_greeks

    black_rows = []
    for case in _cases(707, 400):
        if _degenerate(case):
            continue
        flag = _flag(case["kind"])
        forward, strike, years, rate, vol = (case["spot"], case["strike"], case["years"], case["rate"], case["vol"])
        row = {
            "kind": case["kind"],
            "forward": forward,
            "strike": strike,
            "years": years,
            "rate": rate,
            "vol": vol,
            "price": black(flag, forward, strike, years, rate, vol),
        }
        for greek in ("delta", "gamma", "vega", "theta", "rho"):
            row[greek] = float(getattr(black_greeks, greek)(flag, forward, strike, years, rate, vol))
        black_rows.append(row)

    iv_rows = []
    rng = random.Random(708)
    for case in _cases(708, 400):
        if _degenerate(case):
            continue
        flag = _flag(case["kind"])
        forward, strike, years, rate = case["spot"], case["strike"], case["years"], case["rate"]
        discount = math.exp(-rate * years)
        price = black(flag, forward, strike, years, rate, case["vol"])
        bound = discount * (forward if flag == "c" else strike)
        intrinsic = discount * max(0.0, (forward - strike) if flag == "c" else (strike - forward))
        price = rng.choice((price, price, price, intrinsic * 0.999, bound * 1.001))
        row: dict[str, Any] = {
            "kind": case["kind"],
            "forward": forward,
            "strike": strike,
            "years": years,
            "rate": rate,
            "price": price,
        }
        try:
            row["iv"] = implied_volatility(price, forward, strike, rate, years, flag)
            row["error"] = None
        except Exception as exc:  # noqa: BLE001 - the reference's exception names are the data
            row["iv"] = None
            row["error"] = type(exc).__name__
        iv_rows.append(row)
    _write(
        "reference_black.json",
        {"reference": "py_vollib.black (Let's be rational)", "prices": black_rows, "ivs": iv_rows},
    )

    bs_rows = []
    for case in _cases(709, 300):
        if _degenerate(case):
            continue
        flag = _flag(case["kind"])
        args = (case["spot"], case["strike"], case["years"], case["rate"], case["vol"])
        row = {**case, "price": black_scholes(flag, *args)}
        for greek in ("delta", "gamma", "vega", "theta", "rho"):
            row[greek] = float(getattr(bs_greeks, greek)(flag, *args))
        bs_rows.append(row)
    _write("reference_black_scholes.json", {"reference": "py_vollib.black_scholes", "cases": bs_rows})


def main() -> None:
    if "--reference" in sys.argv[1:]:
        record_reference()
        return
    record_normal()
    record_rates()
    record_screener_greeks()
    record_portfolio_rho()
    record_payoff_engine()
    record_vol_surface()
    record_tick_engine()
    record_terminal()


if __name__ == "__main__":
    main()
