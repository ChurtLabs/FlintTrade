# packages/services/engine/src/qty_freeze.py
"""Quantity Freeze Manager — NSE/BSE per-symbol order size limits.

NSE and BSE publish quantity freeze limits (QF limits) that cap the
maximum quantity allowed in a single order for F&O instruments.
NSE/FAOP/77683 (effective 1 December 2026) sets the index limits used
when a broker does not supply ``freeze_qty``; the Rust core in
``flinttrade_native`` holds them and does the freeze and lot maths. An order above that limit
is refused. It is not split. ``slice_order_quantities`` only proposes
the slices a caller may send as separate orders.

This module enforces QF limits *pre-placement* in the FlintTrade engine,
providing a clear error message before the order hits the exchange.

Freeze limits are refreshed daily from the exchange's master contract CSV
files.  The in-memory store is backed by DuckDB for persistence across
restarts.

CSV format (NSE freeze CSV)::

    SYMBOL,EXCHANGE,MAX_QTY
    NIFTY,NFO,1800
    BANKNIFTY,NFO,600
    FINNIFTY,NFO,1200

Usage::

    manager = QuantityFreezeManager()
    manager.load_from_csv(Path("nse_freeze_limits.csv"))

    valid, reason = manager.validate("NIFTY25APRFUT", "NFO", 2000)
    if not valid:
        print(reason)  # "Quantity 4000 exceeds freeze limit 1800 for NIFTY on NFO"

Admin routes::

    GET  /admin/freeze               — list all limits
    POST /admin/freeze               — set/update a limit
    GET  /admin/freeze/blocks        — recent blocked orders
"""

from __future__ import annotations

import csv
import logging
import re
from dataclasses import dataclass, field
from datetime import UTC, datetime
from pathlib import Path

import duckdb
import flinttrade_native._native as native

logger = logging.getLogger("flinttrade.engine.qty_freeze")


def _legacy_db_path() -> Path:
    """Return the pre-``workspace_dir()`` freeze-limit store location.

    Module-level so tests can monkeypatch the probe away from the developer's
    real home directory.

    Returns:
        ``<legacy dot-directory>/qty_freeze.duckdb`` — the fixed
        ``~/.flinttrade`` root every pre-workspace install used, on every OS.
    """
    from flinttrade_core.workspace import legacy_dotdir  # noqa: PLC0415

    return legacy_dotdir() / "qty_freeze.duckdb"


def _default_db_path() -> Path:
    """Resolve the freeze-limit store under the active workspace, migrating once.

    Replaces the former import-time ``_DEFAULT_DB_PATH`` constant, which froze
    the location before pytest or a Gunicorn preload+fork could set
    ``FLINTTRADE_WORKSPACE_DIR``. When no environment override is in force, a
    pre-workspace ``~/.flinttrade/qty_freeze.duckdb`` is copied into the
    workspace once, together with its DuckDB ``.wal`` sidecar. The copy is not
    a convenience: an upgraded install that found no store would reseed the
    well-known NSE defaults over the operator's tuned limits, quietly widening
    the quantity a single order may carry. Copy, never move — the legacy
    family is retained as a backup and an existing workspace copy always wins.

    Returns:
        Absolute path of ``qty_freeze.duckdb`` inside the workspace directory.

    Raises:
        flinttrade_core.workspace.WorkspaceStateMigrationError: The copy could
            not be completed; the legacy store is retained.
    """
    from flinttrade_core.workspace import (  # noqa: PLC0415
        copy_legacy_database_once,
        default_workspace_active,
        workspace_dir,
    )

    target = workspace_dir() / "qty_freeze.duckdb"
    if default_workspace_active():
        copy_legacy_database_once(
            _legacy_db_path(),
            target,
            sidecar_suffixes=(".wal",),
            lock_name=".qty-freeze-migration.lock",
            lock_dir=target.parent,
            label="quantity freeze limits store",
        )
    return target


# The index freeze limits (NSE/FAOP/77683 for NSE, and BSE's notices for
# SENSEX, BANKEX and SENSEX50) live in the Rust core, which embeds them and
# does the freeze and lot maths. This module converts and fills the visible
# sentences.


def _nse_index_freeze() -> dict[str, int]:
    return dict(native.freeze_tables()["nse_index"])


def index_underlying(symbol: str) -> str | None:
    """Return the NSE index name inside a contract symbol, if one is listed.

    Longer names are tried first so ``NIFTYNXT50`` is not read as ``NIFTY``.
    """
    return native.freeze_index_underlying(str(symbol))


def _positive_int(value: object) -> int | None:
    """Return a positive integer, ignoring booleans and other types."""
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value if value > 0 else None


_EXPIRY_IN_SYMBOL = re.compile(r"^([A-Z0-9&]+?)\d{2}(?:JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)")


def order_symbol_label(symbol: str) -> str:
    """Underlying named in the freeze refusal. Blank input uses a neutral label."""
    text = " ".join(str(symbol).upper().split())
    if not text:
        return "this contract"
    index = index_underlying(text)
    if index is not None:
        return index
    head = re.split(r"[ -]", text, maxsplit=1)[0]
    match = _EXPIRY_IN_SYMBOL.match(head)
    return match.group(1) if match else head


# Visible quantity sentences. Admission and the order pad use these templates
# so a wording change is one edit. The number is the lot-aligned cap.
OVER_MAX_REFUSAL = "Max {cap} per order for {symbol}. Place smaller orders."
LOT_MULTIPLE_REFUSAL = "Quantity must be a multiple of the lot size ({lot})."
LIMIT_UNKNOWN_REFUSAL = "Not placed. The per-order limit for {symbol} isn't verified."
QUANTITY_CAP_LABEL = "Lot {lot} · Max {cap} per order"

# Cash, crypto and unnamed segments have no exchange freeze limit to look up,
# so an unknown limit is not a refusal there. The cap and lot checks still
# apply wherever a limit or lot size is known.
_NO_FREEZE_SEGMENTS = frozenset({"", "NSE", "BSE", "NSE_EQ", "BSE_EQ", "NSE_CM", "BSE_CM", "CRYPTO"})


def format_indian_quantity(value: int) -> str:
    """Format a quantity with Indian digit grouping (en-IN)."""
    text = str(abs(value))
    if len(text) <= 3:
        return text
    head, tail = text[:-3], text[-3:]
    groups = [tail]
    while head:
        groups.append(head[-2:])
        head = head[:-2]
    return ",".join(reversed(groups))


def over_max_refusal(symbol: str, placeable: int) -> str:
    """Refusal when the quantity is above the lot-aligned cap."""
    return OVER_MAX_REFUSAL.format(
        cap=format_indian_quantity(placeable),
        symbol=order_symbol_label(symbol),
    )


def lot_multiple_refusal(lot_size: int) -> str:
    """Refusal when the quantity is under the cap but not a whole number of lots."""
    return LOT_MULTIPLE_REFUSAL.format(lot=format_indian_quantity(lot_size))


def limit_unknown_refusal(symbol: str) -> str:
    """Refusal when no per-order limit is known for a contract that needs one."""
    return LIMIT_UNKNOWN_REFUSAL.format(symbol=order_symbol_label(symbol))


def quantity_cap_label(lot_size: int, placeable: int) -> str:
    """Muted helper under Quantity. Never names the raw freeze."""
    return QUANTITY_CAP_LABEL.format(
        lot=format_indian_quantity(lot_size),
        cap=format_indian_quantity(placeable),
    )


def resolve_freeze_quantity(symbol: str, broker_freeze_qty: int | None = None) -> int | None:
    """Broker ``freeze_qty`` wins. Otherwise use the NSE or BSE index table.

    Returns:
        The maximum quantity for one order, or ``None`` when no freeze applies.
    """
    return native.freeze_quantity(str(symbol), _positive_int(broker_freeze_qty))


def max_placeable_quantity(
    symbol: str,
    lot_size: int,
    broker_freeze_qty: int | None = None,
) -> int | None:
    """Largest lot multiple that does not exceed the freeze quantity.

    The exchange ceiling is not always a whole number of lots. NIFTY's
    freeze of 1,800 at a lot of 65 places at most 1,755.

    Returns:
        That quantity, or ``None`` when no freeze or lot size applies.
        ``0`` means the freeze is smaller than one lot.
    """
    return native.freeze_max_placeable(str(symbol), _positive_int(lot_size), _positive_int(broker_freeze_qty))


def slice_order_quantities(
    symbol: str,
    quantity: int,
    lot_size: int,
    broker_freeze_qty: int | None = None,
) -> list[int]:
    """Split a lot-aligned quantity into orders at the placeable freeze.

    Each full slice is the index freeze quantity rounded down to a whole
    number of lots. The last slice is the remainder. Admission does not
    call this: an oversized single order is still refused.

    Returns:
        Slice quantities in order, or an empty list when the quantity
        cannot be sliced.
    """
    whole = _positive_int(quantity)
    if whole is None:
        return []
    try:
        return list(native.freeze_slices(str(symbol), whole, _positive_int(lot_size), _positive_int(broker_freeze_qty)))
    except ValueError:
        return []


def quantity_admission_refusal(
    symbol: str,
    exchange: str,
    quantity: int,
    *,
    lot_size: int | None = None,
    broker_freeze_qty: int | None = None,
) -> str | None:
    """Refuse an over-cap quantity first, then a quantity that is not a lot multiple.

    The visible cap is the freeze rounded down to a whole number of lots.
    When the quantity breaks both rules, only the over-max sentence is
    returned. A missing lot size skips the multiple check and compares with
    the raw freeze. With a lot size but no known freeze limit, an index,
    commodity or unreadable contract is refused; a stock future or option
    passes, and so does an order on a cash, crypto or unnamed segment.
    Nothing here splits the order.

    Returns:
        An operator sentence, or ``None`` when the quantity may continue.
    """
    whole = _positive_int(quantity)
    if whole is None:
        return None
    refused = native.freeze_admit(str(symbol), whole, _positive_int(lot_size), _positive_int(broker_freeze_qty))
    if refused is None:
        return None
    code, value = refused
    if code == "over_max" and value is not None:
        return over_max_refusal(symbol, value)
    if code == "lot_multiple" and value is not None:
        return lot_multiple_refusal(value)
    if code == "freeze_unknown" and str(exchange or "").strip().upper() not in _NO_FREEZE_SEGMENTS:
        return limit_unknown_refusal(symbol)
    # No lot size known (or no freeze to look up on this segment): the
    # quantity continues, as it always has.
    return None


# ---------------------------------------------------------------------------
# Blocked order record
# ---------------------------------------------------------------------------


@dataclass
class BlockedOrder:
    """A single order that was blocked by the freeze manager.

    Attributes:
        symbol: Instrument symbol.
        exchange: Exchange code.
        quantity: Requested quantity that exceeded the limit.
        limit: The freeze limit that was violated.
        blocked_at: ISO-8601 UTC timestamp.
    """

    symbol: str
    exchange: str
    quantity: int
    limit: int
    blocked_at: str = field(
        default_factory=lambda: datetime.now(UTC).isoformat()
    )

    def to_dict(self) -> dict:
        """Serialise to a plain dict for JSON API responses.

        Returns:
            Dict with symbol, exchange, quantity, limit, and blocked_at.
        """
        return {
            "symbol": self.symbol,
            "exchange": self.exchange,
            "quantity": self.quantity,
            "limit": self.limit,
            "blocked_at": self.blocked_at,
        }


# ---------------------------------------------------------------------------
# QuantityFreezeManager
# ---------------------------------------------------------------------------


class QuantityFreezeManager:
    """Manages per-symbol quantity freeze limits from exchange.

    Freeze limits are stored in DuckDB and kept in a hot in-memory dict for
    O(1) lookup during order placement.

    Attributes:
        _db_path: Path to the DuckDB file.
        _limits: In-memory cache mapping ``(symbol, exchange) → max_qty``.
        _blocked: In-memory list of recent blocked orders (capped at 1000).
    """

    _MAX_BLOCKS_MEMORY: int = 1000

    def __init__(self, db_path: Path | str | None = None) -> None:
        """Initialise the freeze manager.

        Loads existing limits from DuckDB into memory and seeds well-known
        NSE defaults if the table is empty.

        Args:
            db_path: Optional path to the DuckDB file. ``None`` (the default)
                resolves ``workspace_dir()/qty_freeze.duckdb`` at call time and
                runs the one-shot legacy copy; an explicit path skips the
                probe.

        Raises:
            flinttrade_core.workspace.WorkspaceStateMigrationError: A legacy
                store could not be copied; the legacy DB is retained.
        """
        self._db_path = Path(db_path) if db_path is not None else _default_db_path()
        self._db_path.parent.mkdir(parents=True, exist_ok=True)
        self._limits: dict[tuple[str, str], int] = {}
        self._blocked: list[BlockedOrder] = []
        self._conn: duckdb.DuckDBPyConnection | None = None
        self._init_db()
        self._load_from_db()
        self._seed_defaults()

    # ------------------------------------------------------------------
    # DB lifecycle
    # ------------------------------------------------------------------

    @property
    def _db(self) -> duckdb.DuckDBPyConnection:
        if self._conn is None:
            self._conn = duckdb.connect(str(self._db_path))
        return self._conn

    def _init_db(self) -> None:
        self._db.execute("""
            CREATE TABLE IF NOT EXISTS freeze_limits (
                symbol        VARCHAR NOT NULL,
                exchange      VARCHAR NOT NULL,
                max_qty       INTEGER NOT NULL,
                updated_at    TIMESTAMP DEFAULT NOW(),
                PRIMARY KEY (symbol, exchange)
            )
        """)
        self._db.execute("""
            CREATE SEQUENCE IF NOT EXISTS blocked_orders_id_seq
        """)
        self._db.execute("""
            CREATE TABLE IF NOT EXISTS blocked_orders (
                id            INTEGER PRIMARY KEY DEFAULT nextval('blocked_orders_id_seq'),
                symbol        VARCHAR NOT NULL,
                exchange      VARCHAR NOT NULL,
                quantity      INTEGER NOT NULL,
                limit_val     INTEGER NOT NULL,
                blocked_at    TIMESTAMP DEFAULT NOW()
            )
        """)

    def _load_from_db(self) -> None:
        """Populate in-memory cache from DuckDB."""
        rows = self._db.execute(
            "SELECT symbol, exchange, max_qty FROM freeze_limits"
        ).fetchall()
        for symbol, exchange, max_qty in rows:
            self._limits[(symbol.upper(), exchange.upper())] = max_qty

    def _seed_defaults(self) -> None:
        """Insert well-known NSE defaults if the table is empty."""
        if self._limits:
            return
        defaults = _nse_index_freeze()
        for symbol, max_qty in defaults.items():
            self._write_limit(symbol, "NFO", max_qty)
        logger.info("Seeded %d NSE default freeze limits", len(defaults))

    def close(self) -> None:
        """Close the DuckDB connection."""
        if self._conn:
            self._conn.close()
            self._conn = None

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    def set_limit(self, symbol: str, exchange: str, max_qty_per_order: int) -> None:
        """Create or update the freeze limit for a symbol.

        Args:
            symbol: Instrument symbol (case-insensitive, stored uppercase).
            exchange: Exchange code (case-insensitive, stored uppercase).
            max_qty_per_order: Maximum allowed quantity per single order.

        Raises:
            ValueError: If *max_qty_per_order* is not a positive integer.
        """
        if max_qty_per_order <= 0:
            raise ValueError(
                f"max_qty_per_order must be positive, got {max_qty_per_order}"
            )
        self._write_limit(symbol.upper(), exchange.upper(), max_qty_per_order)
        logger.info(
            "Freeze limit set: %s/%s → %d",
            symbol.upper(), exchange.upper(), max_qty_per_order,
        )

    def get_limit(self, symbol: str, exchange: str) -> int | None:
        """Return the freeze limit for *symbol* on *exchange*, or ``None``.

        Args:
            symbol: Instrument symbol.
            exchange: Exchange code.

        Returns:
            Maximum quantity per order, or ``None`` if no limit is configured.
        """
        return self._limits.get((symbol.upper(), exchange.upper()))

    def validate(
        self,
        symbol: str,
        exchange: str,
        quantity: int,
    ) -> tuple[bool, str | None]:
        """Check whether *quantity* is within the freeze limit.

        Records a blocked order entry if the quantity exceeds the limit.

        Args:
            symbol: Instrument symbol.
            exchange: Exchange code.
            quantity: Quantity to validate.

        Returns:
            ``(True, None)`` if valid or no limit is configured.
            ``(False, reason)`` if the quantity exceeds the freeze limit.
        """
        sym = symbol.upper()
        exch = exchange.upper()
        limit = self._limits.get((sym, exch))

        if limit is None:
            # No limit configured — allow
            return True, None

        if quantity <= limit:
            return True, None

        reason = (
            f"Quantity {quantity} exceeds freeze limit {limit} "
            f"for {sym} on {exch}"
        )
        self._record_block(sym, exch, quantity, limit)
        logger.warning("Order BLOCKED by freeze manager: %s", reason)
        return False, reason

    def load_from_csv(self, csv_path: Path) -> int:
        """Load or update freeze limits from a CSV file.

        Expected CSV format::

            SYMBOL,EXCHANGE,MAX_QTY
            NIFTY,NFO,1800
            BANKNIFTY,NFO,600

        Rows with missing or non-numeric MAX_QTY are skipped with a warning.

        Args:
            csv_path: Path to the CSV file.

        Returns:
            Number of rows successfully loaded.

        Raises:
            FileNotFoundError: If *csv_path* does not exist.
            ValueError: If the CSV has no SYMBOL, EXCHANGE, or MAX_QTY column.
        """
        if not csv_path.exists():
            raise FileNotFoundError(f"Freeze CSV not found: {csv_path}")

        loaded = 0
        with csv_path.open(newline="", encoding="utf-8") as fh:
            reader = csv.DictReader(fh)
            if not reader.fieldnames:
                raise ValueError("CSV file is empty or has no header row")

            # Normalise header names (case-insensitive)
            headers = [h.strip().upper() for h in (reader.fieldnames or [])]
            required = {"SYMBOL", "EXCHANGE", "MAX_QTY"}
            if not required.issubset(set(headers)):
                raise ValueError(
                    f"CSV must have columns: SYMBOL, EXCHANGE, MAX_QTY. "
                    f"Got: {reader.fieldnames}"
                )

            for row in reader:
                sym = row.get("SYMBOL", "").strip().upper()
                exch = row.get("EXCHANGE", "").strip().upper()
                raw_qty = row.get("MAX_QTY", "").strip()

                if not sym or not exch or not raw_qty:
                    logger.warning("Skipping incomplete CSV row: %s", row)
                    continue
                try:
                    max_qty = int(raw_qty)
                except ValueError:
                    logger.warning(
                        "Skipping row with non-numeric MAX_QTY=%s for %s/%s",
                        raw_qty, sym, exch,
                    )
                    continue
                if max_qty <= 0:
                    logger.warning(
                        "Skipping row with non-positive MAX_QTY=%d for %s/%s",
                        max_qty, sym, exch,
                    )
                    continue

                self._write_limit(sym, exch, max_qty)
                loaded += 1

        logger.info("Loaded %d freeze limits from %s", loaded, csv_path)
        return loaded

    def all_limits(self) -> list[dict]:
        """Return all configured freeze limits as a list of dicts.

        Returns:
            List of ``{symbol, exchange, max_qty}`` dicts, sorted by symbol.
        """
        return [
            {"symbol": sym, "exchange": exch, "max_qty": qty}
            for (sym, exch), qty in sorted(self._limits.items())
        ]

    def recent_blocks(self, limit: int = 50) -> list[dict]:
        """Return the most recent blocked orders.

        Queries DuckDB for persistence across restarts.

        Args:
            limit: Maximum number of records to return.

        Returns:
            List of block records as dicts, most recent first.
        """
        rows = self._db.execute(
            """
            SELECT symbol, exchange, quantity, limit_val, blocked_at
            FROM blocked_orders
            ORDER BY blocked_at DESC
            LIMIT ?
            """,
            [limit],
        ).fetchall()
        return [
            {
                "symbol": r[0],
                "exchange": r[1],
                "quantity": r[2],
                "limit": r[3],
                "blocked_at": str(r[4]),
            }
            for r in rows
        ]

    # ------------------------------------------------------------------
    # Internal
    # ------------------------------------------------------------------

    def _write_limit(self, symbol: str, exchange: str, max_qty: int) -> None:
        """Upsert a limit into DuckDB and update the in-memory cache.

        Args:
            symbol: Uppercase symbol.
            exchange: Uppercase exchange.
            max_qty: Freeze limit value.
        """
        self._db.execute(
            """
            INSERT INTO freeze_limits (symbol, exchange, max_qty, updated_at)
            VALUES (?, ?, ?, NOW())
            ON CONFLICT (symbol, exchange) DO UPDATE SET
                max_qty    = excluded.max_qty,
                updated_at = excluded.updated_at
            """,
            [symbol, exchange, max_qty],
        )
        self._limits[(symbol, exchange)] = max_qty

    def _record_block(
        self,
        symbol: str,
        exchange: str,
        quantity: int,
        limit: int,
    ) -> None:
        """Record a blocked order in memory and DuckDB.

        Args:
            symbol: Uppercase symbol.
            exchange: Uppercase exchange.
            quantity: Quantity that was blocked.
            limit: The freeze limit that was violated.
        """
        blocked = BlockedOrder(
            symbol=symbol,
            exchange=exchange,
            quantity=quantity,
            limit=limit,
        )
        # Cap in-memory list
        self._blocked.append(blocked)
        if len(self._blocked) > self._MAX_BLOCKS_MEMORY:
            self._blocked = self._blocked[-self._MAX_BLOCKS_MEMORY :]

        self._db.execute(
            """
            INSERT INTO blocked_orders (symbol, exchange, quantity, limit_val, blocked_at)
            VALUES (?, ?, ?, ?, NOW())
            """,
            [symbol, exchange, quantity, limit],
        )
