"""Scan alerts: saved scans that notify on new matches during market hours.

An alert is a saved scan (the market scanner's conditions and universe) that
the cron manager runs in the background, every so many minutes while the
market is open, and that raises a desktop notification when a symbol starts
to match. A cooldown keeps a symbol that keeps matching from notifying again
within that many minutes.

Scan alerts only notify. Nothing here places, changes or cancels an order or
calls a broker write path; the only broker call is the scanner's history
read, and only when a broker is connected (never on sample data).

The rules run in Rust (``flinttrade_automation::scan_alert``) and the alerts
live in ``scan_alerts.db`` (``flinttrade_store::scan_alerts``), both through
``flinttrade_native``: the definition's checks and their messages, when an
alert is due, which matches are new after the cooldown, and the
notification's text. Python keeps the clock, the market-hours gate's
calendar (the core calendar the strategy scheduler uses), running the scan
through ``MarketScanner``, the notification sink and logging.
"""

from __future__ import annotations

import json
import logging
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any, Callable

import flinttrade_native

logger = logging.getLogger("flinttrade.automation.scan_alerts")

IST = timezone(timedelta(hours=5, minutes=30))

#: The database's file name in the workspace.
DB_NAME = "scan_alerts.db"

#: The fields of an alert's definition, as the routes accept them.
DEFINITION_FIELDS = (
    "name",
    "conditions",
    "universe",
    "symbols",
    "exchange",
    "timeframe",
    "every_minutes",
    "cooldown_minutes",
)

JOB_NAME, JOB_DESCRIPTION, JOB_INTERVAL_MINUTES = flinttrade_native.scan_alert_job()

DataFetcher = Callable[[str, str, str], list[dict[str, Any]]]


def now_ms(at: datetime) -> int:
    """Milliseconds since the Unix epoch; a naive time is IST."""
    if at.tzinfo is None or at.utcoffset() is None:
        at = at.replace(tzinfo=IST)
    return int(at.timestamp() * 1000)


def universe_codes() -> list[str]:
    """The market scanner's named universes."""
    from flinttrade_screener.market_scanner import universe_codes as codes  # noqa: PLC0415

    return codes()


def validate(body: Any) -> tuple[str | None, bool | None, list[str]]:
    """Read an alert from a request body.

    Returns:
        ``(definition, enabled, errors)``: the definition as JSON text and
        whether the body set ``enabled`` (None when it did not), or None, None
        and every problem found, each a sentence for the user.
    """
    try:
        text = json.dumps(body, allow_nan=False)
    except (TypeError, ValueError):
        return None, None, ["Every number in the alert must be finite."]
    return flinttrade_native.scan_alert_validate(text, universe_codes())


class ScanAlertStore:
    """The scan alerts' database, ``scan_alerts.db`` in the workspace.

    Each alert reads as a dict: ``id``, ``enabled``, ``last_run_ms``,
    ``created_ms``, ``updated_ms`` and the fields of its definition.
    """

    def __init__(self, path: str | Path | None = None) -> None:
        if path is None:
            from flinttrade_core.workspace import workspace_dir  # noqa: PLC0415

            path = workspace_dir() / DB_NAME
        self._path = Path(path)
        self._native = flinttrade_native.ScanAlertStore(self._path)

    @property
    def path(self) -> Path:
        return self._path

    def list(self) -> list[dict[str, Any]]:
        """Every alert, oldest first."""
        return [json.loads(text) for text in self._native.list()]

    def enabled(self) -> list[dict[str, Any]]:
        """The alerts that are switched on, oldest first."""
        return [json.loads(text) for text in self._native.enabled()]

    def get(self, alert_id: int) -> dict[str, Any] | None:
        text = self._native.get(alert_id)
        return None if text is None else json.loads(text)

    def create(self, definition: str, enabled: bool, at_ms: int) -> dict[str, Any]:
        """Add an alert from a checked definition (see :func:`validate`)."""
        alert_id = self._native.create(definition, enabled, at_ms)
        alert = self.get(alert_id)
        if alert is None:
            raise LookupError(f"scan alert {alert_id} vanished after it was made")
        return alert

    def update(self, alert_id: int, definition: str, enabled: bool | None, at_ms: int) -> dict[str, Any] | None:
        """Replace an alert's definition (and switch when given); None if missing."""
        if not self._native.update(alert_id, definition, enabled, at_ms):
            return None
        return self.get(alert_id)

    def set_enabled(self, alert_id: int, enabled: bool, at_ms: int) -> dict[str, Any] | None:
        """Switch an alert on or off; None if missing."""
        if not self._native.set_enabled(alert_id, enabled, at_ms):
            return None
        return self.get(alert_id)

    def delete(self, alert_id: int) -> bool:
        return self._native.delete(alert_id)

    def notified(self, alert_id: int) -> list[tuple[str, int]]:
        """When each symbol last notified for an alert."""
        return self._native.notified(alert_id)

    def record_run(self, alert_id: int, at_ms: int, symbols: list[str]) -> bool:
        """Record a run and the symbols it notified."""
        return self._native.record_run(alert_id, at_ms, symbols)

    def close(self) -> None:
        self._native.close()


def _scan(alert: dict[str, Any], fetcher: DataFetcher) -> list[Any]:
    """Run an alert's saved scan through the market scanner."""
    from flinttrade_screener.market_scanner import (  # noqa: PLC0415
        MarketScanner,
        ScanCondition,
        ScanConfig,
    )

    config = ScanConfig(
        name=alert["name"],
        conditions=[ScanCondition.model_validate(c) for c in alert["conditions"]],
        universe=alert["universe"],
        custom_symbols=list(alert["symbols"]),
        timeframe=alert["timeframe"],
    )
    return MarketScanner(exchange=alert["exchange"]).scan(config, data_fetcher=fetcher)


def make_scan_alert_job(
    store: Callable[[], ScanAlertStore | None],
    fetcher: Callable[[], DataFetcher | None],
    calendar: Callable[[], Any],
    *,
    notify: Callable[[str, str], None] | None = None,
    clock: Callable[[], datetime] | None = None,
) -> Callable[[], int]:
    """Create the scan alerts' job handler.

    Each tick, for every enabled alert that is due: when its exchange is in
    market hours (``calendar().cron_gate``), run its scan on live data, ask
    the Rust rules which matches are new after the cooldown, send one
    notification naming them, and record the run and the notified symbols.
    Nothing runs without a store or a connected broker, and nothing places,
    changes or cancels an order.

    Args:
        store: The alert store, or None when it is unavailable (resolved each
            tick, so a store wired later is picked up).
        fetcher: A live OHLCV fetcher, or None without a connected broker.
        calendar: The session calendar (``flinttrade_native.SessionCalendar``).
        notify: The notification sink; the desktop notification by default.
        clock: The current time; ``datetime.now(IST)`` by default.

    Returns:
        The handler; it answers how many notifications it sent.
    """
    if notify is None:
        from flinttrade_core.desktop_notify import notify as desktop  # noqa: PLC0415

        notify = desktop
    send = notify
    read_clock = clock or (lambda: datetime.now(IST))

    def scan_alert_job() -> int:
        alerts_store = store()
        if alerts_store is None:
            return 0
        alerts = alerts_store.enabled()
        if not alerts:
            return 0
        now = read_clock()
        at_ms = now_ms(now)
        instant = (now if now.tzinfo is not None else now.replace(tzinfo=IST)).isoformat()
        gate = calendar()
        due = [
            alert
            for alert in alerts
            if flinttrade_native.scan_alert_is_due(alert["every_minutes"], alert["last_run_ms"], at_ms)
            and gate.cron_gate(alert["exchange"], instant) is None
        ]
        if not due:
            return 0
        data = fetcher()
        if data is None:
            logger.info("Scan alerts: no broker connected; %d due alert(s) wait for live data", len(due))
            return 0
        sent = 0
        for alert in due:
            try:
                sent += _run_alert(alerts_store, alert, data, send, at_ms)
            except Exception:
                logger.exception("Scan alert %s (%s) failed", alert.get("id"), alert.get("name"))
        return sent

    return scan_alert_job


def _run_alert(
    store: ScanAlertStore,
    alert: dict[str, Any],
    fetcher: DataFetcher,
    notify: Callable[[str, str], None],
    at_ms: int,
) -> int:
    results = _scan(alert, fetcher)
    picks = flinttrade_native.scan_alert_new_matches(
        [result.symbol for result in results],
        store.notified(alert["id"]),
        alert["cooldown_minutes"],
        at_ms,
    )
    fresh = [results[i] for i in picks]
    if fresh:
        title, body = flinttrade_native.scan_alert_text(
            alert["name"],
            [(result.symbol, result.ltp, result.change_pct) for result in fresh],
            at_ms,
        )
        notify(title, body)
        logger.info("Scan alert %s: %d new match(es)", alert["id"], len(fresh))
    store.record_run(alert["id"], at_ms, [result.symbol for result in fresh])
    return 1 if fresh else 0
