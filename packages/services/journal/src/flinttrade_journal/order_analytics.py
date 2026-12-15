"""Order Execution Analytics — quality metrics for historical order data.

Analyses fill rates, slippage, execution speed, rejection patterns, and
per-hour / per-symbol breakdowns from a list of order records sourced
from the tradebook or trade journal.

Example::

    from flinttrade_journal.order_analytics import OrderAnalytics

    analytics = OrderAnalytics(orders)
    summary = analytics.summary()
    print(f"Fill rate: {summary.fill_rate_pct:.1f}%")
    print(f"Avg slippage: {summary.avg_slippage_bps:.2f} bps")
"""

from __future__ import annotations

import logging
from typing import Any

import flinttrade_native as native
from flask import Blueprint, jsonify, request
from flinttrade_native import tagged
from pydantic import BaseModel, Field

logger = logging.getLogger("flinttrade.journal.order_analytics")

# The exception the analytics raised, by the Rust core's code for it.
_RAISES: dict[str, type[Exception]] = {
    "type_error": TypeError,
    "value_error": ValueError,
    "attribute_error": AttributeError,
    "overflow_error": OverflowError,
    "os_error": OSError,
    "object_text": TypeError,
}

# ---------------------------------------------------------------------------
# Pydantic models
# ---------------------------------------------------------------------------


class OrderExecutionSummary(BaseModel):
    """Full execution quality summary report.

    Attributes:
        total_orders: Total number of orders analysed.
        filled: Number of fully filled orders.
        rejected: Number of rejected orders.
        cancelled: Number of cancelled orders (by user).
        fill_rate_pct: Percentage of orders that received a complete fill.
        avg_slippage_bps: Average slippage in basis points (actual fill vs
            intended price). Positive = filled worse than intended.
        median_execution_ms: Median order-placement-to-fill time in milliseconds.
        p95_execution_ms: 95th-percentile execution time in milliseconds.
        best_hour: Hour of day (0-23 IST) with the highest fill rate.
        worst_hour: Hour of day (0-23 IST) with the lowest fill rate.
        top_rejection_reasons: Up to 5 most common rejection reasons with counts.
    """

    total_orders: int
    filled: int
    rejected: int
    cancelled: int
    fill_rate_pct: float = Field(ge=0.0, le=100.0)
    avg_slippage_bps: float
    median_execution_ms: float = Field(ge=0.0)
    p95_execution_ms: float = Field(ge=0.0)
    best_hour: int = Field(ge=0, le=23)
    worst_hour: int = Field(ge=0, le=23)
    top_rejection_reasons: list[tuple[str, int]]


# ---------------------------------------------------------------------------
# Analytics engine (the figures are worked out in the Rust core)
# ---------------------------------------------------------------------------


class OrderAnalytics:
    """Compute execution quality metrics from historical order records.

    Each order dict may contain the following keys (all optional unless stated):

    - ``status`` (str): Order status — "complete"/"filled"/"rejected"/"cancelled".
    - ``price`` (float): Intended order price (limit price or market reference).
    - ``average_price`` (float): Actual fill price.
    - ``quantity`` (int/float): Ordered quantity.
    - ``filled_quantity`` (int/float): Actual filled quantity.
    - ``order_timestamp`` (str | float): ISO-8601 string or Unix epoch (seconds).
    - ``fill_timestamp``  (str | float): ISO-8601 string or Unix epoch (seconds).
    - ``symbol`` (str): Instrument symbol.
    - ``rejection_reason`` (str): Reason text when status is "rejected".
    - ``exchange_order_id`` (str): Exchange-assigned order identifier.

    Args:
        orders: List of order record dicts.

    Example::

        analytics = OrderAnalytics(orders)
        print(analytics.fill_rate())
        print(analytics.average_slippage())
    """

    def __init__(self, orders: list[dict[str, Any]]) -> None:
        self._orders = orders

    def _answer(self, name: str) -> Any:
        """One analytics answer from the Rust core, raising what it raised."""
        text, objects = tagged.encode(self._orders)
        answer = tagged.decode(native.journal_order_analytics(text), objects)[name]
        if "error" in answer:
            raise _RAISES.get(answer["error"], ValueError)(answer["error"])
        return answer["ok"]

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    def fill_rate(self) -> float:
        """Compute the percentage of orders that received a complete fill.

        Returns:
            Fill rate as a percentage (0.0–100.0). Returns 0.0 for an empty
            order list.
        """
        return self._answer("fill_rate")

    def average_slippage(self) -> float:
        """Compute average slippage in basis points across all filled orders.

        Slippage is only measured for orders that have both an intended price
        (``price``) and an actual fill price (``average_price``).

        Returns:
            Average slippage in basis points. Positive means fills were
            worse than the intended price. Returns 0.0 when no slippage
            data is available.
        """
        return self._answer("average_slippage")

    def execution_speed(self) -> dict[str, float]:
        """Compute execution latency percentile statistics.

        Only filled orders with both ``order_timestamp`` and ``fill_timestamp``
        are included.

        Returns:
            Dict with keys ``average_ms``, ``p50_ms``, ``p95_ms``, ``p99_ms``,
            all in milliseconds. All values are 0.0 when no timing data is
            available.
        """
        speed = self._answer("execution_speed")
        return {key: speed[key] for key in ("average_ms", "p50_ms", "p95_ms", "p99_ms")}

    def rejection_analysis(self) -> dict[str, int]:
        """Count rejected orders grouped by rejection reason.

        Returns:
            Dict mapping rejection reason string to count, sorted descending
            by count. Returns an empty dict when no rejections are present.
        """
        return dict(self._answer("rejection_analysis"))

    def by_hour(self) -> dict[int, dict[str, float]]:
        """Compute fill rate and average slippage broken down by hour of day.

        Uses the IST (UTC+5:30) hour from ``order_timestamp`` or ``fill_timestamp``.

        Returns:
            Dict mapping hour (0-23) to a sub-dict with keys:
            ``fill_rate_pct``, ``avg_slippage_bps``, ``order_count``.
            Only hours that appear in the data are included.
        """
        keys = ("fill_rate_pct", "avg_slippage_bps", "order_count")
        return {hour: {key: stats[key] for key in keys} for hour, stats in self._answer("by_hour")}

    def by_symbol(self) -> dict[str, dict[str, float]]:
        """Compute fill rate, slippage, and volume broken down by symbol.

        Returns:
            Dict mapping symbol string to a sub-dict with keys:
            ``fill_rate_pct``, ``avg_slippage_bps``, ``total_volume``,
            ``order_count``.
        """
        keys = ("fill_rate_pct", "avg_slippage_bps", "total_volume", "order_count")
        return {symbol: {key: stats[key] for key in keys} for symbol, stats in self._answer("by_symbol")}

    def summary(self) -> OrderExecutionSummary:
        """Produce a full execution quality summary report.

        Returns:
            :class:`OrderExecutionSummary` Pydantic model with all key metrics.
        """
        report = self._answer("summary")
        report["top_rejection_reasons"] = [tuple(pair) for pair in report["top_rejection_reasons"]]
        return OrderExecutionSummary(**report)


# ---------------------------------------------------------------------------
# Flask Blueprint
# ---------------------------------------------------------------------------

order_analytics_bp = Blueprint("order_analytics", __name__)


@order_analytics_bp.route("/analytics/execution", methods=["POST"])
def execution_analytics_endpoint() -> tuple[Any, int]:
    """Analyse execution quality for a provided list of order records.

    Request body (JSON):
        orders (list[dict]): List of order records.  Each record should
            include ``status``, ``price``, ``average_price``,
            ``order_timestamp``, ``fill_timestamp``, ``symbol``.

    Returns:
        JSON with ``status`` and ``data`` keys.  ``data`` contains the full
        :class:`OrderExecutionSummary` serialised as a dict.

    Status codes:
        200: Success.
        400: Missing or malformed ``orders`` field.
        500: Internal processing error.
    """
    payload = request.get_json(silent=True)
    if not payload:
        return jsonify({"status": "error", "message": "JSON body required"}), 400

    orders = payload.get("orders")
    if orders is None:
        return jsonify({"status": "error", "message": "'orders' field required"}), 400
    if not isinstance(orders, list):
        return jsonify({"status": "error", "message": "'orders' must be a list"}), 400

    try:
        analytics = OrderAnalytics(orders)
        summary = analytics.summary()
        return jsonify({
            "status": "success",
            "data": summary.model_dump(),
        }), 200
    except Exception as exc:
        logger.exception("Execution analytics failed: %s", exc)
        return jsonify({"status": "error", "message": "Internal server error"}), 500
