"""Shared Indian statutory charges, worked out by ``flinttrade_native``.

One table, ``data/indian_charges.json``, feeds the backtest calculator,
Practice fills, the terminal charges calculator and mirror cost metadata.
Every rate has an exchange and an effective-from date. The Rust core
(``flinttrade_core::orders::charges``) embeds the same file and does the
maths; this module only converts between its decimal strings and
:class:`~decimal.Decimal`.

Each component is rounded to the paisa with half-up rounding before GST is
applied to the rounded brokerage, exchange charge and SEBI fee. STT is
rounded per fill.

An input the table cannot price raises :class:`ChargesRefused` with a stable
code instead of falling back to another exchange's rates: an exchange with no
rates (CDS and other currency segments), an index segment, a derivatives
symbol that spells neither an option nor a future, a product other than MIS,
CNC, NRML or MTF, or a component with no rate in force.

Brokerage is not a statutory rate and is not in the table. Lot sizes are not
in the table either; callers read them from the instrument master.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from datetime import date, datetime
from decimal import Decimal
from pathlib import Path
from typing import Any

import flinttrade_native._native as native

from flinttrade_core.market_timezone import IST

_TABLE_PATH = Path(__file__).parent / "data" / "indian_charges.json"


class ChargesRefused(ValueError):
    """The table cannot price this input. ``code`` is the stable reason."""

    def __init__(self, code: str) -> None:
        super().__init__(code)
        self.code = code


@dataclass(frozen=True)
class ChargeRate:
    """One effective-dated statutory rate."""

    exchange: str
    segment: str
    component: str
    side: str
    basis: str
    rate: Decimal
    per_contract_inr: Decimal
    effective_from: date
    effective_to: date | None
    citation: str


@dataclass(frozen=True)
class ChargeBreakdown:
    """Paisa-rounded charges for one fill. Brokerage is zero unless supplied."""

    stt: Decimal
    exchange_charges: Decimal
    exchange_label: str
    sebi_fee: Decimal
    stamp_duty: Decimal
    gst: Decimal
    brokerage: Decimal
    total: Decimal

    def as_floats(self) -> dict[str, float | str]:
        """JSON-friendly view used by Practice fills."""
        return {
            "stt": float(self.stt),
            "exchange_charges": float(self.exchange_charges),
            "exchange_label": self.exchange_label,
            "sebi_fee": float(self.sebi_fee),
            "stamp_duty": float(self.stamp_duty),
            "gst": float(self.gst),
            "brokerage": float(self.brokerage),
            "total": float(self.total),
        }


def _today() -> date:
    return datetime.now(IST).date()


def _call(function: Callable[..., Any], *args: Any, **kwargs: Any) -> Any:
    try:
        return function(*args, **kwargs)
    except ValueError as error:
        raise ChargesRefused(str(error.args[0])) from None


def _rate(raw: dict[str, str | None]) -> ChargeRate:
    effective_to = raw["effective_to"]
    return ChargeRate(
        exchange=str(raw["exchange"]),
        segment=str(raw["segment"]),
        component=str(raw["component"]),
        side=str(raw["side"]),
        basis=str(raw["basis"]),
        rate=Decimal(str(raw["rate"])),
        per_contract_inr=Decimal(str(raw["per_contract_inr"])),
        effective_from=date.fromisoformat(str(raw["effective_from"])),
        effective_to=date.fromisoformat(effective_to) if effective_to else None,
        citation=str(raw["citation"]),
    )


def _breakdown(raw: dict[str, str]) -> ChargeBreakdown:
    return ChargeBreakdown(
        stt=Decimal(raw["stt"]),
        exchange_charges=Decimal(raw["exchange_charges"]),
        exchange_label=f"{raw['exchange']} transaction",
        sebi_fee=Decimal(raw["sebi_fee"]),
        stamp_duty=Decimal(raw["stamp_duty"]),
        gst=Decimal(raw["gst"]),
        brokerage=Decimal(raw["brokerage"]),
        total=Decimal(raw["total"]),
    )


def load_rates() -> tuple[ChargeRate, ...]:
    """Return every row of the shared table, in table order."""
    return tuple(_rate(raw) for raw in _call(native.charges_rates))


def table_path() -> Path:
    """Absolute path of the shared JSON table."""
    return _TABLE_PATH


def lookup_rate(
    exchange: str,
    segment: str,
    component: str,
    side: str,
    on: date,
) -> ChargeRate | None:
    """Return the rate in force on ``on``, or ``None`` when the table has none.

    An exact exchange and segment beat an ``ANY`` / ``any`` row. A date before
    the first matching row uses that earliest row.
    """
    raw = _call(
        native.charges_rate,
        exchange.strip().upper(),
        segment.strip().lower(),
        component.strip().lower(),
        side.strip().lower(),
        on.isoformat(),
    )
    return None if raw is None else _rate(raw)


def rate_fraction(
    exchange: str,
    segment: str,
    component: str,
    side: str,
    on: date | None = None,
) -> Decimal:
    """Return the fractional rate, or zero when the table has no row."""
    row = lookup_rate(exchange, segment, component, side, on or _today())
    return row.rate if row is not None else Decimal(0)


def calculate_leg(
    *,
    exchange: str,
    segment: str,
    trade_value: Decimal,
    is_buy: bool,
    on: date | None = None,
    brokerage: Decimal = Decimal(0),
    contracts: int = 0,
) -> ChargeBreakdown:
    """Calculate one fill's estimated statutory charges.

    ``exchange`` and ``segment`` are a rate key from :func:`classify_fill`.
    ``brokerage`` is included only when the caller has a configured broker
    rate. Practice passes zero and does not label the result as brokerage.
    """
    raw = _call(
        native.charges_leg,
        exchange.strip().upper(),
        segment.strip().lower(),
        str(Decimal(trade_value)),
        "BUY" if is_buy else "SELL",
        (on or _today()).isoformat(),
        brokerage=str(Decimal(brokerage)),
        contracts=int(contracts),
    )
    return _breakdown(raw)


def option_exercise_stt(
    *,
    segment: str,
    settlement_value: Decimal,
    on: date | None = None,
) -> Decimal:
    """STT the buyer pays when an option is exercised, on its settlement value.

    This is not charged on an ordinary buy or sell of premium.
    """
    return Decimal(
        _call(
            native.charges_exercise_stt,
            segment.strip().lower(),
            str(Decimal(settlement_value)),
            (on or _today()).isoformat(),
        )
    )


def break_even_points(
    *,
    statutory_round_trip: Decimal,
    spread: Decimal,
    brokerage: Decimal,
    lot_size: int,
) -> Decimal:
    """Points needed to cover statutory charges, the spread and brokerage.

    ``lot_size`` is the contract multiplier from the instrument master.
    """
    if lot_size <= 0:
        raise ValueError("lot size must be a positive contract multiplier from the instrument master")
    return Decimal(
        _call(
            native.charges_break_even,
            str(Decimal(statutory_round_trip)),
            str(Decimal(spread)),
            str(Decimal(brokerage)),
            int(lot_size),
        )
    )


def round_trip(
    *,
    exchange: str,
    segment: str,
    buy_value: Decimal,
    sell_value: Decimal,
    on: date | None = None,
    brokerage_per_leg: Decimal = Decimal(0),
    contracts: int = 0,
) -> tuple[ChargeBreakdown, ChargeBreakdown]:
    """Charges for a buy leg and the matching sell leg."""
    buy, sell = (
        calculate_leg(
            exchange=exchange,
            segment=segment,
            trade_value=value,
            is_buy=is_buy,
            on=on,
            brokerage=brokerage_per_leg,
            contracts=contracts,
        )
        for value, is_buy in ((buy_value, True), (sell_value, False))
    )
    return buy, sell


def estimate_practice_fill(
    *,
    symbol: str,
    exchange: str,
    product: str,
    action: str,
    quantity: int,
    price: Decimal | float | str,
    on: date | None = None,
) -> ChargeBreakdown:
    """Estimated statutory charges for one Practice fill.

    Turnover is price times quantity, which the caller already took from the
    instrument master or the order. Raises :class:`ChargesRefused` when the
    table cannot price the fill.
    """
    raw = _call(
        native.charges_practice_fill,
        symbol,
        exchange,
        product,
        action.strip().upper(),
        int(quantity),
        str(Decimal(str(price))),
        (on or _today()).isoformat(),
    )
    return _breakdown(raw)


def classify_fill(symbol: str, exchange: str, product: str = "MIS") -> tuple[str, str]:
    """Map a broker symbol to ``(rate exchange, segment)``.

    Raises :class:`ChargesRefused` when the table has no rates for it.
    """
    rate_exchange, segment = _call(native.charges_classify_fill, symbol, exchange, product)
    return str(rate_exchange), str(segment)


def statutory_mirror_defaults(on: date | None = None) -> dict[str, float]:
    """Statutory mirror fields generated from the shared table."""
    traded_on = on or _today()

    def frac(exchange: str, segment: str, component: str, side: str) -> float:
        return float(rate_fraction(exchange, segment, component, side, traded_on))

    sebi = rate_fraction("ANY", "any", "sebi", "buy", traded_on)
    return {
        "stt_futures_sell": frac("NSE", "equity_futures", "stt", "sell"),
        "stt_options_sell": frac("NSE", "equity_options", "stt", "sell"),
        "exchange_charge_futures": frac("NSE", "equity_futures", "exchange_transaction", "buy"),
        "exchange_charge_options": frac("NSE", "equity_options", "exchange_transaction", "buy"),
        "exchange_charge_futures_bse": frac("BSE", "equity_futures", "exchange_transaction", "buy"),
        "exchange_charge_sensex_options": frac("BSE", "sensex_options", "exchange_transaction", "buy"),
        "exchange_charge_bse_stock_options": frac("BSE", "equity_options", "exchange_transaction", "buy"),
        "gst_rate": frac("ANY", "any", "gst", "buy"),
        "sebi_charge_per_crore": float(sebi * Decimal(10_000_000)),
        "stamp_duty_buy_futures": frac("ANY", "equity_futures", "stamp_duty", "buy"),
        "stamp_duty_buy_options": frac("ANY", "equity_options", "stamp_duty", "buy"),
    }
