"""Record golden vectors for flinttrade-core's chart and link-bus contracts.

The chart data contracts (``flinttrade_core::chart``) and the link-bus shapes
(``flinttrade_core::link``) must read today's JSON and write it back
value-equal. This script builds real payloads with made-up data and writes
them to ``crates/core/tests/vectors/chart/*.json``:

- from Python, through the models and routes that serve them:
  ``FuturesOHLCV`` and the sample candles (bars), ``POST
  /api/v1/indicators/compute`` (indicator series), ``POST /api/v1/oiprofile``
  (the OI overlay) and ``GET``/``POST /api/v1/chart`` (saved preferences);
- from the terminal's TypeScript, for shapes only the terminal writes today:
  the saved-drawing envelope, the saved chart view, the OI overlay bar and
  the ``fdc3.instrument`` context. ``chart_ts.mjs`` runs those helpers under
  Node, which strips the types itself. The link channels and intents are read
  from the terminal's source.

Rows where the Rust contract deliberately differs from today's code name the
Known-failures register entry in ``docs/RUST.md`` under ``differs`` and give
the Rust answer under ``rust``.

Run it again whenever one of those payloads changes::

    uv run python scripts/record_core_vectors/chart.py
"""

from __future__ import annotations

import dataclasses
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "chart"
TS_HELPER = Path(__file__).with_name("chart_ts.mjs")
FDC3 = ROOT / "packages" / "apps" / "terminal" / "src" / "services" / "fdc3"

# 2026-12-07 09:15 IST, and five-minute bars from there.
OPEN = 1_765_079_100
STEP = 300


def _flask_client(*blueprints: Any) -> Any:
    from flask import Flask  # noqa: PLC0415

    app = Flask("record_core_vectors_chart")
    for blueprint in blueprints:
        app.register_blueprint(blueprint)
    return app.test_client()


def _made_up_bars(count: int) -> list[dict[str, Any]]:
    """A gently trending series with round-trippable two-decimal prices."""
    bars = []
    price = 24_000.0
    for i in range(count):
        move = round(((i * 37) % 23 - 11) * 1.75, 2)
        open_p = round(price, 2)
        close_p = round(price + move, 2)
        high_p = round(max(open_p, close_p) + 4.25, 2)
        low_p = round(min(open_p, close_p) - 3.5, 2)
        bars.append(
            {
                "time": OPEN + i * STEP,
                "open": open_p,
                "high": high_p,
                "low": low_p,
                "close": close_p,
                "volume": 1000 + (i * 113) % 700,
            }
        )
        price = close_p
    return bars


# ---------------------------------------------------------------------------
# Python payloads
# ---------------------------------------------------------------------------


def record_bars() -> list[dict[str, Any]]:
    """Candles from the OI profile's ``FuturesOHLCV`` and the sample builder."""
    from flinttrade_screener.analysis_routes import _make_sample_candles  # noqa: PLC0415
    from flinttrade_screener.oi_profile import FuturesOHLCV, _parse_futures_candles  # noqa: PLC0415

    sample = _make_sample_candles(spot=24_000.0, n=6, base_ts=OPEN, candle_seconds=STEP)
    futures = [dataclasses.asdict(candle) for candle in _parse_futures_candles(sample)]
    futures.append(
        dataclasses.asdict(
            FuturesOHLCV(
                timestamp=OPEN + 6 * STEP,
                open=24_101.5,
                high=24_120.0,
                low=24_090.25,
                close=24_110.75,
                volume=12_345.0,
                oi=9_876_500,
            )
        )
    )
    return [
        {"name": "futures_ohlcv", "contract": "bars", "payload": futures},
        {"name": "sample_candles", "contract": "indicator_bars", "payload": sample},
        {"name": "made_up_bars", "contract": "indicator_bars", "payload": _made_up_bars(8)},
    ]


INDICATORS = [
    "ema_5",
    "sma_3",
    "rsi_5",
    "macd",
    "bollinger_bands_5",
    "supertrend",
    "stoch_rsi_5",
    "squeeze_momentum",
    "vortex_5",
    "fisher_transform_5",
    "kst",
    "chandelier_exit_5",
    "moving_average_envelopes_5",
    "awesome_oscillator",
    "not_an_indicator",
]


def record_indicators() -> list[dict[str, Any]]:
    """Requests and answers of ``POST /api/v1/indicators/compute``."""
    from flinttrade_core.indicators_routes import indicators_bp  # noqa: PLC0415

    client = _flask_client(indicators_bp)
    cases = []
    for name, count, indicators in [
        ("every_shape", 60, INDICATORS),
        ("short_history", 4, ["ema_5", "macd", "squeeze_momentum"]),
    ]:
        request = {"bars": _made_up_bars(count), "indicators": indicators}
        response = client.post("/api/v1/indicators/compute", json=request)
        assert response.status_code == 200, response.get_json()
        cases.append({"name": name, "request": request, "response": response.get_json()["data"]})
    return cases


def record_oi() -> list[dict[str, Any]]:
    """Answers of ``POST /api/v1/oiprofile`` on its sample chain.

    With no live chain the route answers from its own sample snapshot, which
    is deterministic. Two hand-built rows cover the live-chain branch the
    sample cannot reach: no previous snapshot (no change fields) and no call
    OI (``pcr`` is ``null``).
    """
    from flinttrade_screener.analysis_routes import analysis_bp  # noqa: PLC0415

    client = _flask_client(analysis_bp)
    cases = []
    for name, body in [
        ("sample_chain", {"symbol": "NIFTY", "exchange": "NFO", "expiry_date": "2026-03-26"}),
        ("sample_window", {"symbol": "NIFTY", "exchange": "NFO", "expiry_date": "2026-03-26", "strike_count": 4}),
    ]:
        response = client.post("/api/v1/oiprofile", json=body)
        assert response.status_code == 200, response.get_json()
        cases.append({"name": name, "source": "route", "payload": response.get_json()["data"]})
    strikes = [
        {"strike": 23_900.0, "ce_oi": 0, "pe_oi": 61_500},
        {"strike": 24_000.0, "ce_oi": 0, "pe_oi": 48_250},
    ]
    cases.append(
        {
            "name": "live_without_change_or_calls",
            "source": "hand-built, live-chain branch of the route",
            "payload": {
                "underlying": "NIFTY",
                "expiry": "2026-12-29",
                "spot_price": 24_012.35,
                "atm_strike": 24_000.0,
                "max_pain_strike": 23_900.0,
                "strikes": strikes,
                "total_ce_oi": 0,
                "total_pe_oi": 109_750,
                "pcr": None,
            },
        }
    )
    return cases


def record_preferences() -> list[dict[str, Any]]:
    """Answers of ``/api/v1/chart`` over a scratch DuckDB file."""
    from flinttrade_core import chart_prefs_routes  # noqa: PLC0415
    from flinttrade_core.chart_prefs import ChartPreferences  # noqa: PLC0415

    cases = []
    with tempfile.TemporaryDirectory() as scratch:
        prefs = ChartPreferences(db_path=str(Path(scratch) / "prefs.duckdb"))
        try:
            chart_prefs_routes.init_chart_prefs_routes(prefs)
            client = _flask_client(chart_prefs_routes.chart_prefs_bp)
            headers = {"X-User-Id": "desk-1"}
            empty = client.get("/api/v1/chart", headers=headers)
            cases.append({"name": "empty", "payload": empty.get_json()["data"]})
            saved = client.post(
                "/api/v1/chart",
                headers=headers,
                json={
                    "theme": {"background": "#0a0a0f", "upColor": "#22c55e", "density": "pro"},
                    "indicator_sets": {
                        "scalping": [{"name": "EMA", "params": {"period": 9}}, {"name": "VWAP"}],
                    },
                    "layouts": {"intraday": {"panels": [{"widget": "chart", "channel": "fdc3.channel.blue"}]}},
                    "layout": {"panels": [{"widget": "chart"}]},
                },
            )
            cases.append({"name": "saved", "payload": saved.get_json()["data"]})
        finally:
            prefs.close()
            chart_prefs_routes.init_chart_prefs_routes(None)  # type: ignore[arg-type]
    return cases


# ---------------------------------------------------------------------------
# TypeScript payloads
# ---------------------------------------------------------------------------


def _point(i: int, price: float) -> dict[str, Any]:
    return {"time": OPEN + i * STEP, "price": price}


STYLE = {"color": "#3b82f6", "lineWidth": 2, "lineStyle": "dashed"}

EVERY_KIND = [
    {"kind": "hline", "id": "h1", "price": 24_050.5},
    {"kind": "vline", "id": "v1", "time": OPEN + 12 * STEP, "hidden": True},
    {"kind": "trendline", "id": "t1", "p1": _point(0, 24_000.0), "p2": _point(9, 24_080.25), "style": STYLE},
    {"kind": "ray", "id": "r1", "p1": _point(1, 24_010.0), "p2": _point(4, 24_030.0)},
    {"kind": "extended_line", "id": "e1", "p1": _point(2, 23_990.0), "p2": _point(5, 24_005.75)},
    {
        "kind": "parallel_channel",
        "id": "c1",
        "p1": _point(0, 24_000.0),
        "p2": _point(10, 24_100.0),
        "p3": _point(0, 23_950.0),
    },
    {"kind": "fib", "id": "f1", "p1": _point(3, 23_900.0), "p2": _point(8, 24_150.0), "locked": True},
    {
        "kind": "fib_extension",
        "id": "f2",
        "p1": _point(0, 23_900.0),
        "p2": _point(4, 24_100.0),
        "p3": _point(6, 24_000.0),
    },
    {
        "kind": "long_position",
        "id": "l1",
        "p1": _point(5, 24_000.0),
        "p2": _point(5, 24_120.0),
        "p3": _point(5, 23_940.0),
    },
    {
        "kind": "short_position",
        "id": "s1",
        "p1": _point(6, 24_000.0),
        "p2": _point(6, 23_880.0),
        "p3": _point(6, 24_060.0),
    },
    {"kind": "rect", "id": "x1", "p1": _point(2, 24_010.0), "p2": _point(7, 23_970.0)},
    {"kind": "circle", "id": "o1", "p1": _point(4, 24_000.0), "p2": _point(6, 24_020.0)},
    {"kind": "brush", "id": "b1", "points": [_point(0, 24_000.0), _point(1, 24_003.5), _point(2, 23_998.25)]},
    {
        "kind": "elliott_impulse",
        "id": "w1",
        "points": [_point(i, p) for i, p in enumerate([23_900.0, 24_000.0, 23_950.0, 24_150.0, 24_080.0, 24_200.0])],
    },
    {
        "kind": "elliott_correction",
        "id": "w2",
        "points": [_point(i, p) for i, p in enumerate([24_200.0, 24_100.0, 24_160.0, 24_050.0])],
    },
    {"kind": "measure", "id": "m1", "p1": _point(0, 24_000.0), "p2": _point(12, 24_075.5)},
    {"kind": "text", "id": "n1", "point": _point(3, 24_040.0), "label": "Results day"},
    {"kind": "callout", "id": "n2", "point": _point(4, 24_060.0), "label": "Gap fill?", "style": STYLE},
    {"kind": "price_label", "id": "p1", "point": _point(5, 24_025.25)},
]

# Stored text the terminal could find, and what each row is about.
NORMALISE_CASES: list[dict[str, Any]] = [
    {"name": "envelope_every_kind", "stored": {"version": 1, "drawings": EVERY_KIND}},
    {"name": "legacy_bare_array", "stored": EVERY_KIND[:3]},
    {
        "name": "partial_style_filled_from_defaults",
        "stored": [
            {"kind": "hline", "id": "a", "price": 1.5, "style": {"color": "#ABCDEF"}},
            {"kind": "rect", "id": "b", "p1": _point(0, 1.0), "p2": _point(1, 2.0), "style": {"lineWidth": 4}},
            {"kind": "ray", "id": "c", "p1": _point(0, 1.0), "p2": _point(1, 2.0), "style": {"color": "red"}},
        ],
    },
    {
        "name": "false_flags_dropped",
        "stored": [{"kind": "hline", "id": "a", "price": 2, "hidden": False, "locked": False}],
    },
    {
        "name": "unreadable_drawings_dropped",
        "stored": [
            {"kind": "pitchfork", "id": "a", "p1": _point(0, 1.0)},
            {"kind": "hline", "id": "  ", "price": 2},
            {"kind": "trendline", "id": "b", "p1": _point(0, 1.0)},
            {"kind": "brush", "id": "c", "points": [_point(0, 1.0)]},
            {"kind": "elliott_correction", "id": "d", "points": [_point(0, 1.0), _point(1, 2.0)]},
            {"kind": "text", "id": "e", "point": _point(0, 1.0)},
            "not a drawing",
            {"kind": "hline", "id": "kept", "price": 3},
        ],
    },
    {"name": "not_json", "stored": "{broken"},
    {"name": "not_a_drawings_payload", "stored": {"drawings": "none"}},
    {
        "name": "business_day_and_text_times",
        "stored": [
            {"kind": "vline", "id": "a", "time": "2026-12-07"},
            {
                "kind": "trendline",
                "id": "b",
                "p1": {"time": {"year": 2026, "month": 12, "day": 7}, "price": 1},
                "p2": _point(1, 2.0),
            },
            {"kind": "hline", "id": "c", "price": 4},
        ],
        "differs": "chart::drawing (times)",
        "rust": {"version": 1, "drawings": [{"kind": "hline", "id": "c", "price": 4}]},
    },
    {
        "name": "unknown_version",
        "stored": {"version": 2, "drawings": [{"kind": "hline", "id": "a", "price": 4}]},
        "differs": "chart::drawing (version)",
        "rust": {"version": 1, "drawings": []},
    },
]

VIEW_STATES: list[dict[str, Any]] = [
    {
        "name": "moved",
        "stored": {
            "symbol": "NIFTY",
            "exchange": "NSE_INDEX",
            "interval": "5m",
            "visibleLogicalRange": {"from": 120.5, "to": 240.0},
            "updatedAt": 1_765_079_400_000,
        },
    },
    {"name": "fresh", "stored": {"symbol": "RELIANCE", "exchange": "NSE", "interval": "D", "updatedAt": 0}},
    {
        "name": "backward_range",
        "stored": {
            "symbol": "BANKNIFTY",
            "exchange": "NFO",
            "interval": "1m",
            "visibleLogicalRange": {"from": 50, "to": 10},
            "updatedAt": 1_765_079_400_000,
        },
        "differs": "chart::layout (range)",
        "rust": "range_order",
    },
]

OI_BARS = [
    {"latestTime": OPEN, "totalCeOi": 1_250_000, "totalPeOi": 980_000},
    {"latestTime": OPEN, "totalCeOi": 640_000, "totalPeOi": 1_150_000},
    {"latestTime": OPEN, "totalCeOi": 500_000, "totalPeOi": 500_000},
    {"latestTime": OPEN, "totalCeOi": 0, "totalPeOi": 0},
]

FROM_CONTEXTS: list[Any] = [
    {"type": "fdc3.instrument", "id": {"ticker": " NIFTY "}, "exchange": "NSE_INDEX"},
    {"type": "fdc3.instrument", "id": {"ticker": "RELIANCE"}, "market": {"MIC": "XNSE"}},
    {"type": "fdc3.instrument", "id": {"ticker": "RELIANCE"}, "exchange": " NSE"},
    {"type": "fdc3.instrument", "id": {"ticker": ""}, "exchange": "NSE"},
    {"type": "fdc3.contact", "id": {"email": "someone@example.invalid"}},
]


def _run_ts(request: dict[str, Any]) -> dict[str, Any]:
    node = shutil.which("node")
    if node is None:
        sys.exit("chart.py needs Node 22.18 or newer on PATH to run the terminal's TypeScript")
    done = subprocess.run(  # noqa: S603 - fixed helper in this repository
        [node, str(TS_HELPER)],
        input=json.dumps(request),
        capture_output=True,
        text=True,
        check=True,
        cwd=ROOT,
    )
    return json.loads(done.stdout)


def _exchange_codes() -> list[str]:
    from flinttrade_core.models import Exchange  # noqa: PLC0415

    return [member.value for member in Exchange]


def record_typescript() -> dict[str, list[dict[str, Any]]]:
    """Every TypeScript-written payload, in one Node run."""
    stored = [
        json.dumps(case["stored"]) if not isinstance(case["stored"], str) else case["stored"]
        for case in NORMALISE_CASES
    ]
    instruments = [
        {"symbol": "NIFTY" if code.endswith("INDEX") else "RELIANCE", "exchange": code} for code in _exchange_codes()
    ]
    answer = _run_ts(
        {
            "drawings": stored,
            "view_states": [json.dumps(case["stored"]) for case in VIEW_STATES],
            "oi_bars": OI_BARS,
            "instrument_contexts": instruments,
            "instruments_from_contexts": FROM_CONTEXTS,
        }
    )
    assert answer["constants"]["drawings_version"] == 1

    drawings = []
    for case, text, expect in zip(NORMALISE_CASES, stored, answer["drawings"], strict=True):
        row = {"name": case["name"], "stored": text, "terminal": expect}
        if "differs" in case:
            row["differs"] = case["differs"]
            row["rust"] = case["rust"]
        drawings.append(row)

    views = []
    for case, expect in zip(VIEW_STATES, answer["view_states"], strict=True):
        row = {"name": case["name"], "stored": case["stored"], "terminal": expect}
        if "differs" in case:
            row["differs"] = case["differs"]
            row["rust"] = case["rust"]
        views.append(row)

    return {
        "drawings": drawings,
        "default_styles": [
            {"kind": kind, "style": style} for kind, style in answer["constants"]["default_styles"].items()
        ],
        "view_states": views,
        "oi_bars": [
            {"input": given, "terminal": expect} for given, expect in zip(OI_BARS, answer["oi_bars"], strict=True)
        ],
        "instrument_contexts": [
            {"instrument": given, "context": expect}
            for given, expect in zip(instruments, answer["instrument_contexts"], strict=True)
        ],
        "instruments_from_contexts": [
            {"context": given, "instrument": expect}
            for given, expect in zip(FROM_CONTEXTS, answer["instruments_from_contexts"], strict=True)
        ],
    }


def record_link_codes() -> dict[str, Any]:
    """The link channels and intents, as the terminal's source declares them."""
    channels_ts = (FDC3 / "channels.ts").read_text(encoding="utf-8")
    intents_ts = (FDC3 / "intents.ts").read_text(encoding="utf-8")
    channels = [
        {"id": channel_id, "colour": colour}
        for channel_id, colour in re.findall(r'\{ id: "(fdc3\.channel\.\w+)", colour: "(#[0-9a-f]{6})"', channels_ts)
    ]
    default = re.search(r'DEFAULT_CHANNEL_ID: UserChannelId = "([^"]+)"', channels_ts)
    union = re.search(r"export type FlintIntent = ([^;]+);", intents_ts)
    assert channels and default and union
    intents = re.findall(r'"(\w+)"', union.group(1))
    targets = {
        intent: match.group(2)
        for match in re.finditer(r'((?:case "\w+":\s*)+)return \{\s*widgetId: "(\w+)"', intents_ts)
        for intent in re.findall(r'case "(\w+)":', match.group(1))
    }
    return {
        "channels": channels,
        "default_channel": default.group(1),
        "intents": [{"intent": intent, "target": targets[intent]} for intent in intents],
    }


def record_positions() -> list[dict[str, Any]]:
    """``fdc3.position`` contexts. The terminal sends none yet, so these follow
    the FDC3 2.2 standard with FlintTrade's instrument context inside."""
    return [
        {
            "type": "fdc3.position",
            "instrument": {
                "type": "fdc3.instrument",
                "name": "NIFTY",
                "id": {"ticker": "NIFTY"},
                "market": {"MIC": "XNSE", "COUNTRY_ISOALPHA2": "IN"},
                "exchange": "NFO",
            },
            "holding": -75,
        },
        {
            "type": "fdc3.position",
            "instrument": {"type": "fdc3.instrument", "id": {"ticker": "GOLDM"}, "exchange": "MCX"},
            "holding": 10,
            "name": "Gold mini",
            "id": {"positionId": "pos-1"},
        },
    ]


def _write(name: str, payload: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / f"{name}.json").write_text(json.dumps(payload, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")


def main() -> None:
    _write("bars", record_bars())
    _write("indicators", record_indicators())
    _write("oi", record_oi())
    _write("preferences", record_preferences())
    ts = record_typescript()
    _write("drawings", ts["drawings"])
    _write("default_styles", ts["default_styles"])
    _write("view_states", ts["view_states"])
    _write("oi_bars", ts["oi_bars"])
    link = record_link_codes()
    link["instrument_contexts"] = ts["instrument_contexts"]
    link["instruments_from_contexts"] = ts["instruments_from_contexts"]
    link["positions"] = record_positions()
    _write("link", link)
    print(f"wrote {len(list(OUT.glob('*.json')))} files to {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
