"""Reproducible, source-preserving history publication for DataPipeline.

The caller supplies a versioned calendar's actual session windows. This module
never assumes Indian hours, fills a price, converts currency or adjusts prices.

The merge itself (policy checks, calendar expansion, per-source bars,
priority choice and coverage) is flinttrade-core's
(``flinttrade_native.history_publish``); this module validates each part with
the data contracts, hands the results over, and assembles the document.
"""
from __future__ import annotations

from collections.abc import Callable
from datetime import datetime
from typing import Any

import flinttrade_native

from flinttrade_core import market_data
from flinttrade_core.data_contracts import (
    DataIntegrityError,
    digest,
    text,
    timestamp,
    validate_identity,
    validate_ohlcv,
    validate_scope,
    validate_source,
)

#: The wording of each refusal flinttrade-core's merge answers.
_REFUSAL_TEXT = {
    "unsupported_mode": "unsupported history mode",
    "policies_required": "explicit duplicate and conflict policies required",
    "priority_required": "explicit unique source priority required",
    "single_needs_one": "single history requires one source",
    "sessions_required": "versioned calendar sessions required",
    "session_alignment": "session alignment",
    "overlapping_sessions": "overlapping sessions",
    "window_bound": "history window exceeds publication bound",
    "duplicate_contributor": "duplicate contributor",
    "incompatible_identity": "incompatible instrument, venue, units, calendar or adjustment",
    "status_required": "source status required",
    "outside_calendar": "bar outside calendar/session alignment",
    "retrieval_precedes": "retrieval precedes observation or publication",
    "conflicting_duplicate": "conflicting duplicate within source revision",
    "unavailable_with_bars": "unavailable contributor contains observations",
    "outcome_missing": "every planned source must report its outcome",
    "conflicting_observations": "conflicting historical observations",
}


class _Parts:
    """Validated parts as flinttrade-core's slots: ``(True, value)``, or
    ``(False, number)`` for a validation that raised, the merge deciding
    whether and when that error stops the publication."""

    def __init__(self) -> None:
        self.errors: list[Exception] = []

    def raised(self, exc: Exception) -> tuple[bool, int]:
        self.errors.append(exc)
        return False, len(self.errors) - 1

    def slot(self, read: Callable[[], Any], keep: Callable[[Any], Any] = lambda value: value) -> tuple[bool, Any]:
        try:
            value = read()
        except Exception as exc:
            return self.raised(exc)
        return True, keep(value)


class _Report:
    """One contributor's validated parts, kept for the document."""

    def __init__(self) -> None:
        self.source: dict[str, Any] = {}
        self.retrieved: datetime | None = None
        self.bars: list[dict[str, Any] | None] = []


def _plain_text(value: Any) -> str | None:  # noqa: ANN401
    return value if isinstance(value, str) else None


def _session(parts: _Parts, session: Any) -> tuple[Any, Any]:  # noqa: ANN401
    start = parts.slot(lambda: market_data.micros(timestamp(session["start"])))
    end = parts.slot(lambda: market_data.micros(timestamp(session["end"])))
    return start, end


def _policy(parts: _Parts, policy: dict[str, Any]) -> tuple[Any, ...]:
    def priority() -> tuple[list[str | None] | None, tuple[bool, Any]]:
        items = policy.get("priority")
        if not isinstance(items, list) or not items:
            return None, (True, False)
        distinct = parts.slot(lambda: len(set(items)) == len(items))
        return [_plain_text(item) for item in items], distinct

    def sessions() -> list[tuple[Any, Any]] | None:
        listed = policy.get("sessions")
        if not isinstance(listed, list) or not listed:
            return None
        return [_session(parts, session) for session in listed]

    return (
        parts.slot(lambda: _plain_text(policy.get("mode"))),
        parts.slot(lambda: not (policy.get("duplicates") != "identical_only")),
        parts.slot(lambda: _plain_text(policy.get("conflicts"))),
        parts.slot(lambda: text(policy.get("revision"), "policy revision")),
        parts.slot(priority),
        parts.slot(sessions),
    )


def _bar(raw: Any, identity: dict[str, Any]) -> tuple[dict[str, Any], tuple[Any, ...]]:  # noqa: ANN401
    bar = validate_ohlcv(raw, exchange=identity["venue"], symbol=identity["instrument_id"])
    published = bar["published_at"]
    crossing = (
        bar["timestamp"],
        market_data.micros(timestamp(bar["timestamp"])),
        (bar["open"], bar["high"], bar["low"], bar["close"]),
        bar["volume"],
        bar["oi"],
        None if not published else (published, market_data.micros(timestamp(published))),
    )
    return bar, crossing


def _bars(parts: _Parts, report: _Report, rows: Any, identity: dict[str, Any]) -> list[tuple[bool, Any]]:  # noqa: ANN401
    slots: list[tuple[bool, Any]] = []
    rows = iter(rows)
    while True:
        try:
            raw = next(rows)
        except StopIteration:
            return slots
        except Exception as exc:
            # The iteration itself raised: the publication stops there.
            slots.append(parts.raised(exc))
            return slots
        try:
            bar, crossing = _bar(raw, identity)
        except Exception as exc:
            slots.append(parts.raised(exc))
            report.bars.append(None)
            continue
        slots.append((True, crossing))
        report.bars.append(bar)


def _contributor(parts: _Parts, contribution: dict[str, Any], identity: dict[str, Any]) -> tuple[_Report, tuple]:
    report = _Report()

    def source() -> str:
        report.source = validate_source(contribution["source"])
        return report.source["connection_id"]

    def retrieved() -> int:
        report.retrieved = timestamp(contribution["retrieved_at"])
        return market_data.micros(report.retrieved)

    return report, (
        parts.slot(source),
        parts.slot(lambda: not (validate_identity(contribution["identity"]) != identity)),
        parts.slot(retrieved),
        parts.slot(lambda: text(contribution.get("revision"), "source revision")),
        parts.slot(lambda: _plain_text(contribution.get("status"))),
        parts.slot(lambda: _bars(parts, report, contribution["bars"], identity)),
    )


def build_history(*, identity: dict[str, Any], scope: dict[str, Any], policy: dict[str, Any],
                  contributors: list[dict[str, Any]]) -> dict[str, Any]:
    """Build immutable inputs and explicit overlap/coverage evidence.

    Priority selects a *whole* compatible bar, not average prices or summed
    overlapping volume. Failed contributors remain recorded and prevent a
    complete result. Publication never invokes a remote provider.
    """
    identity, scope = validate_identity(identity), validate_scope(scope)
    parts = _Parts()
    policy_parts = _policy(parts, policy)
    listed = parts.slot(lambda: list(contributors))
    contributions: list[Any] = listed[1] if listed[0] else []
    reports = [_contributor(parts, contribution, identity) for contribution in contributions]
    crossing = (True, [row for _, row in reports]) if listed[0] else listed
    outcome, answer = flinttrade_native.history_publish(identity["interval_seconds"], policy_parts, crossing)
    if outcome == "raised":
        raise parts.errors[answer]
    if outcome == "refused":
        raise DataIntegrityError(_REFUSAL_TEXT[answer])
    kept, order, picks, clashes, expected, missing, status = answer

    partitions: list[dict[str, Any]] = []
    for (report, _), contribution, (positions, _, _) in zip(reports, contributions, kept, strict=True):
        partitions.append({"source": report.source, "identity": identity, "revision": contribution["revision"],
                           "status": contribution.get("status"), "retrieved_at": report.retrieved.isoformat(),
                           "bars": [report.bars[position] for position in positions]})
    duplicates = {report.source["connection_id"]: count for (report, _), (_, count, _) in zip(reports, kept, strict=True)}

    def chosen(pick: list[int]) -> dict[str, Any]:
        contributor, position = pick
        report, part = reports[contributor][0], partitions[contributor]
        return {**report.bars[position], "source_id": report.source["connection_id"],
                "source_revision": part["revision"], "retrieved_at": part["retrieved_at"]}

    conflicts = [
        {"timestamp": ts, "selected_source": reports[selected[0]][0].source["connection_id"],
         "other_source": reports[other[0]][0].source["connection_id"], "selected_hash": digest(chosen(selected)),
         "other_hash": digest(reports[other[0]][0].bars[other[1]])}
        for ts, selected, other in clashes
    ]
    bars = [chosen(pick) for pick in picks]
    document = {
        "schema_version": 1, "identity": identity, "scope": scope, "policy": policy,
        "contributors": [partitions[index] for index in order],
        "bars": bars, "status": status,
        "coverage": {"expected": expected, "observed": len(bars), "missing": missing},
        "duplicates": duplicates, "conflicts": conflicts,
        "rights": "not_attested", "execution_authority": False,
    }
    return {**document, "snapshot_id": digest(document)}
