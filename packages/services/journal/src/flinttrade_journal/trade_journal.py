"""Trade Journal — SQLite + FTS5 journal for annotating and analysing trades.

Each ``JournalEntry`` extends the raw ``trades`` table with qualitative
metadata (emotions, setup quality, execution quality, tags, notes, screenshot)
in a dedicated ``journal.sqlite`` database, alongside a normalised
``journal_tags`` table (exact tag-subset filtering) and a ``journal_fts`` FTS5
index (full-text search over symbol/notes/tags/strategy). The FTS index is kept
in sync by SQL triggers, so every add/update/delete is searchable immediately.
The same database also holds ``daily_notes`` (one free-text note per IST
trading day) and ``journal_screenshots`` (trade-log screenshot metadata; the
image bytes live on disk under the workspace ``journal_screenshots/`` dir).

The journal's rules (P&L, validation, statistics, CSV, tradebook import,
screenshot data URLs) live in the Rust core (``flinttrade_core::journal``) and
its database in the Rust store (``flinttrade_store::journal``), reached through
``flinttrade_native``. This module keeps the Python shapes callers use: the
pydantic models, the instance lock and the workspace resolution. Pass
``":memory:"`` for tests.

Usage::

    from flinttrade_journal.trade_journal import TradeJournal, JournalEntry

    journal = TradeJournal()  # journal.sqlite under the workspace directory
    journal.initialise()

    entry_id = journal.add_entry(JournalEntry(
        symbol="NIFTY26APR24500CE",
        exchange="NFO",
        side="BUY",
        quantity=50,
        entry_price=120.0,
        exit_price=145.0,
        strategy="Iron Condor",
        tags=["options", "nifty"],
        notes="Clean breakout above resistance.",
        setup_quality=4,
        execution_quality=5,
    ))
    hits = journal.search("breakout")
    stats = journal.get_stats()
"""

from __future__ import annotations

import contextlib
import functools
import json
import logging
import os
import sqlite3
import threading
import uuid
from collections.abc import Callable
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any, TypeVar

import flinttrade_native as native
from flinttrade_native import tagged
from pydantic import BaseModel, Field, field_validator, model_validator

from flinttrade_core.restored_fills import is_restored_from_backup

logger = logging.getLogger("flinttrade.journal.trade_journal")

IST = timezone(timedelta(hours=5, minutes=30))

_T = TypeVar("_T")


def _locked(method: Callable[..., _T]) -> Callable[..., _T]:
    """Serialise a :class:`TradeJournal` method on the instance lock.

    The journal is one app-wide singleton shared across Flask's request
    threads. The Rust store already takes one call at a time; this reentrant
    lock makes every composite operation (update → get, import → list + add)
    atomic as a whole.
    """

    @functools.wraps(method)
    def wrapper(self: TradeJournal, *args: Any, **kwargs: Any) -> _T:
        with self._lock:
            return method(self, *args, **kwargs)

    return wrapper


# ---------------------------------------------------------------------------
# Screenshot refusals
# ---------------------------------------------------------------------------

# The message for each refusal code the Rust store answers.
_SCREENSHOT_REFUSALS: dict[str, str] = {
    "trade_key": "trade_key must be a non-empty string of at most 300 characters",
    "not_data_url": "data_url must be a base64 data URL (data:image/...;base64,...)",
    "content_type": "Unsupported screenshot type — PNG, JPEG, WebP, or GIF required",
    "too_large": "Screenshot exceeds the 2 MiB size limit",
    "base64": "data_url payload is not valid base64",
    "empty": "Screenshot payload is empty",
}


def _screenshot_refusal(exc: ValueError) -> ValueError:
    code = exc.args[0] if exc.args else ""
    return ValueError(_SCREENSHOT_REFUSALS.get(code, str(code)))


# ---------------------------------------------------------------------------
# Pydantic models
# ---------------------------------------------------------------------------


class JournalEntry(BaseModel):
    """A single trade journal entry with qualitative and quantitative fields.

    Args:
        id: Auto-generated UUID if not provided.
        symbol: Instrument symbol (e.g. ``"NIFTY26APR24500CE"``).
        exchange: Exchange code (e.g. ``"NFO"``, ``"NSE"``, ``"MCX"``).
        side: Trade direction — ``"BUY"`` or ``"SELL"``.
        quantity: Number of units / lots traded.
        entry_price: Price at which the position was opened.
        exit_price: Price at which the position was closed (``None`` if open).
        entry_time: IST timestamp of entry. Defaults to now if omitted.
        exit_time: IST timestamp of exit (``None`` if open).
        strategy: Name of the strategy that generated this trade.
        tags: Free-form labels (e.g. ``["options", "trending"]``).
        notes: Free-text trade notes / rationale.
        screenshot_path: Path to a chart screenshot on disk.
        emotion_before: Emotional state before entry (e.g. ``"calm"``, ``"FOMO"``).
        emotion_after: Emotional state after exit (e.g. ``"satisfied"``, ``"regret"``).
        setup_quality: Self-assessed setup quality from 1 (poor) to 5 (excellent).
        execution_quality: Self-assessed execution quality from 1 to 5.
        pnl: Realised P&L (auto-computed if entry_price + exit_price are present).
        pnl_pct: P&L as percentage of entry value (auto-computed).
        risk_reward_ratio: R:R ratio stored for reference.
        created_at: Creation timestamp (auto-set on creation).
        updated_at: Last update timestamp (auto-updated on mutation).
    """

    id: str = Field(default_factory=lambda: str(uuid.uuid4()))
    symbol: str
    exchange: str
    side: str
    quantity: int
    entry_price: float
    exit_price: float | None = None
    entry_time: datetime | None = None
    exit_time: datetime | None = None
    strategy: str | None = None
    tags: list[str] = Field(default_factory=list)
    notes: str | None = None
    screenshot_path: str | None = None
    emotion_before: str | None = None
    emotion_after: str | None = None
    setup_quality: int | None = None
    execution_quality: int | None = None
    pnl: float | None = None
    pnl_pct: float | None = None
    risk_reward_ratio: float | None = None
    created_at: datetime = Field(default_factory=lambda: datetime.now(IST))
    updated_at: datetime = Field(default_factory=lambda: datetime.now(IST))

    @field_validator("side")
    @classmethod
    def validate_side(cls, v: str) -> str:
        """Normalise and validate the trade side.

        Args:
            v: Raw side value.

        Returns:
            Upper-cased side string.

        Raises:
            ValueError: If side is not ``"BUY"`` or ``"SELL"``.
        """
        side = native.journal_side(v)
        if side is None:
            raise ValueError(f"side must be 'BUY' or 'SELL', got {v!r}")
        return side

    @field_validator("setup_quality", "execution_quality", mode="before")
    @classmethod
    def validate_quality(cls, v: Any) -> Any:
        """Validate quality scores are in range 1–5.

        Args:
            v: Raw quality value.

        Returns:
            Validated integer or None.

        Raises:
            ValueError: If value is not between 1 and 5 inclusive.
        """
        if v is None:
            return v
        iv = int(v)
        if not native.journal_quality_ok(iv):
            raise ValueError(f"Quality scores must be 1–5, got {v!r}")
        return iv

    @model_validator(mode="after")
    def compute_pnl(self) -> JournalEntry:
        """Auto-compute P&L fields when entry and exit prices are available.

        Worked in exact decimals by the Rust core (``0.3 - 0.1`` is ``0.2``);
        a value that is not finite or does not fit falls back to floats.

        Returns:
            Self with pnl and pnl_pct populated if both prices are set.
        """
        if self.exit_price is not None and self.pnl is None:
            pnl, pnl_pct = native.journal_entry_pnl(self.side, self.quantity, self.entry_price, self.exit_price)
            self.pnl = pnl
            if pnl_pct is not None:
                self.pnl_pct = pnl_pct
        return self


class JournalStats(BaseModel):
    """Aggregated statistics over a set of journal entries.

    Args:
        total_entries: Total number of entries examined.
        closed_entries: Number of entries with an exit price.
        win_count: Number of profitable closed trades.
        loss_count: Number of losing closed trades.
        win_rate: Win rate as a percentage (0–100).
        avg_pnl: Average P&L per closed trade.
        total_pnl: Sum of all closed trade P&Ls.
        best_trade_pnl: Highest single-trade P&L.
        worst_trade_pnl: Lowest single-trade P&L.
        avg_setup_quality: Average self-assessed setup quality.
        avg_execution_quality: Average self-assessed execution quality.
        by_strategy: P&L breakdown per strategy name.
        by_day_of_week: P&L breakdown per weekday (0=Monday … 6=Sunday).
    """

    total_entries: int = 0
    closed_entries: int = 0
    win_count: int = 0
    loss_count: int = 0
    win_rate: float = 0.0
    avg_pnl: float = 0.0
    total_pnl: float = 0.0
    best_trade_pnl: float | None = None
    worst_trade_pnl: float | None = None
    avg_setup_quality: float | None = None
    avg_execution_quality: float | None = None
    by_strategy: dict[str, float] = Field(default_factory=dict)
    by_day_of_week: dict[str, float] = Field(default_factory=dict)


class JournalFilters(BaseModel):
    """Filter parameters for listing journal entries.

    Args:
        start_date: Earliest entry_time date (ISO format ``"YYYY-MM-DD"``).
        end_date: Latest entry_time date (ISO format ``"YYYY-MM-DD"``).
        symbol: Exact symbol match.
        strategy: Exact strategy match.
        tags: Require all listed tags to be present.
        side: ``"BUY"`` or ``"SELL"`` filter.
        limit: Maximum number of results. Defaults to 500.
        offset: Pagination offset. Defaults to 0.
    """

    start_date: str | None = None
    end_date: str | None = None
    symbol: str | None = None
    strategy: str | None = None
    tags: list[str] = Field(default_factory=list)
    side: str | None = None
    limit: int = 500
    offset: int = 0



# ---------------------------------------------------------------------------
# Helper — row dict ↔ JournalEntry
# ---------------------------------------------------------------------------


_TIMESTAMP_COLS = frozenset(
    {"entry_time", "exit_time", "created_at", "updated_at"}
)

# Columns an update writes: every column but the id and creation time.
_UPDATE_COLUMNS = (
    "symbol",
    "exchange",
    "side",
    "quantity",
    "entry_price",
    "exit_price",
    "entry_time",
    "exit_time",
    "strategy",
    "tags",
    "notes",
    "screenshot_path",
    "emotion_before",
    "emotion_after",
    "setup_quality",
    "execution_quality",
    "pnl",
    "pnl_pct",
    "risk_reward_ratio",
    "updated_at",
)


def _datetime(parts: tuple[int, int, int, int, int, int, int, int | None]) -> datetime:
    """A datetime from the parts the Rust core answers."""
    year, month, day, hour, minute, second, microsecond, offset_us = parts
    tz = None if offset_us is None else timezone(timedelta(microseconds=offset_us))
    return datetime(year, month, day, hour, minute, second, microsecond, tzinfo=tz)


def _parts(value: datetime) -> tuple[int, int, int, int, int, int, int, int | None]:
    """The parts the Rust core reads a datetime as."""
    offset = value.utcoffset()
    offset_us = None if offset is None else offset // timedelta(microseconds=1)
    return (
        value.year,
        value.month,
        value.day,
        value.hour,
        value.minute,
        value.second,
        value.microsecond,
        offset_us,
    )


def _coerce_timestamp(value: Any) -> datetime | None:
    """Coerce a stored ISO-8601 TEXT timestamp to a timezone-aware datetime.

    SQLite returns timestamp columns as the TEXT they were written as (or
    ``None`` for NULL); naive strings are assumed IST.

    Args:
        value: Raw value from a SQLite TEXT timestamp column.

    Returns:
        A timezone-aware datetime (IST) or ``None`` if null/unparseable.
    """
    if value is None:
        return None
    if isinstance(value, datetime):
        return value if value.tzinfo is not None else value.replace(tzinfo=IST)
    parts = native.journal_stored_time(str(value))
    return None if parts is None else _datetime(parts)


def _to_iso(value: datetime | None) -> str | None:
    """Serialise a datetime to ISO-8601 TEXT for SQLite (``None`` passes through)."""
    return native.journal_isoformat(_parts(value)) if value is not None else None


def _row_to_entry(row: dict[str, Any]) -> JournalEntry:
    """Convert a stored row dict to a JournalEntry.

    Tags are stored as a JSON array string; this deserialises them back to
    ``list[str]``. Timestamp columns are coerced from ISO-8601 TEXT to
    timezone-aware datetimes.

    Args:
        row: The row's columns, as the store answers them.

    Returns:
        Hydrated :class:`JournalEntry` instance.
    """
    row = dict(row)
    tags_raw = row.get("tags")
    row["tags"] = json.loads(native.journal_read_tags(tags_raw if isinstance(tags_raw, str) else None))

    for col in _TIMESTAMP_COLS:
        if col in row:
            row[col] = _coerce_timestamp(row[col])

    return JournalEntry.model_validate(row)


def _entry_to_row(entry: JournalEntry) -> dict[str, Any]:
    """Serialise a JournalEntry to a flat dict for SQLite insertion.

    Tags are JSON-encoded to a single TEXT column; datetimes to ISO-8601 TEXT.

    Args:
        entry: The journal entry to serialise.

    Returns:
        Dict with all columns as SQLite-storable scalar values.
    """
    return {
        "id": entry.id,
        "symbol": entry.symbol,
        "exchange": entry.exchange,
        "side": entry.side,
        "quantity": entry.quantity,
        "entry_price": entry.entry_price,
        "exit_price": entry.exit_price,
        "entry_time": _to_iso(entry.entry_time),
        "exit_time": _to_iso(entry.exit_time),
        "strategy": entry.strategy,
        "tags": native.journal_write_tags(entry.tags),
        "notes": entry.notes,
        "screenshot_path": entry.screenshot_path,
        "emotion_before": entry.emotion_before,
        "emotion_after": entry.emotion_after,
        "setup_quality": entry.setup_quality,
        "execution_quality": entry.execution_quality,
        "pnl": entry.pnl,
        "pnl_pct": entry.pnl_pct,
        "risk_reward_ratio": entry.risk_reward_ratio,
        "created_at": _to_iso(entry.created_at),
        "updated_at": _to_iso(entry.updated_at),
    }


# ---------------------------------------------------------------------------
# TradeJournal
# ---------------------------------------------------------------------------

_DB_NAME = "journal.sqlite"
_SCREENSHOTS_DIR_NAME = "journal_screenshots"
_MEMORY_DB = ":memory:"

# One lock name for the whole journal unit, plus a per-artefact lock for each
# half. The unit lock is what keeps the database and its images together; the
# per-artefact locks exist only because the shared copy helpers take a name,
# and they are uncontended by construction (the unit lock already serialises
# every caller). They must be DISTINCT paths — two ``FileLock`` instances on
# one path inside a single process block against each other.
_UNIT_LOCK_NAME = ".journal-migration.lock"
_DB_LOCK_NAME = ".journal-db-migration.lock"
_SCREENSHOTS_LOCK_NAME = ".journal-screenshots-migration.lock"

# A journal with years of screenshots is a multi-gigabyte copy; a Gunicorn boot
# herd must not fail-closed on the 10s default while one worker performs it.
_MIGRATION_TIMEOUT_SECONDS: float = 60.0


def _legacy_journal_path() -> Path:
    """Return the pre-``workspace_dir()`` journal database location.

    Module-level so tests can monkeypatch the probe away from the developer's
    real home directory.

    Returns:
        ``<legacy dot-directory>/journal.sqlite`` — the fixed ``~/.flinttrade``
        root every pre-workspace install used, on every OS.
    """
    from flinttrade_core.workspace import legacy_dotdir  # noqa: PLC0415

    return legacy_dotdir() / _DB_NAME


def _legacy_screenshots_dir() -> Path:
    """Return the pre-``workspace_dir()`` journal screenshot directory.

    Module-level so tests can monkeypatch the probe away from the developer's
    real home directory.

    Returns:
        ``<legacy dot-directory>/journal_screenshots``.
    """
    from flinttrade_core.workspace import legacy_dotdir  # noqa: PLC0415

    return legacy_dotdir() / _SCREENSHOTS_DIR_NAME


def _default_journal_path() -> Path:
    """Resolve the journal database under the active workspace, migrating once.

    ``FLINTTRADE_JOURNAL_DB`` remains an explicit override and skips the
    migration probe entirely. Otherwise the journal resolves to
    ``journal.sqlite`` inside the workspace directory, and a pre-workspace
    journal is copied across once together with its screenshot directory.

    There is deliberately no fallback for a broken ``flinttrade_core`` import:
    the previous one silently opened an empty journal at a hardcoded home path,
    so an installation fault presented to the operator as a journal that had
    lost every trade. Raising instead surfaces the fault (``app.py`` degrades
    the journal routes to 503 without blocking boot).

    Returns:
        Absolute path of the journal SQLite database.

    Raises:
        flinttrade_core.workspace.WorkspaceStateMigrationError: A legacy
            journal could not be preserved in the workspace.
    """
    env = os.getenv("FLINTTRADE_JOURNAL_DB")
    if env:
        return Path(env).expanduser()

    from flinttrade_core.workspace import default_workspace_active, workspace_dir  # noqa: PLC0415

    target = workspace_dir() / _DB_NAME
    if default_workspace_active():
        _migrate_legacy_journal_unit(target, target.parent / _SCREENSHOTS_DIR_NAME)
    return target


def _migrate_legacy_journal_unit(target_db: Path, target_screenshots: Path) -> None:
    """Copy the legacy journal database and its screenshot directory as one unit.

    Copy, never move: the legacy journal is retained as a backup. The database
    is the unit's completion marker, so an existing workspace database skips the
    whole unit — never just the database — because a journal migrated without
    its image directory silently loses every screenshot behind rows that still
    reference them. For the same reason the images are copied *first*: the
    marker only appears once the unit is whole, and an interrupted copy is
    retried on the next boot.

    Args:
        target_db: Workspace location of the journal SQLite database.
        target_screenshots: Workspace location of the screenshot directory.

    Raises:
        flinttrade_core.workspace.WorkspaceStateMigrationError: The copy could
            not be completed; the legacy journal is retained.
    """
    # ``FileLock`` is re-used from ``flinttrade_core.workspace`` rather than
    # imported from ``filelock`` directly: this package declares
    # ``flinttrade-core`` but not ``filelock``, and borrowing the resolver's own
    # object adds no dependency edge.
    from flinttrade_core.workspace import (  # noqa: PLC0415
        FileLock,
        FileLockTimeout,
        WorkspaceStateMigrationError,
        copy_legacy_database_once,
        copy_legacy_directory_once,
    )

    if target_db.exists():
        return
    legacy_db = _legacy_journal_path()
    if not legacy_db.exists():
        return

    try:
        unit_lock = FileLock(target_db.parent / _UNIT_LOCK_NAME, timeout=_MIGRATION_TIMEOUT_SECONDS, mode=0o600)
        with unit_lock.acquire():
            if target_db.exists():
                # A sibling worker won the unit lock and migrated the journal.
                logger.info("Legacy trade journal already migrated by a concurrent process")
                return
            copy_legacy_directory_once(
                _legacy_screenshots_dir(),
                target_screenshots,
                lock_name=_SCREENSHOTS_LOCK_NAME,
                lock_dir=target_screenshots.parent,
                label="trade journal screenshots",
                timeout=_MIGRATION_TIMEOUT_SECONDS,
            )
            copy_legacy_database_once(
                legacy_db,
                target_db,
                sidecar_suffixes=("-wal", "-journal"),
                lock_name=_DB_LOCK_NAME,
                lock_dir=target_db.parent,
                label="trade journal database",
                timeout=_MIGRATION_TIMEOUT_SECONDS,
            )
    except WorkspaceStateMigrationError:
        raise
    except (FileLockTimeout, OSError) as exc:
        logger.error("Could not migrate the legacy trade journal into %s: %s", target_db.parent, exc)
        raise WorkspaceStateMigrationError(
            f"Could not preserve the legacy trade journal; source retained at {legacy_db}"
        ) from exc


class TradeJournal:
    """SQLite + FTS5 trade journal with CRUD, stats, search, CSV, and import.

    The journal owns its own ``journal.sqlite`` database (opened by the Rust
    store with the backend's WAL pragmas), with ``journal_entries`` +
    ``journal_tags`` + an FTS5 ``journal_fts`` index. Call :meth:`initialise`
    once before first use. Pass ``db_path=":memory:"`` for tests, or pass an
    existing :class:`sqlite3.Connection` via ``connection`` to open the file
    it is connected to.

    Args:
        db_path: Path to the journal SQLite file. Defaults to
            ``journal.sqlite`` under the FlintTrade workspace, resolved at call
            time so an environment override set after import is honoured. An
            explicit path skips the legacy-migration probe. Ignored when
            ``connection`` is supplied.
        connection: An open :class:`sqlite3.Connection` whose main database
            file the journal opens (a fresh in-memory journal when it is in
            memory). The journal closes it on :meth:`close`.
        screenshots_dir: Directory for trade-log screenshot files. Defaults to
            ``journal_screenshots/`` next to the journal SQLite file (i.e.
            inside the FlintTrade workspace). Created lazily on first write.
            The ``:memory:`` and injected-``connection`` forms have no journal
            file to sit beside, so they fall back to the active workspace
            directory — resolved on first use, and never through the
            legacy-migration probe.

    Example::

        journal = TradeJournal()  # journal.sqlite under the workspace directory
        journal.initialise()
        eid = journal.add_entry(JournalEntry(
            symbol="BANKNIFTY", exchange="NFO", side="BUY",
            quantity=25, entry_price=48000.0, exit_price=48500.0,
        ))
        entry = journal.get_entry(eid)
        stats = journal.get_stats()
    """


    def __init__(
        self,
        db_path: str | Path | None = None,
        *,
        connection: sqlite3.Connection | None = None,
        screenshots_dir: str | Path | None = None,
    ) -> None:
        resolved_db_path: Path | None = None
        self._injected: sqlite3.Connection | None = connection
        if connection is not None:
            store_path = _connection_file(connection) or _MEMORY_DB
        else:
            resolved_db_path = Path(db_path).expanduser() if db_path is not None else _default_journal_path()
            store_path = str(resolved_db_path)
        self._store = native.JournalStore(store_path)
        # Serialises composite operations across Flask request threads (see _locked).
        self._lock = threading.RLock()
        # Screenshot bytes live on disk next to the SQLite file (workspace dir)
        # unless a directory is injected. Created lazily on first write.
        #
        # Every explicit construction form — an injected directory, an explicit
        # ``db_path`` (``:memory:`` included), an injected connection — must
        # resolve WITHOUT calling ``_default_journal_path()``, because that is
        # the legacy-migration probe: an in-memory or caller-supplied journal
        # that reached it would migrate the operator's legacy screenshots on
        # their behalf, and the ``:memory:`` form would touch the filesystem it
        # exists to avoid.
        self._screenshots_dir: Path | None
        if screenshots_dir is not None:
            self._screenshots_dir = Path(screenshots_dir).expanduser()
        elif resolved_db_path is not None and str(resolved_db_path) != _MEMORY_DB:
            self._screenshots_dir = resolved_db_path.parent / _SCREENSHOTS_DIR_NAME
        else:
            # No journal file to sit beside: deferred to the workspace lookup
            # in :attr:`screenshots_dir`, so construction touches no disk.
            self._screenshots_dir = None

    @property
    def screenshots_dir(self) -> Path:
        """Directory holding the trade-log screenshot files.

        Resolved on first access for the ``:memory:`` and injected-connection
        forms, which have no journal file to sit beside: they fall back to the
        active workspace directory via a plain :func:`workspace_dir` lookup,
        never the legacy-migration probe.

        Returns:
            The directory screenshot bytes are read from and written to.
        """
        if self._screenshots_dir is None:
            from flinttrade_core.workspace import workspace_dir  # noqa: PLC0415

            self._screenshots_dir = workspace_dir() / _SCREENSHOTS_DIR_NAME
        return self._screenshots_dir

    def close(self) -> None:
        """Close the journal database (and an injected connection)."""
        self._store.close()
        if self._injected is not None:
            self._injected.close()

    def __enter__(self) -> TradeJournal:
        return self

    def __exit__(self, *args: Any) -> None:
        with contextlib.suppress(sqlite3.Error):
            self.close()

    # ------------------------------------------------------------------
    # Schema initialisation
    # ------------------------------------------------------------------

    @_locked
    def initialise(self) -> None:
        """Create the journal tables, indexes, FTS index, and sync triggers.

        Safe to call multiple times (every statement is ``IF NOT EXISTS``).
        """
        self._store.initialise()
        logger.info("TradeJournal schema initialised")

    # ------------------------------------------------------------------
    # CRUD
    # ------------------------------------------------------------------

    @_locked
    def add_entry(self, entry: JournalEntry) -> str:
        """Insert a new journal entry (with its tags; FTS syncs via trigger).

        Args:
            entry: The :class:`JournalEntry` to persist.

        Returns:
            The ``id`` of the newly created entry (UUID string).
        """
        self._store.add_entry(list(_entry_to_row(entry).items()), entry.tags)
        logger.info("Journal entry added: id=%s symbol=%s", entry.id, entry.symbol)
        return entry.id

    @_locked
    def get_entry(self, entry_id: str) -> JournalEntry | None:
        """Fetch a single entry by its UUID.

        Args:
            entry_id: The UUID string of the entry.

        Returns:
            The :class:`JournalEntry`, or ``None`` if not found.
        """
        row = self._store.get_entry(entry_id)
        return None if row is None else _row_to_entry(row)

    @_locked
    def list_entries(self, filters: JournalFilters | None = None) -> list[JournalEntry]:
        """List journal entries, optionally filtered.

        Dates compare the stored IST date prefix of the entry time (else the
        creation time); tags keep entries carrying every requested tag.

        Args:
            filters: A :class:`JournalFilters` instance. If ``None``, returns
                the most recent 500 entries ordered by ``entry_time DESC``.

        Returns:
            List of :class:`JournalEntry` objects.
        """
        if filters is None:
            filters = JournalFilters()
        rows = self._store.list_entries(
            start_date=filters.start_date,
            end_date=filters.end_date,
            symbol=filters.symbol,
            strategy=filters.strategy,
            tags=filters.tags,
            side=filters.side,
            limit=filters.limit,
            offset=filters.offset,
        )
        return [_row_to_entry(r) for r in rows]

    @_locked
    def update_entry(self, entry_id: str, updates: dict[str, Any]) -> JournalEntry | None:
        """Partially update an existing entry.

        Only the keys present in ``updates`` are changed. ``pnl`` and
        ``pnl_pct`` are recomputed automatically if ``exit_price``,
        ``entry_price``, ``quantity`` or ``side`` appear in the update dict.

        Args:
            entry_id: UUID of the entry to update.
            updates: Dict of field name → new value.

        Returns:
            The updated :class:`JournalEntry`, or ``None`` if not found.
        """
        existing = self.get_entry(entry_id)
        if existing is None:
            return None

        # Merge updates — re-validate through the model to trigger validators.
        current_data = existing.model_dump()
        current_data.update(updates)
        # Clear pnl so the model_validator recomputes it when any input to the
        # P&L formula changes — including `side`, whose flip inverts the sign.
        if native.journal_update_clears_pnl([k for k in updates if isinstance(k, str)]):
            current_data.pop("pnl", None)
            current_data.pop("pnl_pct", None)
        current_data["updated_at"] = datetime.now(IST)
        updated = JournalEntry.model_validate(current_data)

        row = _entry_to_row(updated)
        self._store.update_entry(row["id"], [(k, row[k]) for k in _UPDATE_COLUMNS], updated.tags)
        logger.info("Journal entry updated: id=%s", entry_id)
        return updated

    @_locked
    def delete_entry(self, entry_id: str) -> bool:
        """Delete a journal entry by UUID.

        Args:
            entry_id: UUID of the entry to delete.

        Returns:
            ``True`` if the row existed and was deleted, ``False`` otherwise.
        """
        deleted = self._store.delete_entry(entry_id)
        if deleted:
            logger.info("Journal entry deleted: id=%s", entry_id)
        return deleted

    # ------------------------------------------------------------------
    # Full-text search
    # ------------------------------------------------------------------

    @_locked
    def search(self, query: str, *, limit: int = 100, offset: int = 0) -> list[JournalEntry]:
        """Full-text search entries by symbol / notes / tags / strategy.

        Uses the FTS5 ``journal_fts`` index (ranked by relevance). A blank query
        returns nothing; a malformed FTS query (unbalanced quotes, stray
        operators) is retried as a quoted phrase and otherwise yields an empty
        list rather than raising, so caller input is never a 500.

        Args:
            query: FTS5 MATCH expression (e.g. ``"breakout"``, ``"nifty OR banknifty"``).
            limit: Maximum results (default 100).
            offset: Pagination offset (default 0).

        Returns:
            Matching :class:`JournalEntry` objects, most-relevant first.
        """
        return [_row_to_entry(r) for r in self._store.search(query, limit, offset)]

    # ------------------------------------------------------------------
    # Statistics
    # ------------------------------------------------------------------

    @_locked
    def get_stats(
        self,
        start_date: str | None = None,
        end_date: str | None = None,
    ) -> JournalStats:
        """Compute aggregated statistics over a date range.

        Restored fills count in the P&L but never in the win rate, the quality
        averages or a strategy's score.

        Args:
            start_date: Earliest entry_time date ``"YYYY-MM-DD"`` (inclusive).
            end_date: Latest entry_time date ``"YYYY-MM-DD"`` (inclusive).

        Returns:
            A :class:`JournalStats` instance with win rate, avg P&L, breakdown
            by strategy and day-of-week.
        """
        entries = self.list_entries(JournalFilters(start_date=start_date, end_date=end_date, limit=100_000))
        stats = native.journal_stats([
            (
                e.pnl,
                is_restored_from_backup(e.strategy),
                e.strategy,
                _to_iso(e.entry_time),
                e.setup_quality,
                e.execution_quality,
            )
            for e in entries
        ])
        return JournalStats(**stats)

    # ------------------------------------------------------------------
    # Export / Import
    # ------------------------------------------------------------------

    @_locked
    def export_csv(
        self,
        start_date: str | None = None,
        end_date: str | None = None,
    ) -> str:
        """Export journal entries to a CSV string.

        Args:
            start_date: Earliest entry_time date ``"YYYY-MM-DD"`` (inclusive).
            end_date: Latest entry_time date ``"YYYY-MM-DD"`` (inclusive).

        Returns:
            UTF-8 CSV string with a header row followed by one data row per entry.
        """
        entries = self.list_entries(JournalFilters(start_date=start_date, end_date=end_date, limit=100_000))
        text, _ = tagged.encode([_entry_to_row(entry) for entry in entries])
        return native.journal_csv(text)

    @_locked
    def import_from_tradebook(self, trades: list[dict[str, Any]]) -> list[str]:
        """Auto-create journal entries from broker tradebook rows.

        Each tradebook trade becomes a :class:`JournalEntry` with the
        qualitative fields (notes, emotions, quality scores) left blank so the
        trader can fill them in later. A row that is not an object, or whose
        quantity or price does not read, is skipped, never raised.

        Duplicate detection: if an entry already exists for the same
        ``symbol + side + quantity + entry_price`` on the same IST calendar
        day, it is skipped to avoid double-importing.

        Args:
            trades: List of dicts in broker tradebook format.  Expected keys:
                ``symbol``, ``exchange``, ``action`` (BUY/SELL), ``quantity``,
                ``price``, ``orderid`` (optional), ``product`` (optional),
                ``timestamp`` / ``time`` (optional).

        Returns:
            List of entry IDs that were created (skipped entries are omitted).
        """
        created_ids: list[str] = []

        for trade in trades:
            text, objects = tagged.encode(trade)
            read = tagged.decode(native.journal_import_row(text, _parts(datetime.now(IST))), objects)
            skip = read.get("skip")
            if skip is not None:
                logger.warning("Skipping %s tradebook row: %r", skip.replace("_", "-"), trade)
                continue

            existing = self.list_entries(
                JournalFilters(
                    symbol=read["symbol"],
                    start_date=read["day"],
                    end_date=read["day"],
                    side=read["side"],
                    limit=50,
                )
            )
            if native.journal_is_duplicate(
                [(str(e.quantity), e.entry_price) for e in existing],
                str(read["quantity"]),
                read["price"],
            ):
                logger.debug(
                    "Skipping duplicate tradebook import: %s %s qty=%d @ %.2f",
                    read["side"], read["symbol"], read["quantity"], read["price"],
                )
                continue

            entry_time = read["entry_time"]
            entry = JournalEntry(
                symbol=read["symbol"],
                exchange=read["exchange"],
                side=read["side"],
                quantity=read["quantity"],
                entry_price=read["price"],
                entry_time=None if entry_time is None else _datetime(tuple(entry_time)),
                strategy=read["strategy"],
                tags=["imported"],
                notes=f"Auto-imported from tradebook. OrderID: {trade.get('orderid', 'N/A')}",
            )
            created_ids.append(self.add_entry(entry))

        logger.info(
            "Tradebook import complete: %d trades processed, %d entries created",
            len(trades),
            len(created_ids),
        )
        return created_ids

    # ------------------------------------------------------------------
    # Daily notes (one free-text note per IST trading day)
    # ------------------------------------------------------------------

    @_locked
    def get_daily_note(self, note_date: str) -> dict[str, Any] | None:
        """Fetch the daily note for a given date.

        Args:
            note_date: The trading day in ``"YYYY-MM-DD"`` format.

        Returns:
            ``{"date", "content", "updated_at"}`` or ``None`` if no note exists.
        """
        note = self._store.daily_note(note_date)
        if note is None:
            return None
        found_date, content, updated_at = note
        return {"date": found_date, "content": content, "updated_at": updated_at}

    @_locked
    def upsert_daily_note(self, note_date: str, content: str) -> dict[str, Any]:
        """Insert or update the daily note for a date.

        Empty ``content`` deletes the stored row (an empty note is "no note"),
        and the empty record is returned so callers see the resulting state.

        Args:
            note_date: The trading day in ``"YYYY-MM-DD"`` format.
            content: Full note text; ``""`` deletes the note.

        Returns:
            The saved record ``{"date", "content", "updated_at"}`` —
            ``updated_at`` is ``None`` when the note was deleted.
        """
        updated_at = self._store.upsert_daily_note(note_date, content)
        return {"date": note_date, "content": content, "updated_at": updated_at}

    @_locked
    def list_daily_notes(self) -> list[dict[str, Any]]:
        """List all daily notes, newest date first.

        Returns:
            One dict per note with ``date``, ``updated_at``, ``word_count``,
            and ``preview`` (first 120 characters of the content).
        """
        return [
            {"date": note_date, "updated_at": updated_at, "word_count": word_count, "preview": preview}
            for note_date, updated_at, word_count, preview in self._store.list_daily_notes()
        ]

    # ------------------------------------------------------------------
    # Trade-log screenshots (metadata in SQLite, bytes on disk)
    # ------------------------------------------------------------------

    def _screenshot_path(self, screenshot_id: str, content_type: str) -> Path:
        """Resolve the on-disk file path for a screenshot row."""
        return self.screenshots_dir / native.journal_screenshot_file_name(screenshot_id, content_type)

    @staticmethod
    def _screenshot_meta_row(record: dict[str, Any]) -> dict[str, Any]:
        """Build the metadata-only API-facing screenshot dict (no image bytes)."""
        return {
            "id": record["id"],
            "trade_key": record["trade_key"],
            "content_type": record["content_type"],
            "size": record["size"],
            "created_at": record["created_at"],
        }

    @staticmethod
    def _screenshot_public_row(record: dict[str, Any], blob: bytes) -> dict[str, Any]:
        """Build the API-facing screenshot dict (row fields + re-encoded data URL)."""
        row = TradeJournal._screenshot_meta_row(record)
        row["data_url"] = native.journal_screenshot_data_url(record["content_type"], blob)
        return row

    @_locked
    def add_screenshot(self, trade_key: str, data_url: str) -> tuple[dict[str, Any], bool]:
        """Attach a screenshot to a trade (idempotent per trade + content hash).

        The decoded bytes are written to ``<screenshots_dir>/<id>.<ext>`` and
        the metadata row goes to ``journal_screenshots``. Posting the same
        image for the same ``trade_key`` again returns the existing row
        (re-creating its file if it went missing on disk).

        Args:
            trade_key: Opaque frontend trade identity, non-empty, ≤ 300 chars.
            data_url: ``data:image/(png|jpeg|webp|gif);base64,`` URL, ≤ 2 MiB
                decoded.

        Returns:
            ``(row, created)`` where ``row`` is the API-facing dict (with a
            re-encoded ``data_url``) and ``created`` is ``False`` when an
            existing row was deduplicated.

        Raises:
            ValueError: On any validation failure (maps to HTTP 400).
        """
        if not isinstance(trade_key, str) or not native.journal_screenshot_trade_key_ok(trade_key):
            raise ValueError(_SCREENSHOT_REFUSALS["trade_key"])
        if not isinstance(data_url, str):
            raise ValueError("data_url must be a string")
        try:
            record, blob, created = self._store.add_screenshot(self.screenshots_dir, trade_key, data_url)
        except ValueError as exc:
            raise _screenshot_refusal(exc) from None
        if created:
            logger.info("Screenshot added: id=%s trade_key=%s size=%d", record["id"], trade_key, len(blob))
        return self._screenshot_public_row(record, blob), created

    def list_screenshots(self, include_data: bool = False) -> list[dict[str, Any]]:
        """List all screenshots, newest first — metadata only by default.

        The default response is the lightweight metadata row (``id``,
        ``trade_key``, ``content_type``, ``size``, ``created_at``); at the
        25-image cap the old always-embedded shape weighed tens of MB per
        listing. Callers that still want every image inlined pass
        ``include_data=True`` (compatibility shape); :meth:`get_screenshot`
        is the lazy per-image byte path.

        Only the database read holds the store lock; the (potentially large)
        file reads and base64 encodes run after it is released, so a big
        collection cannot block every other journal request for the duration.

        Rows whose file has gone missing on disk are skipped (with a warning)
        rather than surfacing a broken record — in metadata mode too, so a
        listed row is always fetchable by id.

        Args:
            include_data: When ``True``, embed each row's re-encoded base64
                ``data_url``.

        Returns:
            List of ``{"id", "trade_key", "content_type", "size",
            "created_at"}`` dicts, each with a ``"data_url"`` key added when
            ``include_data`` is ``True``.
        """
        with self._lock:
            records = self._store.screenshots()
        out: list[dict[str, Any]] = []
        for record in records:
            path = self._screenshot_path(record["id"], record["content_type"])
            if not include_data:
                if not native.journal_screenshot_exists(path):
                    logger.warning("Screenshot file missing on disk; skipping row id=%s", record["id"])
                    continue
                out.append(self._screenshot_meta_row(record))
                continue
            blob = native.journal_read_screenshot(path)
            if blob is None:
                logger.warning("Screenshot file missing on disk; skipping row id=%s", record["id"])
                continue
            out.append(self._screenshot_public_row(record, blob))
        return out

    def get_screenshot(self, screenshot_id: str) -> dict[str, Any] | None:
        """Fetch one screenshot row with its re-encoded data URL.

        As with :meth:`list_screenshots`, only the database read holds the
        store lock; the file read and base64 encode run after release.

        Args:
            screenshot_id: UUID of the screenshot row.

        Returns:
            The API-facing dict (row fields + ``data_url``), or ``None`` when
            the row does not exist or its file has gone missing on disk.
        """
        with self._lock:
            record = self._store.screenshot(screenshot_id)
        if record is None:
            return None
        path = self._screenshot_path(record["id"], record["content_type"])
        blob = native.journal_read_screenshot(path)
        if blob is None:
            logger.warning("Screenshot file missing on disk for row id=%s", record["id"])
            return None
        return self._screenshot_public_row(record, blob)

    @_locked
    def delete_screenshot(self, screenshot_id: str) -> bool:
        """Delete a screenshot row and its file on disk.

        Args:
            screenshot_id: UUID of the screenshot row.

        Returns:
            ``True`` if the row existed and was deleted, ``False`` otherwise.
        """
        deleted = self._store.delete_screenshot(self.screenshots_dir, screenshot_id)
        if deleted:
            logger.info("Screenshot deleted: id=%s", screenshot_id)
        return deleted


def _connection_file(connection: sqlite3.Connection) -> str:
    """The main database file an open connection is on; ``""`` in memory."""
    for _seq, name, file in connection.execute("PRAGMA database_list").fetchall():
        if name == "main":
            return str(file or "")
    return ""
