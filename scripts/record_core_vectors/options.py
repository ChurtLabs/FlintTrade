"""Record golden vectors for flinttrade-core's ``options`` module.

Run from the repository root:

    uv run python scripts/record_core_vectors/options.py

It writes JSON files under ``crates/core/tests/vectors/options/`` holding
inputs and the answers today's copies of the option maths give for them. The
Rust tests in ``crates/core/tests/options_vectors.rs`` replay them, and
``packages/core/native/tests/test_native_options.py`` checks the native
bindings against them. Recording again gives byte-identical files unless a
copy changed; review any diff before committing.

Copies recorded, one file each:

* ``tick_engine.json``: the tick engine's ``black_scholes_greeks``
* ``terminal.json``: the terminal's ``optionsMath.ts``, through Node (skipped
  with a note when Node is not installed)
* ``normal.json``: the standard normal from ``math.erfc``

``screener_greeks.json``, ``portfolio_rho.json``, ``payoff_engine.json``,
``vol_surface.json`` and ``rates.json`` hold the screener's Python copies'
answers and default rates, recorded before those copies were deleted. They
can no longer be recorded and stay as committed.

The independent reference is recorded separately, from a throwaway
environment outside the repository that has ``py_vollib`` (never a project
dependency):

    uv venv /tmp/optref && uv pip install --python /tmp/optref py_vollib
    /tmp/optref/bin/python scripts/record_core_vectors/options.py --reference

which writes ``reference_black.json`` and ``reference_black_scholes.json``.
"""

from __future__ import annotations

import json
import math
import random
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "options"
TERMINAL_HELPER = Path(__file__).resolve().with_name("options_terminal.mjs")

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
# The copies that remain
# ---------------------------------------------------------------------------


def record_normal() -> None:
    xs = [round(-10 + 0.05 * i, 2) for i in range(401)] + [-38.0, -37.5, -30.0, -20.0, 20.0, 37.5, 38.0]
    rows = [
        {"x": x, "cdf": 0.5 * math.erfc(-x / math.sqrt(2)), "pdf": math.exp(-0.5 * x * x) / math.sqrt(2 * math.pi)}
        for x in xs
    ]
    _write("normal.json", {"source": "math.erfc", "cases": rows})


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
    record_tick_engine()
    record_terminal()


if __name__ == "__main__":
    main()
