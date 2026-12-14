"""Broker field mappings, answered by the Rust core through ``flinttrade_native``.

Each adapter's code tables (exchange segments, sides, products, order types,
validities, statuses, error kinds) live in ``flinttrade_core::brokers``. This
module only converts: it asks ``flinttrade_native.broker_map`` and turns a
refusal into :class:`BrokerValueRefused`, which carries the stable code.

A value the Rust tables do not know is refused, never guessed or passed
through. A blank value read from a broker answer stays blank: it is an absent
field, not a value to map.

``outbound_table`` builds the FlintTrade-code to broker-code dictionary an
adapter used to write by hand, from the Rust answers, so payload builders keep
their dictionary lookups (and their ``KeyError`` for an unsupported code).
"""

from __future__ import annotations

from collections.abc import Callable, Iterable
from decimal import Decimal, InvalidOperation

import flinttrade_native

from flinttrade_core.exceptions import (
    AuthError,
    BrokerError,
    BrokerInternal,
    BrokerTimeout,
    CredentialsInvalid,
    DataError,
    InsufficientFunds,
    InvalidPrice,
    InvalidQuantity,
    InvalidSymbol,
    MarketClosed,
    NetworkError,
    OrderError,
    OrderRejectedByBroker,
    RateLimitError,
    SessionExpired,
)

EXCHANGES = (
    "NSE",
    "BSE",
    "NFO",
    "BFO",
    "MCX",
    "CDS",
    "BCD",
    "NCDEX",
    "NCO",
    "NSE_INDEX",
    "BSE_INDEX",
    "MCX_INDEX",
    "GLOBAL_INDEX",
    "CRYPTO",
)
SIDES = ("BUY", "SELL")
PRODUCTS = ("MIS", "CNC", "NRML", "MTF")
ORDER_TYPES = ("MARKET", "LIMIT", "SL", "SL-M")
VALIDITIES = ("DAY", "IOC", "GTT")

# The Rust error kind -> the exception class callers already catch.
ERROR_CLASSES: dict[str, type[BrokerError]] = {
    "rate_limited": RateLimitError,
    "session_expired": SessionExpired,
    "auth_failed": AuthError,
    "credentials_invalid": CredentialsInvalid,
    "insufficient_funds": InsufficientFunds,
    "invalid_quantity": InvalidQuantity,
    "invalid_price": InvalidPrice,
    "invalid_symbol": InvalidSymbol,
    "order_rejected": OrderRejectedByBroker,
    "market_closed": MarketClosed,
    "order_invalid": OrderError,
    "data_error": DataError,
    "timeout": BrokerTimeout,
    "network": NetworkError,
    "broker_internal": BrokerInternal,
    "unclassified": BrokerError,
}


class BrokerValueRefused(DataError):
    """A broker or FlintTrade value the Rust mapping does not accept.

    ``code`` is the stable refusal code (``unknown_product``,
    ``unsupported_exchange`` ...), ``broker`` the adapter and ``value`` the
    value that was refused.
    """

    def __init__(self, code: str, broker: str, value: str) -> None:
        self.code = code
        self.broker = broker
        self.value = value
        super().__init__(f"{broker}: {code} ({value!r})")


def mapped(broker: str, op: str, *args: object) -> list[str]:
    """Every part of the Rust answer for ``op``; raises :class:`BrokerValueRefused`."""
    try:
        return list(flinttrade_native.broker_map(broker, op, [str(arg) for arg in args]))
    except ValueError as error:
        parts = [str(part) for part in error.args]
        code = parts[0] if parts else "refused"
        value = parts[2] if len(parts) > 2 else " ".join(str(arg) for arg in args)
        raise BrokerValueRefused(code, broker, value) from None


def mapped_one(broker: str, op: str, *args: object) -> str:
    """The single answer for ``op``; raises :class:`BrokerValueRefused`."""
    return mapped(broker, op, *args)[0]


def read_value(broker: str, op: str, value: object, *more: object) -> str:
    """Map a value read from a broker answer. Blank stays blank."""
    text = "" if value is None else str(value)
    if not text.strip():
        return ""
    return mapped_one(broker, op, text, *more)


def accepts(broker: str, op: str, *args: object) -> bool:
    """Whether the Rust mapping accepts ``args`` for ``op``."""
    try:
        mapped(broker, op, *args)
    except BrokerValueRefused:
        return False
    return True


def outbound_table(
    broker: str,
    op: str,
    codes: Iterable[str],
    *,
    key: Callable[[str], str] = lambda code: code,
) -> dict[str, str]:
    """FlintTrade code -> broker code for every code the Rust mapping accepts."""
    table: dict[str, str] = {}
    for code in codes:
        try:
            table[key(code)] = mapped_one(broker, op, code)
        except BrokerValueRefused:
            continue
    return table


def status(broker: str, raw: object, quantity: object = 0, filled_quantity: object = 0) -> str:
    """The broker's own documented status, as a FlintTrade order status."""
    return mapped_one(broker, "order_status", raw, _quantity(quantity), _quantity(filled_quantity))


def _quantity(value: object) -> str:
    """A quantity as plain decimal text; unreadable counts as no evidence (0)."""
    try:
        number = Decimal(str(value if value not in (None, "") else 0))
    except InvalidOperation:
        return "0"
    return format(number, "f") if number.is_finite() else "0"


def error_class(kind: str) -> type[BrokerError]:
    """The exception class for a Rust error kind."""
    return ERROR_CLASSES.get(kind, BrokerError)
