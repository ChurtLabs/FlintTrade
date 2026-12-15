"""APScheduler's cron trigger in IST, with the fire times from flinttrade-core.

``IstCronTrigger`` takes the same keyword fields as APScheduler 3's
``CronTrigger`` (``year``, ``month``, ``day``, ``week``, ``day_of_week``,
``hour``, ``minute``, ``second``) and fires at the same times in
Asia/Kolkata: ``flinttrade_core::schedule::CronTrigger`` is a field-for-field
port, pinned by vectors recorded from APScheduler. APScheduler still runs the
jobs; only the "when" comes from Rust.

This module imports APScheduler, so callers import it where they schedule.
"""

from __future__ import annotations

from datetime import datetime
from typing import Any
from zoneinfo import ZoneInfo

import flinttrade_native
from apscheduler.triggers.base import BaseTrigger

IST_ZONE = ZoneInfo("Asia/Kolkata")
CRON_FIELDS = ("year", "month", "day", "week", "day_of_week", "hour", "minute", "second")


class IstCronTrigger(BaseTrigger):
    """``CronTrigger(timezone="Asia/Kolkata", **fields)`` computed in Rust.

    Raises ``ValueError`` with APScheduler's text for a field it refuses.
    """

    __slots__ = ("_native", "jitter", "timezone")

    def __init__(self, **fields: Any) -> None:
        unknown = set(fields) - set(CRON_FIELDS)
        if unknown:
            raise TypeError(f"unexpected cron fields: {', '.join(sorted(unknown))}")
        self._native = flinttrade_native.CronTrigger(
            [(name, str(fields[name])) for name in CRON_FIELDS if fields.get(name) is not None]
        )
        self.timezone = IST_ZONE
        self.jitter = None

    def get_next_fire_time(self, previous_fire_time: datetime | None, now: datetime) -> datetime | None:
        previous = None if previous_fire_time is None else previous_fire_time.isoformat()
        fire = self._native.next_fire(previous, now.isoformat())
        return None if fire is None else datetime.fromisoformat(fire).astimezone(IST_ZONE)

    def fields(self) -> dict[str, str]:
        """The given fields, as APScheduler writes them back."""
        return dict(self._native.fields())

    def __getstate__(self) -> dict[str, Any]:
        return {"version": 1, "fields": self._native.fields()}

    def __setstate__(self, state: dict[str, Any]) -> None:
        self._native = flinttrade_native.CronTrigger([tuple(pair) for pair in state["fields"]])
        self.timezone = IST_ZONE
        self.jitter = None

    def __eq__(self, other: object) -> bool:
        return isinstance(other, IstCronTrigger) and self._native == other._native

    def __hash__(self) -> int:
        return hash(self._native.expression())

    def __str__(self) -> str:
        return self._native.expression()

    def __repr__(self) -> str:
        options = ", ".join(f"{name}='{text}'" for name, text in self._native.fields())
        return f"<{type(self).__name__} ({options}, timezone='Asia/Kolkata')>"
