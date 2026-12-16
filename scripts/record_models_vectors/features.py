"""Record golden vectors for the signal features, labels and split in Rust.

Run from the repository root:

    python scripts/record_models_vectors/features.py

It runs ``engineer_features``, ``generate_labels`` and
``walk_forward_split_bounds`` from ``flinttrade_ai.signals`` (this
checkout's copy) on seeded bar series and writes their results, or the
error each one raises, to ``crates/models/tests/vectors/features.json``.
``crates/models/tests/features.rs`` runs the Rust port on the same input.

The series cover a daily random walk, intraday bars with overnight gaps,
optional market data (one series shorter than the bars and one empty), flat
prices, zero volume, the shortest series that gives rows and one too short,
large and small prices, and a zero close, which Python refuses.

Only the standard library and the AI package are needed. Recording again
gives a byte-identical file; review any diff before committing.
"""

from __future__ import annotations

import json
import math
import random
import sys
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "models" / "tests" / "vectors" / "features.json"
sys.path.insert(0, str(ROOT / "packages/services/ai/src"))

from flinttrade_ai.signals import (  # noqa: E402
    engineer_features,
    generate_labels,
    walk_forward_split_bounds,
)


def _walk(seed: int, count: int, *, start: float = 1000.0, sigma: float = 0.012, gap_every: int = 0) -> list[dict[str, Any]]:
    """A seeded random walk; with ``gap_every``, a larger jump every so many bars."""
    rng = random.Random(seed)
    price = start
    bars = []
    for i in range(count):
        change = rng.gauss(0.0, sigma)
        if gap_every and i and i % gap_every == 0:
            change += rng.choice((-0.06, 0.05))
        open_ = price * (1.0 + rng.gauss(0.0, sigma / 4)) if gap_every and i % gap_every == 0 else price
        close = max(start / 100, price * (1.0 + change))
        high = max(open_, close) * (1.0 + abs(rng.gauss(0.0, sigma / 3)))
        low = min(open_, close) * (1.0 - abs(rng.gauss(0.0, sigma / 3)))
        bars.append(
            {
                "open": round(open_, 2),
                "high": round(high, 2),
                "low": round(low, 2),
                "close": round(close, 2),
                "volume": rng.randint(1_000, 90_000),
            }
        )
        price = close
    return bars


def _series() -> list[dict[str, Any]]:
    flat = [{"open": 250.5, "high": 250.5, "low": 250.5, "close": 250.5, "volume": 1200} for _ in range(40)]
    zero_volume = [dict(bar, volume=0) for bar in _walk(11, 50)]
    zero_close = _walk(12, 40)
    zero_close[25] = dict(zero_close[25], close=0.0)
    market_bars = _walk(13, 80)
    pcr = [round(0.6 + 0.01 * (i % 37), 4) for i in range(70)]
    max_pain = [round(math.sin(i / 7) * 2.5, 6) for i in range(80)]
    iv = [round((i * 17 % 100) / 100, 2) for i in range(80)]
    return [
        {"name": "daily_walk", "bars": _walk(1, 160)},
        {"name": "intraday_with_gaps", "bars": _walk(2, 150, start=48210.0, sigma=0.002, gap_every=25)},
        {"name": "market_data", "bars": market_bars, "pcr": pcr, "max_pain": max_pain, "iv_percentile": iv},
        {"name": "empty_market_data", "bars": _walk(14, 45), "pcr": [], "max_pain": [], "iv_percentile": []},
        {"name": "flat_prices", "bars": flat},
        {"name": "zero_volume", "bars": zero_volume},
        {"name": "shortest", "bars": _walk(15, 30)},
        {"name": "too_short", "bars": _walk(16, 29)},
        {"name": "large_prices", "bars": _walk(17, 60, start=98_765.43, sigma=0.03)},
        {"name": "small_prices", "bars": _walk(18, 60, start=1.37, sigma=0.05)},
        {"name": "zero_close", "bars": zero_close},
    ]


def _features(case: dict[str, Any]) -> dict[str, Any]:
    out: dict[str, Any] = {key: case[key] for key in ("name", "bars", "pcr", "max_pain", "iv_percentile") if key in case}
    try:
        result = engineer_features(
            case["bars"],
            pcr_values=case.get("pcr"),
            max_pain_values=case.get("max_pain"),
            iv_percentile_values=case.get("iv_percentile"),
        )
    except ZeroDivisionError:
        out["error"] = "ZeroDivisionError"
        return out
    out["names"] = result.names
    out["rows"] = result.values
    return out


def _labels(closes: list[float]) -> list[dict[str, Any]]:
    rules: list[dict[str, Any]] = [
        {},
        {"lookahead": 1},
        {"lookahead": 10, "threshold_pct": 0.2},
        {"threshold_pct": 1.5},
        {"buy_threshold_pct": 0.8, "sell_threshold_pct": -0.3},
        {"lookahead": 400},
        {"threshold_pct": float("nan")},
        {"threshold_pct": 0.0},
        {"buy_threshold_pct": -1.0},
        {"buy_threshold_pct": float("inf")},
        {"sell_threshold_pct": 0.0},
        {"sell_threshold_pct": float("-inf")},
    ]
    cases = []
    for rule in rules:
        entry: dict[str, Any] = {key: (str(value) if isinstance(value, float) and not math.isfinite(value) else value) for key, value in rule.items()}
        try:
            entry["labels"] = generate_labels(closes, **rule)
        except ValueError as error:
            entry["error"] = str(error)
        cases.append(entry)
    return cases


def _splits() -> list[dict[str, Any]]:
    cases = []
    for count, ratio, lookahead in [
        (100, 0.2, 5),
        (135, 0.2, 5),
        (7, 0.3, 1),
        (1000, 0.15, 10),
        (37, 0.33, 3),
        (10, 0.2, 8),
        (10, 0.0, 1),
        (10, 1.0, 1),
        (10, 0.2, 0),
        (1, 0.5, 1),
    ]:
        entry: dict[str, Any] = {"count": count, "test_ratio": ratio, "lookahead": lookahead}
        try:
            entry["bounds"] = list(walk_forward_split_bounds(count, test_ratio=ratio, lookahead=lookahead))
        except ValueError as error:
            entry["error"] = str(error)
        cases.append(entry)
    return cases


def main() -> None:
    series = _series()
    closes = [float(bar["close"]) for bar in series[0]["bars"]]
    document = {
        "features": [_features(case) for case in series],
        "labels": {"closes": closes, "cases": _labels(closes)},
        "labels_zero_close": {"closes": [float(bar["close"]) for bar in series[-1]["bars"]]},
        "splits": _splits(),
    }
    try:
        generate_labels(document["labels_zero_close"]["closes"])
    except ZeroDivisionError:
        document["labels_zero_close"]["error"] = "ZeroDivisionError"
    OUT.write_text(json.dumps(document, indent=1) + "\n", encoding="utf-8")
    print(f"wrote {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
