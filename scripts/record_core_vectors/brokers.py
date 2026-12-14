"""Record golden vectors for flinttrade-core's broker field mappings.

Every case runs today's Python adapter mapping and writes what it answered to
``crates/core/tests/vectors/brokers/<broker>.json`` beside what the Rust port
answers (``expected``). The two agree unless a case names a row of the
Known-failures register in docs/RUST.md: there the Rust version fails closed
or follows the broker's own documented vocabulary instead.

A refusal is any of: an exception, ``None``, or the ``UNKNOWN`` status. The
Rust port answers a refusal with a stable error code, recorded as
``{"error": code}``.

Run from the repository root, then commit the JSON:

    uv run python scripts/record_core_vectors/brokers.py

``--check`` compares the recorded files with a fresh recording and exits 1 on
any difference, without writing.
"""

from __future__ import annotations

import json
import sys
from collections.abc import Callable, Iterable
from decimal import Decimal
from pathlib import Path
from types import SimpleNamespace
from typing import Any

from flinttrade_gateway import reconciliation
from flinttrade_gateway.brokers import (
    delta_mapping as delta,
    dhan_mapping as dhan,
    groww_mapping as groww,
    indmoney_mapping as indmoney,
    kotakneo_mapping as kotak,
    kotakneo_order_mapping as kotak_orders,
    upstox_mapping as upstox,
)

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers"
RECORDER = "scripts/record_core_vectors/brokers.py"

EXCHANGES = [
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
]
SIDES = ["BUY", "SELL"]
PRODUCTS = ["MIS", "CNC", "NRML", "MTF"]
ORDER_TYPES = ["MARKET", "LIMIT", "SL", "SL-M"]
VALIDITIES = ["DAY", "IOC", "GTT"]

# Python exception class -> the Rust BrokerErrorKind code.
ERROR_KINDS = {
    "RateLimitError": "rate_limited",
    "SessionExpired": "session_expired",
    "AuthError": "auth_failed",
    "CredentialsInvalid": "credentials_invalid",
    "InsufficientFunds": "insufficient_funds",
    "InvalidQuantity": "invalid_quantity",
    "InvalidPrice": "invalid_price",
    "InvalidSymbol": "invalid_symbol",
    "OrderRejectedByBroker": "order_rejected",
    "MarketClosed": "market_closed",
    "OrderError": "order_invalid",
    "DataError": "data_error",
    "BrokerTimeout": "timeout",
    "NetworkError": "network",
    "BrokerInternal": "broker_internal",
    "BrokerError": "unclassified",
}

# The error code the Rust port answers when it refuses each operation.
REFUSALS = {
    "to_exchange": "unsupported_exchange",
    "to_order_exchange": "unsupported_exchange",
    "to_scrip_code": "unsupported_exchange",
    "from_exchange": "unknown_exchange",
    "from_master_exchange": "unknown_exchange",
    "from_exchange_segment": "unknown_exchange",
    "from_scrip_code": "unknown_exchange",
    "from_instrument_key": "unknown_exchange",
    "to_side": "unknown_side",
    "from_side": "unknown_side",
    "to_product": "unsupported_product",
    "from_product": "unknown_product",
    "to_order_type": "unsupported_order_type",
    "from_order_type": "unknown_order_type",
    "to_validity": "unsupported_validity",
    "from_option_kind": "unknown_option_kind",
    "order_status": "unknown_status",
    "attempt_state": "unknown_status",
    "token": "bad_instrument",
    "symbol": "bad_instrument",
    "contracts": "bad_quantity",
    "option_expiry": "bad_instrument",
    "position_quantities": "inconsistent_accounting",
    "position_prices": "inconsistent_accounting",
    "exchange_symbol": "unsupported_exchange",
}

# Cases where the Rust port deliberately answers differently from today's
# Python: (broker, op, args) -> (expected, register key). Every key here has
# a row in docs/RUST.md's Known-failures register.
REGISTER = {
    "brokers-raw-passthrough": "A broker value the adapter does not know is passed through as if it were a FlintTrade code; Rust refuses it.",
    "dhan-index-segment": "Dhan IDX_I is read back as NSE_INDEX, also for BSE indices; Rust refuses IDX_I as ambiguous and reads indices from the scrip master's exchange and segment.",
    "dhan-statuses": "PART_TRADED and CONFIRM fall to UNKNOWN in the shared normaliser; Rust maps them to PARTIALLY_FILLED and TRIGGER_PENDING.",
    "dhan-option-kind-blank": "An unrecognised drvOptionType silently becomes blank (not an option); Rust refuses it.",
    "mtf-read-as-nrml": "Kotak Neo and Upstox read product MTF back as NRML; Rust reads MTF, which FlintTrade has.",
    "oms-open-pending": "Kotak Neo and Upstox 'open pending' falls to UNKNOWN; Rust maps it to OPEN, as the Kotak adapter's own active set does.",
    "indmoney-statuses": "INITIATED, QUEUED, PROCESSING, MODIFIED and SL-PENDING fall to UNKNOWN; Rust maps them to OPEN and TRIGGER_PENDING, as the adapter's own attempt states do.",
    "delta-order-type": "A Delta stop of any kind (take-profit included) or an unknown order type with a stop reads as SL; Rust accepts only stop_loss_order on a limit or market order.",
    "delta-symbol-prefix": "Any 'EXCHANGE:' prefix is stripped from a Delta symbol; Rust accepts only CRYPTO:.",
    "shared-status-aliases": "The shared status normaliser accepts every broker's aliases for every broker (Kotak 'partial', Upstox 'traded'); Rust accepts only each broker's own documented statuses.",
    "indmoney-scrip-prefix": "An unknown scrip-code prefix is passed through as the exchange; Rust refuses it.",
    "groww-undocumented-values": "Groww: the adapter also sends and reads MCX/COMMODITY, IOC, product MARGIN and the order-type spellings SL-M, SLM, STOP_LOSS_LIMIT and STOP_LOSS_MARKET; Groww's annexure documents only NSE/BSE, CASH/FNO, CNC/MIS/NRML, LIMIT/MARKET/SL/SL_M and DAY, and Rust refuses the rest.",
    "groww-blank-symbol": "Groww: a blank or padded trading symbol still makes a quote key (NSE_); Rust refuses it.",
    "groww-server-error": "Groww: an unclassified 5xx answer reads as a rejected order; Rust reads it as a broker failure, since the order may still stand.",
}

Probe = Callable[..., Any]


def _refused(reason: str) -> dict[str, str]:
    return {"refused": reason}


def _run(probe: Probe, args: list[str]) -> Any:
    try:
        value = probe(*args)
    except Exception as exc:  # noqa: BLE001 - every refusal is recorded by its class
        return _refused(type(exc).__name__)
    if value is None:
        return _refused("None")
    if value == "UNKNOWN":
        return _refused("UNKNOWN")
    if isinstance(value, tuple):
        return [str(part) for part in value]
    if isinstance(value, bool):
        return ["true" if value else "false"]
    return [str(value)]


def _status(raw: str, quantity: str, filled: str) -> str:
    return reconciliation.normalise_order_status(raw, quantity=float(quantity), filled_quantity=float(filled))


def _error_class(error: BaseException) -> str:
    return ERROR_KINDS[type(error).__name__]


class _ApiException(Exception):
    """Stands in for the Upstox SDK's ApiException (status plus raw body)."""

    def __init__(self, status: int, body: str) -> None:
        super().__init__(body)
        self.status = status
        self.body = body
        self.reason = ""


_ApiException.__name__ = "ApiException"


def _kotak_position(legs: list[str], amounts: list[str] | None = None, factors: list[str] | None = None) -> dict:
    row: dict[str, Any] = {"trdSym": "NIFTY", "exSeg": "nse_fo", "prod": "NRML"}
    row.update(zip(("cfBuyQty", "flBuyQty", "cfSellQty", "flSellQty"), legs, strict=True))
    if amounts is not None:
        row.update(zip(("cfBuyAmt", "buyAmt", "cfSellAmt", "sellAmt"), amounts, strict=True))
    if factors is not None:
        row.update(zip(("genNum", "genDen", "prcNum", "prcDen", "multiplier", "precision"), factors, strict=True))
    return kotak.from_kotak_position(row)


def _kotak_prices(*args: str) -> tuple[str, ...] | None:
    position = _kotak_position(list(args[:4]), list(args[4:8]), list(args[8:14]))
    if "average_price" not in position:
        return None
    return (position["average_price"], position["buy_avg"], position["sell_avg"], position["pnl"])


def _kotak_quantities(*legs: str) -> tuple[str, ...]:
    position = _kotak_position(list(legs))
    return (position["quantity"], position["buy_quantity"], position["sell_quantity"])


def _kotak_validity(validity: str, exchange: str) -> str:
    value = kotak_orders._enum(validity, kotak_orders._VALIDITIES, "validity")
    kotak_orders._validity_for_segment(kotak_orders._EXCHANGES.get(exchange), value)
    return value


def _delta_row(state: str, size: str, unfilled: str) -> dict:
    return delta.from_order({"id": 1, "state": state, "size": size, "unfilled_size": unfilled})


def _delta_status(state: str, size: str, unfilled: str) -> str:
    row = _delta_row(state, size, unfilled)
    return reconciliation.normalise_order_status(
        row["status"], quantity=float(size), filled_quantity=float(Decimal(size) - Decimal(unfilled))
    )


def _delta_order_type(price_type: str) -> tuple[str, str]:
    order = SimpleNamespace(
        symbol="BTCUSD",
        quantity="1",
        action="BUY",
        pricetype=price_type,
        price="100",
        trigger_price="90",
        variety="regular",
    )
    payload = delta.to_place_payload(order)
    return payload["order_type"], payload.get("stop_order_type", "")


def _upstox_error(status: str, code: str, message: str) -> str:
    body = json.dumps({"status": "error", "errors": [{"errorCode": code, "message": message}]})
    return ERROR_KINDS[type(upstox.map_upstox_error(_ApiException(int(status), body))).__name__]


def _indmoney_error(status: str, error_type: str, message: str) -> str:
    payload = {"status": "error", "message": message, "error_type": error_type}
    return _error_class(indmoney.map_error(int(status), payload))


def _delta_error(status: str, code: str, message: str) -> str:
    payload = {"success": False, "error": {"code": code, "message": message}}
    return _error_class(delta.map_error(int(status), payload))


def _groww_place(**fields: str) -> dict[str, Any]:
    order = SimpleNamespace(
        symbol="RELIANCE",
        quantity=1,
        validity="DAY",
        exchange="NSE",
        product="CNC",
        pricetype="MARKET",
        action="BUY",
        strategy="FTREF0001",
        price=0,
        trigger_price=0,
    )
    for name, value in fields.items():
        setattr(order, name, value)
    return groww.to_place_order_payload(order)


def _groww_read(**fields: str) -> dict[str, Any]:
    return groww.from_order({"order_status": "OPEN", **fields})


def _groww_status(raw: str, quantity: str, filled: str) -> str:
    return groww.from_order({"order_status": raw, "quantity": quantity, "filled_quantity": filled})["status"]


def _groww_error(status: str, message: str, endpoint: str) -> str:
    return _error_class(groww.map_error(int(status), {"message": message}, endpoint=endpoint))


def _dhan_rejection(code: str, message: str) -> str:
    reason = dhan.dhan_rejection_reason(code, message)
    return {None: "", dhan.STATIC_IP_REJECTED: "static_ip", dhan.STATIC_IP_OR_SEGMENT: "static_ip_or_segment"}[reason]


PROBES: dict[str, dict[str, Probe]] = {
    "dhan": {
        "to_exchange": dhan.to_dhan_segment,
        "from_exchange": lambda seg: dhan.SEGMENT_TO_EXCHANGE.get(seg, seg),
        "from_master_exchange": lambda ex, seg: dhan._SCRIP_EXCHANGE.get((ex, seg)),
        "to_side": lambda side: dhan.SIDE_MAP[side],
        "from_side": lambda value: dhan.from_dhan_order({"transactionType": value})["action"],
        "to_product": lambda product: dhan.PRODUCT_MAP[product],
        "from_product": lambda value: dhan.DHAN_TO_PRODUCT.get(value, value),
        "to_order_type": lambda order_type: dhan.ORDER_TYPE_MAP[dhan._norm_pricetype(order_type)],
        "from_order_type": lambda value: dhan.DHAN_TO_ORDER_TYPE.get(value, value),
        "to_validity": lambda validity: dhan.VALIDITY_MAP[validity],
        "from_option_kind": lambda value: dhan._option_contract_identity({"drvOptionType": value})[0],
        "order_status": _status,
        "index_security_id": lambda name: (dhan.INDEX_SECURITY_IDS.get(name) or ("",))[0],
        "rejection": _dhan_rejection,
    },
    "kotakneo": {
        "to_exchange": lambda exchange: kotak.EXCHANGE_TO_KOTAK[exchange],
        "to_order_exchange": lambda exchange: (
            kotak.EXCHANGE_TO_KOTAK[exchange] if exchange in kotak.ORDER_EXCHANGES else None
        ),
        "from_exchange": lambda seg: kotak._response_exchange({"exSeg": seg}, "exSeg"),
        "to_side": lambda side: kotak.SIDE_TO_KOTAK[side],
        "from_side": lambda value: kotak.KOTAK_TO_SIDE[value.upper()],
        "to_product": lambda product: kotak.PRODUCT_TO_KOTAK[product],
        "from_product": lambda value: kotak._response_product({"prod": value}),
        "to_order_type": lambda order_type: kotak.ORDER_TYPE_TO_KOTAK[order_type],
        "from_order_type": lambda value: kotak.KOTAK_TO_ORDER_TYPE[value.upper()],
        "to_validity": _kotak_validity,
        "order_status": _status,
        "attempt_state": kotak.kotak_attempt_state,
        "token": kotak.canonical_instrument_token,
        "is_index_name": kotak.is_index_name,
        "index_name": kotak.canonical_index_name,
        "position_quantities": _kotak_quantities,
        "position_prices": _kotak_prices,
    },
    "upstox": {
        "to_exchange": lambda exchange: upstox.EXCHANGE_TO_UPSTOX[exchange],
        "from_exchange": lambda seg: upstox._exchange_of_token(f"{seg}|1"),
        "from_instrument_key": lambda key: (upstox._exchange_of_token(key), key.split("|", 1)[1]),
        "to_side": lambda side: upstox.SIDE_TO_UPSTOX[side],
        "from_side": lambda value: upstox.from_upstox_order({"transaction_type": value})["action"],
        "to_product": lambda product: upstox.PRODUCT_TO_UPSTOX[product],
        "from_product": upstox._product_from_upstox,
        "to_order_type": lambda order_type: upstox.ORDER_TYPE_TO_UPSTOX[order_type],
        "from_order_type": lambda value: upstox.UPSTOX_TO_ORDER_TYPE.get(value, value),
        "to_validity": upstox._validated_validity,
        "order_status": _status,
        "error_kind": _upstox_error,
    },
    "indmoney": {
        "to_exchange": indmoney.to_exchange_segment,
        "from_exchange": lambda ex, seg: indmoney._response_exchange({"exchange": ex, "segment": seg}),
        "from_exchange_segment": lambda seg: indmoney._response_exchange_segment({"exchange_segment": seg}),
        "to_scrip_code": indmoney.to_scrip_code,
        "from_scrip_code": indmoney.from_scrip_code,
        "order_id_segment": lambda order_id: indmoney.segment_from_order_id(order_id) or "",
        "to_side": lambda side: indmoney.SIDE_MAP[side],
        "to_product": lambda product: indmoney.PRODUCT_MAP[product],
        "from_product": indmoney._response_product,
        "to_order_type": lambda order_type: indmoney.ORDER_TYPE_MAP[indmoney._norm_pricetype(order_type)],
        "to_validity": lambda validity: indmoney.VALIDITY_MAP[validity],
        "order_status": _status,
        "attempt_state": indmoney.indmoney_attempt_state,
        "error_kind": _indmoney_error,
    },
    "deltaexchange": {
        "to_side": delta._side,
        "from_side": lambda value: delta.from_order({"id": 1, "side": value})["action"],
        "to_order_type": _delta_order_type,
        "from_order_type": lambda order_type, stop: delta._price_type(
            {"order_type": order_type, "stop_order_type": stop or None}
        ),
        "to_validity": delta.time_in_force,
        "order_status": _delta_status,
        "attempt_state": lambda state, size, unfilled: _delta_row(state, size, unfilled)["attempt_state"],
        "symbol": delta.product_symbol,
        "contracts": lambda text, signed, positive: delta.contract_evidence(
            text, signed=signed == "true", positive=positive == "true"
        ),
        "option_expiry": delta.option_expiry,
        "error_kind": _delta_error,
    },
    "groww": {
        "to_exchange": groww.exchange_segment,
        "from_exchange": lambda ex, seg: _groww_read(exchange=ex, segment=seg)["exchange"],
        "exchange_symbol": groww.groww_exchange_symbol,
        "to_side": lambda side: _groww_place(action=side)["transaction_type"],
        "from_side": lambda value: _groww_read(transaction_type=value)["action"],
        "to_product": lambda product: _groww_place(product=product)["product"],
        "from_product": lambda value: _groww_read(product=value)["product"],
        "to_order_type": lambda order_type: _groww_place(pricetype=order_type, price=100, trigger_price=99)[
            "order_type"
        ],
        "from_order_type": lambda value: _groww_read(order_type=value)["order_type"],
        "to_validity": lambda validity: _groww_place(validity=validity)["validity"],
        "order_status": _groww_status,
        "error_kind": _groww_error,
    },
}


def _status_cases(names: Iterable[str]) -> list[list[str]]:
    cases = []
    for name in names:
        cases.append([name, "0", "0"])
        cases.append([name, "10", "4"])
    return cases


def _one(values: Iterable[str]) -> list[list[str]]:
    return [[value] for value in values]


_UNKNOWN = ["", "x", "UNKNOWN"]

DHAN_STATUSES = [
    "TRANSIT",
    "PENDING",
    "CONFIRM",
    "TRIGGERED",
    "PART_TRADED",
    "TRADED",
    "CANCEL_PENDING",
    "CANCELLED",
    "REJECTED",
    "EXPIRED",
    "CLOSED",
    "traded",
    " Pending ",
    "MODIFIED",
    "NEW_STATUS",
]
OMS_STATUSES = [
    "open",
    "pending",
    "open pending",
    "put order req received",
    "validation pending",
    "after market order req received",
    "amo req received",
    "trigger pending",
    "modify pending",
    "modify validation pending",
    "cancel pending",
    "cancel requested",
    "complete",
    "traded",
    "cancelled",
    "rejected",
    " Open ",
    "OPEN",
    "COMPLETE",
    "not modified",
    "modified",
    "partial",
]
UPSTOX_STATUSES = [
    "open",
    "open pending",
    "put order req received",
    "validation pending",
    "after market order req received",
    "trigger pending",
    "modify pending",
    "modify validation pending",
    "cancel pending",
    "complete",
    "completed",
    "filled",
    "cancelled",
    "canceled",
    "rejected",
    "not cancelled",
    "not modified",
    "modified",
    "traded",
]
INDMONEY_STATUSES = [
    "CREATED",
    "INITIATED",
    "QUEUED",
    "PROCESSING",
    "PENDING",
    "O-PENDING",
    "OPEN",
    "MODIFIED",
    "SL-PENDING",
    "TRIGGER_PENDING",
    "PARTIALLY FILLED",
    "PARTIALLY_EXECUTED",
    "SUCCESS",
    "EXECUTED",
    "CANCEL_PENDING",
    "CANCEL REQUESTED",
    "CANCELLATION_REQUESTED",
    "CANCELLATION PENDING",
    "CANCELLED",
    "PARTIALLY FILLED - CANCELLED",
    "EXPIRED",
    "PARTIALLY FILLED - EXPIRED",
    "FAILED",
    "REJECTED",
    "ABORTED",
    "FUTURE_STATE",
]
INDMONEY_ATTEMPTS = [
    "SUCCESS",
    "CANCELLED",
    "PARTIALLY FILLED - CANCELLED",
    "EXPIRED",
    "PARTIALLY FILLED - EXPIRED",
    "PARTIALLY FILLED",
    "INITIATED",
    "QUEUED",
    "PROCESSING",
    "O-PENDING",
    "SL-PENDING",
    "PENDING",
    "MODIFIED",
    "CANCEL_PENDING",
    "CANCEL_REQUESTED",
    "CANCEL PENDING",
    "CANCEL REQUESTED",
    "CANCEL-PENDING",
    "CANCEL-REQUESTED",
    "CANCELLATION_PENDING",
    "CANCELLATION_REQUESTED",
    "CANCELLATION PENDING",
    "CANCELLATION REQUESTED",
    "success",
    "FAILED",
    "OPEN",
    "",
]
KOTAK_ATTEMPTS = [
    "complete",
    "traded",
    "cancelled",
    "rejected",
    "open",
    "cancel_pending",
    "cancel_requested",
    " Open ",
    "open pending",
    "cancel pending",
    "pending",
    "",
]

GROWW_STATUSES = [
    "NEW",
    "ACKED",
    "APPROVED",
    "OPEN",
    "TRIGGER_PENDING",
    "MODIFICATION_REQUESTED",
    "CANCELLATION_REQUESTED",
    "EXECUTED",
    "COMPLETED",
    "DELIVERY_AWAITED",
    "CANCELLED",
    "REJECTED",
    "FAILED",
    "executed",
    " Open ",
    "trigger pending",
    "traded",
    "complete",
    "pending",
    "partial",
    "canceled",
    "expired",
    "closed",
    "triggered",
    "NEW_STATE",
    "NA",
]
GROWW_SYMBOLS = ["RELIANCE", "NIFTY", "M&M", "NIFTY25DEC24000CE", "", " RELIANCE"]
GROWW_ENDPOINTS = ["/v1/order/create", "/v1/live-data/quote", "/v1/historical/candle/range", "instrument.csv"]

ERROR_CASES = [
    ["401", "UDAPI100050", "Invalid token used to access API"],
    ["403", "", "Forbidden"],
    ["429", "", "Too many requests"],
    ["400", "", "Rate limit exceeded for this endpoint"],
    ["400", "UDAPI1004", "Insufficient funds in your account"],
    ["400", "", "Margin exceeds available limit"],
    ["400", "", "Quantity should be a multiple of lot size"],
    ["400", "", "Order size is too large"],
    ["400", "", "Price is outside the circuit limits"],
    ["400", "", "Invalid tick size for price"],
    ["400", "", "Invalid product symbol"],
    ["400", "", "Order rejected"],
    ["500", "", "Internal server error"],
    ["502", "", ""],
    ["302", "", "Moved"],
    ["400", "invalid_api_key", "Key not valid"],
    ["401", "SignatureExpired", "Signature has expired"],
    ["400", "TokenException", "Session expired"],
    ["400", "UserException", "User blocked"],
    ["400", "OrderException", "Required margin exceeds available margin"],
    ["400", "OrderException", "Order not allowed"],
    ["400", "InputException", "Bad input"],
    ["400", "RequestValidationException", "Missing field"],
    ["400", "DataException", "No data"],
    ["504", "GatewayTimeoutException", "Timed out"],
    ["503", "NetworkException", "Network down"],
    ["503", "ServiceUnavailableException", "Unavailable"],
    ["400", "GeneralException", "Something went wrong"],
    ["404", "", "Not found"],
]

KOTAK_POSITIONS = [
    ["0", "75", "0", "75", "0", "7500", "0", "7875", "1", "1", "1", "1", "1", "2"],
    ["50", "25", "0", "25", "5000.5", "2600", "0", "2700", "1", "1", "1", "1", "1", "2"],
    ["0", "10", "0", "0", "0", "1000.25", "0", "0", "1", "1", "1", "1", "1", "4"],
    ["0", "1", "0", "3", "0", "72000", "0", "219000", "1", "100", "1", "1", "10", "2"],
    ["0", "3", "0", "1", "0", "10", "0", "4", "1", "1", "1", "1", "1", "2"],
    ["0", "0", "0", "0", "0", "0", "0", "0", "1", "1", "1", "1", "1", "2"],
    ["0", "1", "0", "0", "0", "-5", "0", "0", "1", "1", "1", "1", "1", "2"],
    ["0", "0", "0", "0", "0", "5", "0", "0", "1", "1", "1", "1", "1", "2"],
    ["0", "1", "0", "0", "0", "5", "0", "0", "0", "1", "1", "1", "1", "2"],
    ["0", "1", "0", "0", "0", "5", "0", "0", "1", "1", "1", "1", "1", "9"],
    ["0", "1.5", "0", "0", "0", "5", "0", "0", "1", "1", "1", "1", "1", "2"],
]

CASES: dict[str, dict[str, list[list[str]]]] = {
    "dhan": {
        "to_exchange": _one(EXCHANGES),
        "from_exchange": _one(
            [
                "NSE_EQ",
                "BSE_EQ",
                "NSE_FNO",
                "BSE_FNO",
                "NSE_CURRENCY",
                "BSE_CURRENCY",
                "MCX_COMM",
                "IDX_I",
                "nse_eq",
                *_UNKNOWN,
            ]
        ),
        "from_master_exchange": [[ex, seg] for ex in ("NSE", "BSE", "MCX", "NCDEX") for seg in "EDCIM"],
        "to_side": _one(SIDES),
        "from_side": _one(["BUY", "SELL", "buy", "B", ""]),
        "to_product": _one(PRODUCTS),
        "from_product": _one(["INTRADAY", "CNC", "MARGIN", "MTF", "CO", "BO", "intraday", "MIS", *_UNKNOWN]),
        "to_order_type": _one(ORDER_TYPES),
        "from_order_type": _one(["MARKET", "LIMIT", "STOP_LOSS", "STOP_LOSS_MARKET", "SL", "SLM", *_UNKNOWN]),
        "to_validity": _one(VALIDITIES),
        "from_option_kind": _one(["CALL", "PUT", "CE", "PE", " call ", "", "XX", "FUT"]),
        "order_status": _status_cases(DHAN_STATUSES),
        "index_security_id": _one(
            ["NIFTY", "NIFTY 50", "BANKNIFTY", "BANK NIFTY", "FINNIFTY", "MIDCPNIFTY", "SENSEX", "BANKEX", "nifty", ""]
        ),
        "rejection": [
            ["DH-905", "Invalid IP"],
            ["DH-901", "Request from unregistered IPv4s"],
            ["dh-903", ""],
            ["DH-903", "segment not active"],
            ["DH-905", "bad input"],
            ["DH-905", "SHIP it"],
            ["DH-1001", "IP"],
            ["DH-90", "IP"],
            ["", "IP"],
        ],
    },
    "kotakneo": {
        "to_exchange": _one(EXCHANGES),
        "to_order_exchange": _one(EXCHANGES),
        "from_exchange": _one(
            ["nse_cm", "bse_cm", "nse_fo", "bse_fo", "cde_fo", "bcs-fo", "mcx_fo", "NSE_CM", "nse_index", *_UNKNOWN]
        ),
        "to_side": _one(SIDES),
        "from_side": _one(["B", "S", "b", "BUY", ""]),
        "to_product": _one(PRODUCTS),
        "from_product": _one(["MIS", "INTRADAY", "CO", "BO", "CNC", "NRML", "MTF", "nrml", *_UNKNOWN]),
        "to_order_type": _one(ORDER_TYPES),
        "from_order_type": _one(["MKT", "L", "SL", "SL-M", "mkt", "MARKET", "SLM", ""]),
        "to_validity": [[validity, exchange] for validity in VALIDITIES for exchange in ("NSE", "NFO", "MCX")],
        "order_status": _status_cases(OMS_STATUSES),
        "attempt_state": _one(KOTAK_ATTEMPTS),
        "token": _one(["11536", "1", "000", "0012", "12a", "", " 11536", "1" * 65, "1" * 64]),
        "is_index_name": _one(["NIFTY 50", "nifty bank", " SENSEX ", "INDIA VIX", "NIFTY", "RELIANCE"]),
        "index_name": _one(["NIFTY 50", "nifty bank", " sensex ", "Nifty Fin Service", "RELIANCE"]),
        "position_quantities": [
            ["0", "75", "0", "25"],
            ["50", "0", "0", "75"],
            ["0", "0", "0", "0"],
            ["0", "-1", "0", "0"],
            ["0", "1.5", "0", "0"],
        ],
        "position_prices": KOTAK_POSITIONS,
    },
    "upstox": {
        "to_exchange": _one(EXCHANGES),
        "from_exchange": _one(
            [
                "NSE_EQ",
                "BSE_EQ",
                "NSE_FO",
                "BSE_FO",
                "NCD_FO",
                "BCD_FO",
                "MCX_FO",
                "NSE_INDEX",
                "BSE_INDEX",
                "NSE_COM",
                *_UNKNOWN,
            ]
        ),
        "from_instrument_key": _one(
            ["NSE_EQ|INE848E01016", "NSE_FO|43919", "MCX_FO|253461", "NSE_INDEX|Nifty 50", "XX|1"]
        ),
        "to_side": _one(SIDES),
        "from_side": _one(["BUY", "SELL", "buy", ""]),
        "to_product": _one(PRODUCTS),
        "from_product": [
            [code, exchange]
            for code in ("I", "D", "MTF", "CO", "OCO", "d", "X", "")
            for exchange in ("NSE", "NFO", "MCX")
        ],
        "to_order_type": _one(ORDER_TYPES),
        "from_order_type": _one(["MARKET", "LIMIT", "SL", "SL-M", "SLM", "market", ""]),
        "to_validity": _one(VALIDITIES),
        "order_status": _status_cases(UPSTOX_STATUSES),
        "error_kind": ERROR_CASES,
    },
    "indmoney": {
        "to_exchange": _one(EXCHANGES),
        "from_exchange": [
            [ex, seg] for ex in ("NSE", "BSE", "nse", "MCX") for seg in ("EQUITY", "DERIVATIVE", "equity", "COMMODITY")
        ],
        "from_exchange_segment": _one(["NSE_EQ", "BSE_EQ", "NSE_FNO", "BSE_FNO", "nse_eq", "MCX_COMM", ""]),
        "to_scrip_code": [[exchange, "3045"] for exchange in EXCHANGES],
        "from_scrip_code": _one(
            ["NSE_3045", "BSE_500325", "NFO_35001", "BFO_1", "NIDX_26000", "BIDX_1", "nse_3045", "MCX_1"]
        ),
        "order_id_segment": _one(["DRV-123", "EQ-456", "GTT-789", "123", ""]),
        "to_side": _one(SIDES),
        "to_product": _one(PRODUCTS),
        "from_product": _one(["INTRADAY", "CNC", "MARGIN", "margin", "MTF", "MIS", ""]),
        "to_order_type": _one(ORDER_TYPES),
        "to_validity": _one(VALIDITIES),
        "order_status": _status_cases(INDMONEY_STATUSES),
        "attempt_state": _one(INDMONEY_ATTEMPTS),
        "error_kind": ERROR_CASES,
    },
    "deltaexchange": {
        "to_side": _one(SIDES),
        "from_side": _one(["buy", "sell", "BUY", "b", ""]),
        "to_order_type": _one(ORDER_TYPES),
        "from_order_type": [
            [order_type, stop]
            for order_type in ("limit_order", "market_order", "stop_order", "")
            for stop in ("", "stop_loss_order", "take_profit_order")
        ],
        "to_validity": _one(VALIDITIES),
        "order_status": [
            ["open", "10", "10"],
            ["open", "10", "6"],
            ["pending", "10", "10"],
            ["cancelled", "10", "4"],
            ["canceled", "10", "10"],
            ["closed", "10", "0"],
            ["closed", "10", "3"],
            ["Open", "10", "10"],
            ["filled", "10", "0"],
            ["", "10", "10"],
        ],
        "attempt_state": [
            ["open", "10", "10"],
            ["pending", "10", "10"],
            ["cancelled", "10", "4"],
            ["closed", "10", "0"],
            ["closed", "10", "3"],
            ["weird", "10", "10"],
        ],
        "symbol": _one(["BTCUSD", "CRYPTO:BTCUSD", " CRYPTO: ETHUSD ", "NSE:BTCUSD", "", "CRYPTO:"]),
        "contracts": [
            [text, signed, positive]
            for text in ("5", "0", "-5", "5.0", "", "+5")
            for signed, positive in (("false", "true"), ("true", "false"), ("false", "false"))
        ],
        "option_expiry": _one(["2026-03-07", "2025-12-31"]),
        "error_kind": ERROR_CASES,
    },
}

CASES["groww"] = {
    "to_exchange": _one(EXCHANGES),
    "from_exchange": [
        [ex, seg] for ex in ("NSE", "BSE", "nse", "MCX", "") for seg in ("CASH", "FNO", "fno", "COMMODITY", "")
    ],
    "exchange_symbol": [
        [exchange, symbol] for exchange in ("NSE", "BFO", "NSE_INDEX", "MCX", "CDS") for symbol in GROWW_SYMBOLS
    ],
    "to_side": _one(SIDES),
    "from_side": _one(["BUY", "SELL", "buy", "B", "", "x"]),
    "to_product": _one(PRODUCTS),
    "from_product": _one(["CNC", "MIS", "NRML", "nrml", "MARGIN", "margin", "MTF", "INTRADAY", *_UNKNOWN]),
    "to_order_type": _one(ORDER_TYPES),
    "from_order_type": _one(
        [
            "MARKET",
            "LIMIT",
            "SL",
            "SL_M",
            "sl_m",
            "market",
            "SL-M",
            "SLM",
            "STOP_LOSS_LIMIT",
            "STOP_LOSS_MARKET",
            "x",
            "",
        ]
    ),
    "to_validity": _one(VALIDITIES),
    "order_status": _status_cases(GROWW_STATUSES),
    "error_kind": [
        *[[status, message, GROWW_ENDPOINTS[0]] for status, _code, message in ERROR_CASES],
        *[
            [status, message, endpoint]
            for endpoint in GROWW_ENDPOINTS
            for status, message in (
                ("401", "Forbidden"),
                ("403", "Access denied"),
                ("403", "Authentication required"),
                ("401", "Token expired"),
                ("400", "Forbidden"),
            )
        ],
        ["400", "Market is closed", GROWW_ENDPOINTS[0]],
        ["400", "Outside market hours", GROWW_ENDPOINTS[0]],
        ["200", "Insufficient balance", GROWW_ENDPOINTS[0]],
        ["500", "Insufficient balance", GROWW_ENDPOINTS[0]],
        ["503", "Service unavailable", GROWW_ENDPOINTS[0]],
    ],
}

# The Rust port's answer where it deliberately differs from today's Python.
OVERRIDES: dict[tuple[str, str, tuple[str, ...]], tuple[Any, str]] = {}


def _override(broker: str, op: str, args: Iterable[str], expected: Any, key: str) -> None:
    assert key in REGISTER, key
    OVERRIDES[(broker, op, tuple(args))] = (expected, key)


def _err(code: str) -> dict[str, str]:
    return {"error": code}


# Raw values passed through by today's Python.
for _value in ("nse_eq", "", "x", "UNKNOWN"):
    _override("dhan", "from_exchange", [_value], _err("unknown_exchange"), "brokers-raw-passthrough")
_override("dhan", "from_exchange", ["IDX_I"], _err("ambiguous_exchange"), "dhan-index-segment")
for _value in ("buy", "B", ""):
    _override("dhan", "from_side", [_value], _err("unknown_side"), "brokers-raw-passthrough")
for _value in ("intraday", "MIS", "", "x", "UNKNOWN"):
    _override("dhan", "from_product", [_value], _err("unknown_product"), "brokers-raw-passthrough")
for _value in ("SL", "SLM", "", "x", "UNKNOWN"):
    _override("dhan", "from_order_type", [_value], _err("unknown_order_type"), "brokers-raw-passthrough")
for _value in ("XX", "FUT"):
    _override("dhan", "from_option_kind", [_value], _err("unknown_option_kind"), "dhan-option-kind-blank")
for _q, _f in (("0", "0"), ("10", "4")):
    _override("dhan", "order_status", ["PART_TRADED", _q, _f], ["PARTIALLY_FILLED"], "dhan-statuses")
_override("dhan", "order_status", ["CONFIRM", "0", "0"], ["TRIGGER_PENDING"], "dhan-statuses")
_override("dhan", "order_status", ["CONFIRM", "10", "4"], ["TRIGGER_PENDING"], "dhan-statuses")

_override("kotakneo", "from_product", ["MTF"], ["MTF"], "mtf-read-as-nrml")
for _broker in ("kotakneo", "upstox"):
    _override(_broker, "order_status", ["open pending", "0", "0"], ["OPEN"], "oms-open-pending")
    _override(_broker, "order_status", ["open pending", "10", "4"], ["PARTIALLY_FILLED"], "oms-open-pending")

for _value in ("NSE_COM", "", "x", "UNKNOWN"):
    _override("upstox", "from_exchange", [_value], _err("unknown_exchange"), "brokers-raw-passthrough")
_override("upstox", "from_instrument_key", ["XX|1"], _err("unknown_exchange"), "brokers-raw-passthrough")
for _value in ("buy", ""):
    _override("upstox", "from_side", [_value], _err("unknown_side"), "brokers-raw-passthrough")
for _exchange in ("NSE", "NFO", "MCX"):
    _override("upstox", "from_product", ["MTF", _exchange], ["MTF"], "mtf-read-as-nrml")
    for _value in ("X", ""):
        _override("upstox", "from_product", [_value, _exchange], _err("unknown_product"), "brokers-raw-passthrough")
for _value in ("SLM", "market", ""):
    _override("upstox", "from_order_type", [_value], _err("unknown_order_type"), "brokers-raw-passthrough")

for _name, _status_code in (
    ("INITIATED", "OPEN"),
    ("QUEUED", "OPEN"),
    ("PROCESSING", "OPEN"),
    ("MODIFIED", "OPEN"),
    ("SL-PENDING", "TRIGGER_PENDING"),
):
    _override("indmoney", "order_status", [_name, "0", "0"], [_status_code], "indmoney-statuses")
    _partial = "PARTIALLY_FILLED" if _status_code == "OPEN" else _status_code
    _override("indmoney", "order_status", [_name, "10", "4"], [_partial], "indmoney-statuses")
_override("indmoney", "from_scrip_code", ["MCX_1"], _err("unknown_exchange"), "indmoney-scrip-prefix")

for _value in ("BUY", "b", ""):
    _override("deltaexchange", "from_side", [_value], _err("unknown_side"), "brokers-raw-passthrough")
for _order_type in ("limit_order", "market_order"):
    _override(
        "deltaexchange",
        "from_order_type",
        [_order_type, "take_profit_order"],
        _err("unsupported_order_type"),
        "delta-order-type",
    )
for _stop in ("stop_loss_order", "take_profit_order"):
    for _order_type in ("stop_order", ""):
        _override(
            "deltaexchange", "from_order_type", [_order_type, _stop], _err("unknown_order_type"), "delta-order-type"
        )
for _q, _f in (("0", "0"), ("10", "4")):
    _override("kotakneo", "order_status", ["partial", _q, _f], _err("unknown_status"), "shared-status-aliases")
    _override("upstox", "order_status", ["traded", _q, _f], _err("unknown_status"), "shared-status-aliases")
_override("deltaexchange", "symbol", ["NSE:BTCUSD"], _err("bad_instrument"), "delta-symbol-prefix")

_GROWW_UNDOCUMENTED = "groww-undocumented-values"
_override("groww", "to_exchange", ["MCX"], _err("unsupported_exchange"), _GROWW_UNDOCUMENTED)
for _symbol in GROWW_SYMBOLS:
    _override("groww", "exchange_symbol", ["MCX", _symbol], _err("unsupported_exchange"), _GROWW_UNDOCUMENTED)
for _exchange in ("NSE", "BFO", "NSE_INDEX"):
    for _symbol in ("", " RELIANCE"):
        _override("groww", "exchange_symbol", [_exchange, _symbol], _err("bad_instrument"), "groww-blank-symbol")
_override("groww", "from_exchange", ["MCX", "COMMODITY"], _err("unknown_exchange"), _GROWW_UNDOCUMENTED)
for _value in ("B", "x"):
    _override("groww", "from_side", [_value], _err("unknown_side"), "brokers-raw-passthrough")
for _value in ("MARGIN", "margin"):
    _override("groww", "from_product", [_value], _err("unknown_product"), _GROWW_UNDOCUMENTED)
for _value in ("SL-M", "SLM", "STOP_LOSS_LIMIT", "STOP_LOSS_MARKET"):
    _override("groww", "from_order_type", [_value], _err("unknown_order_type"), _GROWW_UNDOCUMENTED)
_override("groww", "to_validity", ["IOC"], _err("unsupported_validity"), _GROWW_UNDOCUMENTED)
for _name in ("traded", "complete", "pending", "partial", "canceled", "expired", "closed", "triggered"):
    for _q, _f in (("0", "0"), ("10", "4")):
        _override("groww", "order_status", [_name, _q, _f], _err("unknown_status"), "shared-status-aliases")
for _status, _message in (
    ("500", "Internal server error"),
    ("502", ""),
    ("504", "Timed out"),
    ("503", "Network down"),
    ("503", "Unavailable"),
    ("503", "Service unavailable"),
):
    _override("groww", "error_kind", [_status, _message, GROWW_ENDPOINTS[0]], ["broker_internal"], "groww-server-error")


# Where both refuse but the Rust port names a more precise reason.
REFUSAL_CODES: dict[tuple[str, str, tuple[str, ...]], str] = {
    ("deltaexchange", "order_status", ("closed", "10", "3")): "ambiguous_status",
    ("deltaexchange", "attempt_state", ("closed", "10", "3")): "ambiguous_status",
}


def _expected(broker: str, op: str, args: list[str], python: Any) -> tuple[Any, str | None]:
    key = (broker, op, tuple(args))
    if key in OVERRIDES:
        return OVERRIDES[key]
    if isinstance(python, dict):
        return _err(REFUSAL_CODES.get(key, REFUSALS[op])), None
    return python, None


def record() -> dict[str, dict[str, Any]]:
    files: dict[str, dict[str, Any]] = {}
    for broker, ops in CASES.items():
        cases = []
        for op, arg_lists in ops.items():
            probe = PROBES[broker][op]
            for args in arg_lists:
                python = _run(probe, args)
                expected, register = _expected(broker, op, args, python)
                case: dict[str, Any] = {"op": op, "args": args, "python": python, "expected": expected}
                if register:
                    case["register"] = register
                cases.append(case)
        files[broker] = {
            "broker": broker,
            "recorder": RECORDER,
            "register": {key: REGISTER[key] for key in sorted({c["register"] for c in cases if "register" in c})},
            "cases": cases,
        }
    unused = set(OVERRIDES) - {
        (broker, case["op"], tuple(case["args"])) for broker, data in files.items() for case in data["cases"]
    }
    assert not unused, f"overrides for cases that were not recorded: {sorted(unused)}"
    return files


def _text(data: dict[str, Any]) -> str:
    return json.dumps(data, indent=1, ensure_ascii=False) + "\n"


def main(argv: list[str]) -> int:
    files = record()
    if "--check" in argv:
        stale = [name for name, data in files.items() if (OUT / f"{name}.json").read_text("utf-8") != _text(data)]
        if stale:
            print(f"broker vectors are stale: {', '.join(stale)}", file=sys.stderr)
            return 1
        return 0
    OUT.mkdir(parents=True, exist_ok=True)
    for name, data in files.items():
        (OUT / f"{name}.json").write_text(_text(data), encoding="utf-8")
    print(f"wrote {sum(len(d['cases']) for d in files.values())} cases for {len(files)} brokers to {OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
