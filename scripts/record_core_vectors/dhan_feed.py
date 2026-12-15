"""Record golden vectors for Dhan's binary market feed.

``flinttrade_core::brokers::dhan_feed`` decodes the packets that the Python
adapter decoded with ``struct`` in ``dhan_mapping.decode_dhan_tick`` and
``iter_dhan_depth_messages``. This script builds packets with made-up values,
runs them through those Python functions and writes
``crates/core/tests/vectors/feed/dhan.json``: each case holds the packet as
hex, what Python answered and what the Rust port answers (``expected``).

They differ only where a case names a row of the Known-failures register in
``docs/RUST.md``: a price that is not a finite number, or that is too large
or too precise for a decimal, makes the Rust decoder drop the packet, where
Python passed ``nan`` or ``inf`` on.

The Python decoder now calls the Rust core, so run this only from a commit
before that change. The vectors are kept as recorded.
"""

from __future__ import annotations

import json
import math
import random
import struct
import sys
from decimal import Decimal
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "feed" / "dhan.json"
REGISTER = "dhan-feed-non-finite"

sys.path.insert(0, str(ROOT / "packages" / "integrations" / "gateway" / "src"))

from flinttrade_gateway.brokers.dhan_mapping import (  # noqa: E402
    decode_dhan_tick,
    iter_dhan_depth_messages,
)

TICKER = struct.Struct("<BHBIfI")
QUOTE = struct.Struct("<BHBIfHIfIIIffff")
FULL = struct.Struct("<BHBIfHIfIIIIIIffff")
LEVEL = struct.Struct("<IIHHff")
DEPTH_HEADER = struct.Struct("<hBBiI")
DEPTH_ROW = struct.Struct("<dII")


def _clean(value: Any) -> tuple[Any, bool]:
    """JSON-safe copy of a Python answer, and whether it held a non-finite float."""
    if isinstance(value, float) and not math.isfinite(value):
        return str(value), True
    if isinstance(value, dict):
        out, bad = {}, False
        for key, item in value.items():
            out[key], flag = _clean(item)
            bad |= flag
        return out, bad
    if isinstance(value, list):
        out_list, bad = [], False
        for item in value:
            cleaned, flag = _clean(item)
            out_list.append(cleaned)
            bad |= flag
        return out_list, bad
    return value, False


def _decimal_safe(value: Any) -> bool:
    """Whether every float in a Python answer fits a 28-digit decimal."""
    if isinstance(value, float):
        if not math.isfinite(value):
            return False
        exact = Decimal(repr(value))
        return abs(exact) < Decimal("7.9e28") and -exact.as_tuple().exponent <= 28
    if isinstance(value, dict):
        return all(_decimal_safe(item) for item in value.values())
    if isinstance(value, list):
        return all(_decimal_safe(item) for item in value)
    return True


def _tick_case(note: str, packet: bytes) -> dict[str, Any]:
    answer = decode_dhan_tick(packet)
    python, bad = _clean(answer)
    case: dict[str, Any] = {"kind": "tick", "note": note, "packet": packet.hex(), "python": python}
    if answer is not None and (bad or not _decimal_safe(answer)):
        case["expected"] = None
        case["register"] = REGISTER
    else:
        case["expected"] = python
    return case


def _depth_case(note: str, frame: bytes) -> dict[str, Any]:
    answer = iter_dhan_depth_messages(frame)
    python, _ = _clean(answer)
    expected = [message for message in answer if _decimal_safe(message)]
    case: dict[str, Any] = {"kind": "depth", "note": note, "packet": frame.hex(), "python": python}
    case["expected"] = _clean(expected)[0]
    if len(expected) != len(answer):
        case["register"] = REGISTER
    return case


def _ticker(code: int, seg: int, sid: int, ltp: float) -> bytes:
    return TICKER.pack(code, TICKER.size, seg, sid, ltp, 1_765_079_100)


def _quote(code: int, seg: int, sid: int, prices: tuple[float, ...], volume: int) -> bytes:
    ltp, open_, close, high, low = prices
    return QUOTE.pack(
        code, QUOTE.size, seg, sid, ltp, 75, 1_765_079_100, ltp, volume, 1200, 1500, open_, close, high, low
    )


def _full(seg: int, sid: int, prices: tuple[float, ...], volume: int, oi: int, levels: list[tuple]) -> bytes:
    ltp, open_, close, high, low = prices
    head = FULL.pack(
        8,
        162,
        seg,
        sid,
        ltp,
        75,
        1_765_079_100,
        ltp,
        volume,
        1200,
        1500,
        oi,
        oi + 10,
        max(oi - 10, 0),
        open_,
        close,
        high,
        low,
    )
    return head + b"".join(LEVEL.pack(*level) for level in levels)


def _depth(
    code: int,
    seg: int,
    sid: int,
    rows: list[tuple[float, int, int]],
    declared: int | None = None,
    length: int | None = None,
) -> bytes:
    body = b"".join(DEPTH_ROW.pack(*row) for row in rows)
    size = DEPTH_HEADER.size + len(body) if length is None else length
    count = len(rows) if declared is None else declared
    return DEPTH_HEADER.pack(size, code, seg, sid, count) + body


def _levels(base: float) -> list[tuple]:
    return [(100 * (i + 1), 90 * (i + 1), i + 1, i + 2, base - 0.05 * i, base + 0.05 * (i + 1)) for i in range(5)]


def cases() -> list[dict[str, Any]]:
    rng = random.Random(20261214)
    out: list[dict[str, Any]] = []
    prices = (24950.05, 24900.0, 24875.4, 25010.95, 24880.1)

    for seg in (0, 1, 2, 3, 4, 5, 6, 7, 8, 99):
        out.append(_tick_case(f"ticker on segment {seg}", _ticker(2, seg, 13, 24950.05)))
    for code in (15, 2):
        out.append(_tick_case(f"ticker code {code}", _ticker(code, 2, 52_175, 312.45)))
    for code in (17, 4):
        out.append(_tick_case(f"quote code {code}", _quote(code, 2, 52_175, prices, 1_250_000)))
    out.append(_tick_case("full", _full(2, 52_175, prices, 4_250_000, 9_875_000, _levels(312.45))))
    out.append(_tick_case("full on MCX", _full(5, 4_294_967_295, prices, 0, 0, _levels(71_250.5))))
    out.append(
        _tick_case(
            "code 21 is not decoded",
            _full(2, 1, prices, 1, 1, _levels(1.0))[:1].replace(b"\x08", b"\x15")
            + _full(2, 1, prices, 1, 1, _levels(1.0))[1:],
        )
    )
    out.append(_tick_case("unknown code", _ticker(99, 2, 1, 1.0)))
    out.append(_tick_case("empty packet", b""))
    out.append(_tick_case("15 bytes", _ticker(2, 2, 1, 1.0)[:15]))
    out.append(_tick_case("quote cut at 49 bytes", _quote(4, 2, 1, prices, 1)[:49]))
    out.append(_tick_case("quote with extra bytes", _quote(4, 2, 1, prices, 1) + b"\x00" * 8))
    out.append(_tick_case("full cut at 161 bytes", _full(2, 1, prices, 1, 1, _levels(1.0))[:161]))
    out.append(_tick_case("quote code with ticker length", _ticker(4, 2, 1, 1.0)))

    for ltp in (0.0, -0.0, 0.05, 0.125, 0.375, 0.625, 2.675, 1.005, 99.995, -12.5, 1e-7, 16_777_216.0, 3.4e38, -3.4e38):
        out.append(_tick_case(f"ticker ltp {ltp!r}", _ticker(2, 1, 1, ltp)))
    for special in (math.inf, -math.inf, math.nan):
        out.append(_tick_case(f"ticker ltp {special!r}", _ticker(2, 1, 1, special)))
        out.append(_tick_case(f"quote high {special!r}", _quote(4, 1, 1, (1.0, 1.0, 1.0, special, 1.0), 1)))
        out.append(
            _tick_case(
                f"full depth price {special!r}",
                _full(1, 1, prices, 1, 1, [(1, 1, 1, 1, special, 2.0)] + _levels(1.0)[1:]),
            )
        )
    for i in range(120):
        ltp = struct.unpack("<f", struct.pack("<f", rng.uniform(0.05, 60_000)))[0]
        out.append(_tick_case(f"random ticker {i}", _ticker(2, rng.randrange(9), rng.randrange(1 << 32), ltp)))
    for i in range(30):
        quote_prices = tuple(rng.uniform(1, 50_000) for _ in range(5))
        out.append(
            _tick_case(
                f"random quote {i}",
                _quote(4, rng.randrange(9), rng.randrange(1 << 32), quote_prices, rng.randrange(1 << 32)),
            )
        )
    for i in range(20):
        levels = [
            (
                rng.randrange(1 << 32),
                rng.randrange(1 << 32),
                rng.randrange(1 << 16),
                rng.randrange(1 << 16),
                rng.uniform(1, 9_000),
                rng.uniform(1, 9_000),
            )
            for _ in range(5)
        ]
        out.append(
            _tick_case(
                f"random full {i}",
                _full(
                    rng.randrange(9),
                    rng.randrange(1 << 32),
                    tuple(rng.uniform(1, 9_000) for _ in range(5)),
                    rng.randrange(1 << 32),
                    rng.randrange(1 << 32),
                    levels,
                ),
            )
        )

    bids = [(24950.05 - 0.05 * i, 75 * (i + 1), i + 1) for i in range(20)]
    asks = [(24950.1 + 0.05 * i, 50 * (i + 1), i + 2) for i in range(20)]
    out.append(_depth_case("20-level bid", _depth(41, 2, 52_175, bids)))
    out.append(_depth_case("20-level ask", _depth(51, 2, 52_175, asks)))
    out.append(_depth_case("bid and ask in one frame", _depth(41, 2, 52_175, bids) + _depth(51, 2, 52_175, asks)))
    out.append(
        _depth_case(
            "unknown code between two",
            _depth(41, 1, 7, bids[:3]) + _depth(60, 1, 7, bids[:3]) + _depth(51, 1, 7, asks[:3]),
        )
    )
    out.append(_depth_case("negative security id", _depth(41, 8, -5, bids[:2])))
    out.append(_depth_case("unknown segment", _depth(51, 6, 9, asks[:2])))
    out.append(_depth_case("row count differs from rows", _depth(41, 2, 9, bids[:4], declared=200)))
    out.append(_depth_case("200 levels", _depth(41, 2, 9, [(100.0 + 0.05 * i, i, i) for i in range(200)])))
    out.append(_depth_case("more than 200 rows", _depth(51, 2, 9, [(100.0 + 0.05 * i, i, i) for i in range(205)])))
    out.append(_depth_case("length zero", _depth(41, 2, 9, bids[:2], length=0)))
    out.append(_depth_case("negative length", _depth(41, 2, 9, bids[:2], length=-16)))
    out.append(_depth_case("length past the end", _depth(41, 2, 9, bids[:2], length=200)))
    out.append(_depth_case("length shorter than the header", _depth(41, 2, 9, [], length=5) + b"\x00" * 20))
    out.append(_depth_case("partial row", _depth(41, 2, 9, bids[:2], length=12 + 16 + 10)[: 12 + 16 + 10]))
    out.append(_depth_case("trailing bytes", _depth(41, 2, 9, bids[:2]) + b"\x01\x02\x03"))
    out.append(_depth_case("empty frame", b""))
    for special in (math.inf, -math.inf, math.nan, 1e300, 1e-300):
        out.append(
            _depth_case(f"row price {special!r}", _depth(41, 2, 9, [(special, 1, 1)]) + _depth(51, 2, 9, asks[:1]))
        )
    for i in range(20):
        rows = [
            (round(rng.uniform(0.05, 60_000), rng.choice((2, 4, 6))), rng.randrange(1 << 32), rng.randrange(1 << 32))
            for _ in range(rng.randrange(1, 30))
        ]
        out.append(
            _depth_case(
                f"random depth {i}",
                _depth(rng.choice((41, 51)), rng.randrange(9), rng.randrange(-(1 << 31), 1 << 31), rows),
            )
        )
    return out


def main() -> None:
    data = {"broker": "dhan", "feed": "market and depth", "cases": cases()}
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(data, indent=1) + "\n", encoding="utf-8")
    print(f"wrote {len(data['cases'])} cases to {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
