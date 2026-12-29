"""Practice fills as journal rows.

The Practice account keeps every fill it made, never an order that was only
accepted, so its trade table is the record. The journal reads it here rather
than keeping a second copy: a fill made while nothing copied it is there too.

The table has no P&L for each fill. It is worked out by running the fills
again, oldest first, with the average cost the account itself uses, and only
stated for a contract whose fills add up to the position the account holds.
A contract that was, say, part of an imported position gets no P&L rather than
a wrong one.
"""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from datetime import UTC, datetime, timedelta, timezone
from typing import Any

_IST = timezone(timedelta(hours=5, minutes=30))

_Contract = tuple[str, str, str]


def journal_rows(
    fills: Iterable[Mapping[str, Any]],
    held: Mapping[_Contract, int],
) -> list[dict[str, Any]]:
    """Return one journal row for each fill, oldest first.

    Args:
        fills: The account's fills oldest first, with ``traded_at`` in Unix seconds.
        held: The account's net quantity by ``(symbol, exchange, product)``.

    Returns:
        Rows shaped as the trade store's, with ``ts`` in UTC and ``mode`` set
        to ``practice``. A closing fill also has its entry, exit and gross P&L.
    """
    rows: list[dict[str, Any]] = []
    books: dict[_Contract, tuple[int, float]] = {}
    for fill in fills:
        contract = (fill["symbol"], fill["exchange"], fill["product"])
        net, average = books.get(contract, (0, 0.0))
        quantity, price = int(fill["quantity"]), float(fill["price"])
        signed = quantity if fill["action"] == "BUY" else -quantity
        entry = exit_price = pnl = None
        if net * signed < 0:
            closing = min(quantity, abs(net))
            entry, exit_price = average, price
            pnl = closing * (price - average) * (1 if net > 0 else -1)
        after = net + signed
        if net * signed >= 0:
            average = (abs(net) * average + quantity * price) / abs(after) if after else price
        elif net * after < 0:
            average = price
        books[contract] = (after, average)
        rows.append(
            {
                "ts": datetime.fromtimestamp(float(fill["traded_at"]), tz=UTC).replace(tzinfo=None),
                "orderid": fill["order_id"],
                "symbol": fill["symbol"],
                "exchange": fill["exchange"],
                "action": fill["action"],
                "quantity": quantity,
                "price": price,
                "product": fill["product"],
                "strategy": fill["strategy"] or "manual",
                "entry_price": entry,
                "exit_price": exit_price,
                "pnl": pnl,
                "slippage": None,
                "fees": float(fill["charges"] or 0.0),
                "mode": "practice",
            }
        )
    for row in rows:
        contract = (row["symbol"], row["exchange"], row["product"])
        if books[contract][0] != held.get(contract, 0):
            row.update(entry_price=None, exit_price=None, pnl=None)
    return rows


def in_ist_days(
    rows: Iterable[dict[str, Any]],
    start_date: str,
    end_date: str,
    strategy: str = "",
) -> list[dict[str, Any]]:
    """Keep the rows of the IST days from ``start_date`` to ``end_date``, both included."""
    return [
        row
        for row in rows
        if start_date <= row["ts"].replace(tzinfo=UTC).astimezone(_IST).date().isoformat() <= end_date
        and (not strategy or row["strategy"] == strategy)
    ]
