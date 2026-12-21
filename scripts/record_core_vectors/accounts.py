"""Record golden vectors for flinttrade-core's account rules.

``flinttrade_core::accounts`` holds the decision rules of the Python account
service (``packages/services/ditto``): which accounts take part, how a source
order is sized for each target, the source position rows and their changes,
a mirror session's start checks, target admission and verdicts, the risk
snapshot rows, the per-account risk book and trailing stop-losses. This
script drives the real Python on made-up inputs, with stand-ins for the
broker reads, the router and the watcher thread, and writes
``crates/core/tests/vectors/accounts/``:

    accounts.json    which accounts are enabled, in a group or the master,
                     and finding one (``AccountManager`` on ``:memory:``)
    allocation.json  ``compute_allocation`` and
                     ``compute_multiplier_allocation``
    plans.json       ``PositionMirror.execute``'s sizing and skips (no router,
                     so nothing is sent) and its live-only mode check
    positions.json   position rows, position-book answers and the changes
                     between snapshots
    sessions.json    ``DittoRuntime``: start checks, source deltas, target
                     admission and the verdict after each mirrored order
    admission.json   one target's daily-loss admission
    snapshot.json    ``DittoRuntime.risk_snapshot`` rows and totals
    risk.json        ``RiskManager`` step sequences
    trailing.json    ``TrailingSLManager`` sequences, ``calculate_trailing_sl``
                     with bars, and the ATR and Supertrend series

Python multiplies and divides floats where the Rust works in exact decimals.
Each case where the float answer and the exact one differ carries the
register entry ``accounts-exact`` and the exact answer under ``rust``. A few
inputs Python reads and Rust refuses carry ``accounts-plain-values``.

The recorder only reads Python and may be run again at any time::

    PYTHONPATH=... python scripts/record_core_vectors/accounts.py
"""

from __future__ import annotations

import json
import logging
import math
import random
from contextlib import contextmanager
from decimal import ROUND_DOWN, ROUND_HALF_EVEN, Decimal, localcontext
from pathlib import Path
from typing import Any

import flinttrade_ditto.mirror as mirror_module
import flinttrade_ditto.runtime as runtime_module
from flinttrade_core.models import Order
from flinttrade_ditto.account_manager import AccountManager, AmbiguousCopyAccountError, BrokerAccount
from flinttrade_ditto.mirror import (
    AllocationMode,
    MirrorConfig,
    MirrorOrderResult,
    MirrorResult,
    PositionMirror,
    PositionWatcher,
    compute_allocation,
    compute_multiplier_allocation,
    normalise_position_row,
)
from flinttrade_ditto.risk_manager import RiskConfig, RiskManager
from flinttrade_ditto.runtime import DittoRuntime, _validate_target_risk_state
from flinttrade_ditto.trailing_sl import (
    SLTracker,
    TrailingSLManager,
    calculate_trailing_sl,
    compute_atr,
    compute_supertrend,
)
from flinttrade_gateway.brokers.native_factory import NATIVE_ADAPTER_SPECS

logging.disable(logging.CRITICAL)

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "accounts"
EXACT = "accounts-exact"
PLAIN = "accounts-plain-values"
LOTS: list[tuple[str, int]] = [
    ("NIFTY", 65),
    ("BANKNIFTY", 30),
    ("FINNIFTY", 60),
    ("GOLD", 100),
    ("GOLDM", 10),
    ("LEAD", 5000),
    ("USDINR-SFX", 1000),
]
mirror_module.FALLBACK_LOT_SIZES = dict(LOTS)


# The project's text never holds this run of digits, so a made-up case that
# happens to (a random price, say) is drawn again.
_BARRED = "9" + "15"


def clean(value: Any) -> bool:
    return _BARRED not in json.dumps(value, ensure_ascii=False)


def write(name: str, value: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    if _BARRED in text:
        raise SystemExit(f"{name} holds a barred run of digits; draw the cases again")
    (OUT / name).write_text(text + "\n", encoding="utf-8")
    print(f"wrote {name}")


def dec(value: float | int) -> Decimal:
    """A float through its shortest text, as the Rust money wire reads it."""
    return Decimal(repr(value)) if isinstance(value, float) else Decimal(value)


def half_even(value: Decimal, places: str = "1") -> Decimal:
    return value.quantize(Decimal(places), rounding=ROUND_HALF_EVEN)


def acct(
    account_id: str,
    adapter: str = "dhan",
    *,
    enabled: bool = True,
    weight: float = 1.0,
    group: str = "default",
    max_loss: float = 50000.0,
    master: bool = False,
    name: str = "",
) -> BrokerAccount:
    return BrokerAccount(
        account_id=account_id,
        adapter_id=adapter,
        name=name,
        enabled=enabled,
        allocation_weight=weight,
        group=group,
        max_loss_daily=max_loss,
        is_master=master,
    )


def acct_json(account: BrokerAccount) -> dict[str, Any]:
    return {
        "account_id": account.account_id,
        "adapter_id": account.adapter_id,
        "name": account.name,
        "enabled": account.enabled,
        "allocation_weight": account.allocation_weight,
        "group": account.group,
        "max_loss_daily": account.max_loss_daily,
        "is_master": account.is_master,
    }


# ---------------------------------------------------------------------------
# Accounts
# ---------------------------------------------------------------------------


def record_accounts() -> None:
    sets = [
        [acct("B1", "dhan"), acct("A1", "groww", enabled=False), acct("A1", "dhan", group="family")],
        [
            acct("M1", "upstox", master=True),
            acct("M0", "dhan", master=True, enabled=False),
            acct("X9", "kotakneo", group="HNI"),
        ],
        [acct("A1", "dhan"), acct("A1", "upstox"), acct("C3", "indmoney", enabled=False, group="family")],
        [],
    ]
    cases = []
    for accounts in sets:
        with AccountManager(":memory:") as manager:
            for account in accounts:
                manager.add_account(account)
            finds = []
            for account_id, adapter in [
                ("A1", None),
                ("A1", "dhan"),
                ("A1", "upstox"),
                ("A1", "groww"),
                ("B1", None),
                ("B1", "upstox"),
                ("M1", None),
                ("Z0", None),
                ("X9", "kotakneo"),
                ("A1", "zerodha"),
            ]:
                try:
                    found = manager.get_account(account_id, adapter_id=adapter)
                    answer: Any = None if found is None else [found.adapter_id, found.account_id]
                except AmbiguousCopyAccountError:
                    answer = "ambiguous"
                finds.append({"account_id": account_id, "adapter_id": adapter, "found": answer})
            master = manager.get_master_account()
            cases.append(
                {
                    "accounts": [acct_json(account) for account in accounts],
                    "listed": [[a.adapter_id, a.account_id] for a in manager.list_accounts()],
                    "enabled": [[a.adapter_id, a.account_id] for a in manager.get_enabled_accounts()],
                    "groups": {
                        group: [[a.adapter_id, a.account_id] for a in manager.get_accounts_by_group(group)]
                        for group in ("default", "family", "HNI", "none")
                    },
                    "master": None if master is None else [master.adapter_id, master.account_id],
                    "finds": finds,
                }
            )
    write("accounts.json", {"builtin": sorted(NATIVE_ADAPTER_SPECS), "cases": cases})


# ---------------------------------------------------------------------------
# Allocation
# ---------------------------------------------------------------------------


def lot_for(symbol: str) -> int | None:
    best: tuple[int, int] | None = None
    upper = symbol.upper()
    for name, lot in LOTS:
        if name in upper and (best is None or len(name) > best[0]):
            best = (len(name), lot)
    return None if best is None else best[1]


def exact_allocation(
    master_qty: int,
    accounts: list[BrokerAccount],
    mode: str,
    symbol: str,
    margins: dict[str, float],
    price: float,
) -> dict[str, int]:
    """The Rust's exact sizing, to compare with the Python's floats."""
    with localcontext() as ctx:
        ctx.prec = 80
        result: dict[str, int] = {}
        if not accounts:
            return result
        master = Decimal(master_qty)
        weights = [dec(a.allocation_weight) for a in accounts]
        total = sum(weights, Decimal(0))
        if total <= 0:
            total = Decimal(len(accounts))
        if mode in ("EQUAL", "MULTIPLIER"):
            for a in accounts:
                result[a.account_id] = master_qty
        elif mode == "WEIGHTED":
            for a, w in zip(accounts, weights, strict=True):
                result[a.account_id] = max(1, int(half_even(master * w / total)))
        elif mode == "MARGIN_AWARE":
            dmargins = {k: dec(v) for k, v in margins.items()}
            total_margin = sum(dmargins.values(), Decimal(0))
            dprice = dec(price)
            if total_margin <= 0 or dprice <= 0:
                for a in accounts:
                    result[a.account_id] = master_qty
            else:
                for a in accounts:
                    free = dmargins.get(a.account_id, Decimal(0))
                    affordable = int((free / dprice).to_integral_value(rounding=ROUND_DOWN))
                    share = int(half_even(master * free / total_margin))
                    qty = max(0, min(share, affordable))
                    if qty > 0:
                        result[a.account_id] = qty
        elif mode == "LOT_BASED":
            lot = lot_for(symbol)
            if lot is None:
                return result
            for a, w in zip(accounts, weights, strict=True):
                lots = max(1, int(half_even(master * w / (total * lot))))
                result[a.account_id] = lots * lot
        return result


def exact_multiplier(master_qty: int, accounts: list[BrokerAccount], config: MirrorConfig) -> dict[str, int]:
    result: dict[str, int] = {}
    for a in accounts:
        mult = dec(config.get_multiplier(a.account_id))
        if mult <= 0:
            continue
        result[a.account_id] = max(1, int(half_even(Decimal(master_qty) * mult)))
    return result


WEIGHT_SETS: list[list[float]] = [
    [1.0, 1.0, 1.0],
    [1.0, 2.0, 3.0],
    [0.1, 0.2, 0.3],
    [0.0, 0.0],
    [-1.0, 2.0],
    [-1.0, 1.0],
    [2.5, 0.5],
    [0.333, 0.667],
    [1.0],
    [0.7, 0.2, 0.1],
    [3.0, 1.0],
]
QUANTITIES = [0, 1, 2, 3, 5, 7, 10, 13, 65, 100, 130, 999, -5]
MARGIN_SETS: list[tuple[dict[str, float], float]] = [
    ({"a0": 100000.0, "a1": 50000.0, "a2": 50000.0}, 250.0),
    ({"a0": 0.3, "a1": 0.6}, 0.1),
    ({"a0": 1000.0, "a1": 0.0}, 10.0),
    ({"a0": 1000.0, "zz": 3000.0}, 1.0),
    ({}, 100.0),
    ({"a0": 500.0}, 0.0),
    ({"a0": -100.0, "a1": 50.0}, 5.0),
    ({"a0": 1234.5, "a1": 765.5, "a2": 1.0}, 7.35),
]
SYMBOLS = [
    "NIFTY24DECFUT",
    "banknifty24dec50000ce",
    "FINNIFTY",
    "GOLDM25FEBFUT",
    "GOLDLEAD",
    "USDINR-SFX24DEC",
    "RELIANCE",
    "",
]


def allocation_case(
    master_qty: int,
    accounts: list[BrokerAccount],
    mode: str,
    symbol: str = "",
    margins: dict[str, float] | None = None,
    price: float = 0.0,
) -> dict[str, Any]:
    margins = margins or {}
    python = compute_allocation(master_qty, accounts, mode, symbol, margins, price)
    exact = exact_allocation(master_qty, accounts, mode, symbol, margins, price)
    case: dict[str, Any] = {
        "kind": "allocate",
        "master_qty": master_qty,
        "accounts": [acct_json(a) for a in accounts],
        "mode": mode,
        "symbol": symbol,
        "margins": margins,
        "price": price,
        "python": python,
    }
    if exact != python:
        case["register"] = EXACT
        case["rust"] = exact
    return case


def multiplier_case(master_qty: int, accounts: list[BrokerAccount], config: MirrorConfig) -> dict[str, Any]:
    python = compute_multiplier_allocation(master_qty, accounts, config)
    exact = exact_multiplier(master_qty, accounts, config)
    case: dict[str, Any] = {
        "kind": "multiplier",
        "master_qty": master_qty,
        "accounts": [acct_json(a) for a in accounts],
        "default": config.multiplier,
        "per_account": config.account_multipliers,
        "python": python,
    }
    if exact != python:
        case["register"] = EXACT
        case["rust"] = exact
    return case


def record_allocation() -> None:
    cases: list[dict[str, Any]] = []
    for weights in WEIGHT_SETS:
        accounts = [acct(f"a{i}", weight=w) for i, w in enumerate(weights)]
        for qty in QUANTITIES:
            for mode in ("EQUAL", "WEIGHTED", "MULTIPLIER"):
                cases.append(allocation_case(qty, accounts, mode))
            for symbol in SYMBOLS:
                cases.append(allocation_case(qty, accounts, "LOT_BASED", symbol))
    for margins, price in MARGIN_SETS:
        for count in (1, 2, 3):
            accounts = [acct(f"a{i}") for i in range(count)]
            for qty in QUANTITIES:
                cases.append(allocation_case(qty, accounts, "MARGIN_AWARE", "", margins, price))
    cases.append(allocation_case(10, [], "WEIGHTED"))
    cases.append(allocation_case(10, [acct("a0", weight=1.0), acct("a0", weight=3.0)], "WEIGHTED"))
    rng = random.Random(7)
    drawn = 0
    while drawn < 400:
        n = rng.randint(1, 5)
        accounts = [acct(f"a{i}", weight=round(rng.uniform(0, 5), rng.choice([1, 2, 3]))) for i in range(n)]
        qty = rng.randint(1, 2000)
        mode = rng.choice(["WEIGHTED", "LOT_BASED", "MARGIN_AWARE"])
        margins = {f"a{i}": round(rng.uniform(0, 200000), 2) for i in range(n)}
        price = round(rng.uniform(0.05, 3000), 2)
        case = allocation_case(qty, accounts, mode, rng.choice(SYMBOLS[:6]), margins, price)
        if clean(case):
            cases.append(case)
            drawn += 1
    multiplier_sets: list[tuple[float, dict[str, float]]] = [
        (1.0, {}),
        (1.0, {"a1": 2.0}),
        (0.5, {"a0": 1.5}),
        (0.0, {"a2": 1.0}),
        (-1.0, {"a0": 3.0}),
        (0.333, {"a1": 0.1}),
        (2.5, {"a0": 0.0, "a1": -2.0}),
        (1.15, {"a1": 0.07}),
    ]
    accounts = [acct(f"a{i}") for i in range(3)]
    for default, per in multiplier_sets:
        config = MirrorConfig(mode=AllocationMode.MULTIPLIER, multiplier=default, account_multipliers=per)
        for qty in QUANTITIES:
            cases.append(multiplier_case(qty, accounts, config))
    drawn = 0
    while drawn < 150:
        default = round(rng.uniform(0.01, 4), rng.choice([1, 2, 3]))
        per = {f"a{i}": round(rng.uniform(-0.5, 4), 2) for i in range(3) if rng.random() < 0.5}
        config = MirrorConfig(mode=AllocationMode.MULTIPLIER, multiplier=default, account_multipliers=per)
        case = multiplier_case(rng.randint(1, 999), accounts, config)
        if clean(case):
            cases.append(case)
            drawn += 1
    write("allocation.json", {"lots": LOTS, "cases": cases})


# ---------------------------------------------------------------------------
# Plans
# ---------------------------------------------------------------------------


def plan_case(
    qty: int,
    accounts: list[BrokerAccount],
    mode: str,
    symbol: str = "NIFTY24DECFUT",
    config: MirrorConfig | None = None,
    margins: dict[str, float] | None = None,
    price: float = 0.0,
) -> dict[str, Any]:
    mirror = PositionMirror(accounts, mode=mode, mirror_config=config)
    order = Order(symbol=symbol, action="BUY", exchange="NFO", product="NRML", quantity=str(qty))
    result = mirror.execute(order, mode=mode, available_margins=margins, price_per_unit=price)
    by_id = {r.account_id: r for r in result.results}
    legs = []
    for account in accounts:
        if not (account.enabled and not account.is_master):
            continue
        r = by_id[account.account_id]
        if r.quantity_sent > 0:
            legs.append({"account_id": account.account_id, "send": r.quantity_sent})
        else:
            kind = "lot_unknown" if r.error.startswith("Not placed.") else "zero_allocation"
            legs.append({"account_id": account.account_id, "skip": kind, "text": r.error})
    return {
        "qty": qty,
        "accounts": [acct_json(a) for a in accounts],
        "mode": mode,
        "symbol": symbol,
        "default": None if config is None else config.multiplier,
        "per_account": None if config is None else config.account_multipliers,
        "margins": margins or {},
        "price": price,
        "total_accounts": result.total_accounts,
        "skipped": result.skipped,
        "allocation_mode": result.allocation_mode,
        "legs": legs,
    }


def record_plans() -> None:
    accounts = [
        acct("a0", weight=1.0),
        acct("a1", weight=2.0, master=True),
        acct("a2", weight=3.0, enabled=False),
        acct("a3", weight=0.5),
    ]
    cases = []
    for mode in ("EQUAL", "WEIGHTED", "LOT_BASED", "MULTIPLIER"):
        for symbol in ("NIFTY24DECFUT", "RELIANCE", "GOLDM25FEBFUT"):
            for qty in (1, 7, 65, 650):
                cases.append(plan_case(qty, accounts, mode, symbol))
    for qty in (0, 10, 100):
        cases.append(plan_case(qty, accounts, "MARGIN_AWARE", margins={"a0": 1000.0, "a3": 10.0}, price=50.0))
        cases.append(plan_case(qty, accounts, "MARGIN_AWARE", margins={"a0": 1000.0}, price=0.0))
    config = MirrorConfig(mode=AllocationMode.MULTIPLIER, multiplier=2.0, account_multipliers={"a3": 0.0})
    for qty in (1, 3, 10):
        cases.append(plan_case(qty, accounts, "MULTIPLIER", config=config))
    cases.append(plan_case(5, [acct("m", master=True), acct("d", enabled=False)], "EQUAL"))

    modes = []
    for trading_mode in ("live", "practice"):
        mirror = PositionMirror([acct("a0")], broker_router=object(), trading_mode=trading_mode)
        order = Order(symbol="NIFTY24DECFUT", action="BUY", exchange="NFO", product="NRML", quantity="65")
        result = mirror._place_on_account(order, acct("a0"), 65)
        modes.append({"mode": trading_mode, "refused": "operator mode" in result.error, "text": result.error})
    write("plans.json", {"lots": LOTS, "cases": cases, "modes": modes})


# ---------------------------------------------------------------------------
# Positions
# ---------------------------------------------------------------------------


def row(symbol: Any = "RELIANCE", exchange: Any = "NSE", product: Any = "MIS", quantity: Any = 1) -> dict[str, Any]:
    return {"symbol": symbol, "exchange": exchange, "product": product, "quantity": quantity}


def row_out(position: dict[str, Any]) -> dict[str, Any]:
    return {k: position[k] for k in ("symbol", "exchange", "product", "quantity")}


def record_positions() -> None:
    rows: list[dict[str, Any]] = []
    inputs: list[Any] = [
        row(),
        row(" infy ", " nse ", " mis ", 5),
        row(quantity=-3),
        row(quantity="5"),
        row(quantity=" -3 "),
        row(quantity="+7"),
        row(quantity="1_000"),
        row(quantity="007"),
        row(quantity="1__0"),
        row(quantity="_1"),
        row(quantity="1_"),
        row(quantity="1.0"),
        row(quantity=""),
        row(quantity="abc"),
        row(quantity="- 5"),
        row(quantity="\u001f9\u00a0"),
        row(quantity="\u20009\u0085"),
        row(symbol="\u001fTCS\u3000"),
        row(quantity=5.0),
        row(quantity=True),
        row(quantity=None),
        row(quantity=[1]),
        row(symbol=""),
        row(symbol="   "),
        row(symbol=5),
        row(exchange=None),
        row(product=""),
        row(exchange="nfo", product="nrml"),
        row(product="straße"),
        {"symbol": "X", "exchange": "NSE", "product": "MIS"},
        "not a row",
        [1, 2],
        None,
        row(quantity=9223372036854775807),
        row(quantity=-9223372036854775808),
    ]
    for value in inputs:
        try:
            answer: Any = row_out(normalise_position_row(value))
        except RuntimeError:
            answer = "malformed"
        rows.append({"input": value, "python": answer})
    # Python's int() reads any size and any Unicode digits; the Rust reads
    # 64-bit ASCII quantities.
    for value in (row(quantity=2**70), row(quantity="\u0663")):
        python = row_out(normalise_position_row(value))
        rows.append({"input": value, "python": python, "rust": "malformed", "register": PLAIN})

    def snapshot(payload: Any) -> Any:
        watcher = PositionWatcher(acct("src"), snapshot_reader=lambda _a: payload)
        try:
            return [row_out(p) for p in watcher.prime().values()]
        except RuntimeError as exc:
            return {"error": str(exc)}

    payloads: list[Any] = [
        {"status": "success", "data": [row(), row("INFY", quantity=-2), row("NIFTY24DECFUT", "NFO", "NRML", 65)]},
        {"status": " SUCCESS ", "data": []},
        {"status": "error", "data": []},
        {"status": None, "data": []},
        {"status": 1, "data": []},
        {"data": []},
        {"status": "success"},
        {"status": "success", "data": {"a": 1}},
        {"status": "success", "data": None},
        {"status": "success", "data": [row(), row(exchange="nse")]},
        {"status": "success", "data": [row(), row(product="CNC")]},
        {"status": "success", "data": [row(), row(quantity=1.5)]},
        {"status": "success", "data": [row(quantity="x"), row(), row()]},
        [row()],
        "success",
        None,
    ]
    snapshots = [{"input": p, "python": snapshot(p)} for p in payloads]

    sequences = []
    for steps in [
        [
            [row(quantity=0)],
            [row(quantity=2)],
            [row(quantity=2)],
            [row(quantity=2), row("INFY", quantity=-1)],
            [row("INFY", quantity=-1)],
            [],
        ],
        [
            [row(product="MIS", quantity=5), row("TCS", quantity=1)],
            [row("TCS", quantity=1), row(product="CNC", quantity=5)],
            [row(product="CNC", quantity=4), row("TCS", quantity=0)],
        ],
        [
            [],
            [row("A"), row("B"), row("C")],
            [row("C", quantity=3), row("A")],
            [row("B", quantity=7), row("C", quantity=3)],
        ],
    ]:
        state: dict[str, Any] = {"payload": None}
        watcher = PositionWatcher(acct("src"), snapshot_reader=lambda _a, s=state: s["payload"])
        captured: list[dict[str, Any]] = []
        watcher.on_change(lambda _id, p, c=captured: c.append(row_out(p)))
        state["payload"] = {"status": "success", "data": steps[0]}
        watcher.prime()
        changes = []
        for snapshot_rows in steps[1:]:
            captured.clear()
            state["payload"] = {"status": "success", "data": snapshot_rows}
            watcher._poll_once()
            changes.append(list(captured))
        sequences.append({"snapshots": steps, "changes": changes})
    write("positions.json", {"rows": rows, "snapshots": snapshots, "sequences": sequences})


# ---------------------------------------------------------------------------
# Sessions
# ---------------------------------------------------------------------------


class _Watcher:
    def __init__(self, account: BrokerAccount, primed: list[dict[str, Any]]) -> None:
        self.account = account
        self.primed = primed
        self.callbacks: list[Any] = []

    def on_change(self, callback: Any) -> None:
        self.callbacks.append(callback)

    def on_error(self, _callback: Any) -> None:
        pass

    def prime(self) -> dict[tuple[str, str, str], dict[str, Any]]:
        out = {}
        for position in self.primed:
            p = normalise_position_row(position)
            out[(p["exchange"], p["symbol"], p["product"])] = p
        return out

    def start(self) -> None:
        pass

    def stop(self, *, timeout: float = 5.0) -> bool:
        del timeout
        return True

    def emit(self, position: Any) -> None:
        for callback in self.callbacks:
            callback(self.account.account_id, position)


class _Owner:
    def __init__(self, accounts: list[BrokerAccount], states: dict[str, Any]) -> None:
        self.accounts = accounts
        self.states = states
        self.router = object()

    def run_router_call(self, _account_id: str, awaitable: Any) -> Any:
        return awaitable

    @contextmanager
    def admit_order(self, _account_id: str, _order: Any) -> Any:
        yield (None, None)

    def risk_state(self, account: BrokerAccount) -> Any:
        value = self.states[account.account_id]
        if isinstance(value, Exception):
            raise value
        return value

    def close(self, *, timeout: float = 5.0) -> bool:
        del timeout
        return True


class _Mirror:
    """Stand-in for ``PositionMirror``: records orders, answers set outcomes."""

    instances: list[_Mirror] = []
    outcomes: list[str] = []

    def __init__(self, accounts: list[BrokerAccount], **kwargs: Any) -> None:
        self.accounts = list(accounts)
        self.mode = kwargs["mode"]
        self.orders: list[dict[str, Any]] = []
        _Mirror.instances.append(self)

    def execute(self, order: Order) -> MirrorResult:
        self.orders.append(
            {
                "symbol": order.symbol,
                "exchange": str(order.exchange.value if hasattr(order.exchange, "value") else order.exchange),
                "product": str(order.product.value if hasattr(order.product, "value") else order.product),
                "side": str(order.action.value if hasattr(order.action, "value") else order.action),
                "quantity": int(order.quantity),
            }
        )
        result = MirrorResult(total_accounts=len(self.accounts))
        for outcome, account in zip(_Mirror.outcomes, self.accounts, strict=False):
            if outcome == "skipped":
                result.skipped += 1
                continue
            item = MirrorOrderResult(account_id=account.account_id, success=outcome == "placed")
            if outcome == "risk_blocked":
                item.failure_code = "risk_blocked"
            result.results.append(item)
            if outcome == "placed":
                result.successful += 1
            else:
                result.failed += 1
        return result


DEFAULT_STATE = {
    "available_balance": 100000.0,
    "used_margin": 0.0,
    "total_balance": 100000.0,
    "pnl_today": 0.0,
    "positions": 0,
}


def session_sequence(
    accounts: list[BrokerAccount],
    request: dict[str, Any],
    primed: list[dict[str, Any]],
    steps: list[dict[str, Any]],
) -> dict[str, Any]:
    states: dict[str, Any] = {a.account_id: dict(DEFAULT_STATE) for a in accounts}
    watchers: list[_Watcher] = []

    def watcher_factory(account: BrokerAccount) -> _Watcher:
        watcher = _Watcher(account, primed)
        watchers.append(watcher)
        return watcher

    runtime = DittoRuntime(
        account_provider=lambda: list(accounts),
        watcher_factory=watcher_factory,
        router_owner_factory=lambda targets, _actor: _Owner(targets, states),
    )
    _Mirror.instances = []
    case: dict[str, Any] = {
        "accounts": [acct_json(a) for a in accounts],
        "request": request,
        "primed": primed,
        "steps": [],
    }
    try:
        status = runtime.start(**request)
    except Exception as exc:  # noqa: BLE001 - the refusal's message is the vector
        case["start"] = {"error": str(exc)}
        return case
    mirror = _Mirror.instances[-1]
    case["start"] = {
        "mode": status["mode"],
        "targets": [a.account_id for a in mirror.accounts],
        "mirror_mode": str(mirror.mode.value),
    }
    for step in steps:
        for account_id, state in step.get("states", {}).items():
            states[account_id] = state
        _Mirror.outcomes = step.get("outcomes", [])
        before = len(mirror.orders)
        watchers[-1].emit(step["row"])
        status = runtime.status()
        case["steps"].append(
            {
                "row": step["row"],
                "states": step.get("states", {}),
                "outcomes": step.get("outcomes", []),
                "order": mirror.orders[before] if len(mirror.orders) > before else None,
                "active": status["active"],
                "lifecycle": status["lifecycle"],
                "error": status["errors"][-1] if status["errors"] else None,
                "mirrored_positions": status["mirrored_positions"],
                "synced": status["last_sync"] is not None,
            }
        )
    runtime.stop()
    return case


def record_sessions() -> None:
    runtime_module.PositionMirror = _Mirror  # type: ignore[assignment,misc]
    base = [
        acct("src"),
        acct("t1", max_loss=1000.0),
        acct("t2", max_loss=0.0),
        acct("off", enabled=False),
        acct("boss", master=True),
        acct("t3", "upstox"),
    ]
    good = {"source_account": "src", "target_accounts": ["t1", "t2"], "mode": "equal", "actor_id": "op", "jti": "j1"}
    starts = [
        good,
        {**good, "mode": " Proportional "},
        {**good, "mode": "FIXED"},
        {**good, "mode": "lot_based"},
        {**good, "mode": "margin_aware"},
        {**good, "mode": "multiplier"},
        {**good, "mode": "demo"},
        {**good, "mode": ""},
        {**good, "source_account": " "},
        {**good, "target_accounts": []},
        {**good, "target_accounts": ["t1", " "]},
        {**good, "target_accounts": ["t1", " t1 "]},
        {**good, "target_accounts": ["t1", "src"]},
        {**good, "actor_id": "  "},
        {**good, "jti": ""},
        {**good, "target_accounts": ["t1", "nobody"]},
        {**good, "source_account": "nobody"},
        {**good, "target_accounts": ["t1", "off"]},
        {**good, "source_account": "off"},
        {**good, "target_accounts": ["boss"]},
        {**good, "source_account": "boss"},
        {**good, "target_accounts": [" t3 ", "t1"]},
        {**good, "mode": "demo", "target_accounts": ["nobody"]},
    ]
    cases = [session_sequence(base, request, [], []) for request in starts]
    dup = [acct("src"), acct("t1", "dhan", enabled=False), acct("t1", "upstox")]
    cases.append(session_sequence(dup, good | {"target_accounts": ["t1"]}, [], []))
    dup2 = [acct("src"), acct("t1", "upstox"), acct("t1", "dhan", enabled=False)]
    cases.append(session_sequence(dup2, good | {"target_accounts": ["t1"]}, [], []))

    nifty = {"symbol": "NIFTY24DECFUT", "exchange": "NFO", "product": "NRML"}
    rel = {"symbol": "RELIANCE", "exchange": "NSE", "product": "MIS"}
    loss = dict(DEFAULT_STATE, pnl_today=-1000.0)
    near = dict(DEFAULT_STATE, pnl_today=-999.5)
    sequences = [
        [
            {"row": {**nifty, "quantity": 65}, "outcomes": ["placed", "placed"]},
            {"row": {**nifty, "quantity": 65}, "outcomes": ["placed", "placed"]},
            {"row": {**nifty, "quantity": 130}, "outcomes": ["placed", "placed"], "states": {"t1": near}},
            {"row": {**nifty, "quantity": " -65 "}, "outcomes": ["placed", "placed"]},
            {"row": {**rel, "quantity": 0}, "outcomes": ["placed", "placed"]},
            {"row": {**rel, "quantity": -10}, "outcomes": ["placed", "skipped"]},
            {"row": {**rel, "quantity": 5}, "outcomes": ["skipped", "skipped"]},
            {"row": {**rel, "quantity": 6}, "outcomes": ["placed", "placed"]},
        ],
        [
            {"row": {**nifty, "quantity": 65}, "outcomes": ["placed", "placed"], "states": {"t1": loss}},
            {"row": {**nifty, "quantity": 130}, "outcomes": ["placed", "placed"]},
        ],
        [
            {"row": {**nifty, "quantity": 10}, "outcomes": ["placed", "failed"]},
        ],
        [
            {"row": {**nifty, "quantity": 10}, "outcomes": ["risk_blocked", "failed"]},
        ],
        [
            {
                "row": {**nifty, "quantity": 10},
                "outcomes": ["placed", "placed"],
                "states": {"t2": dict(DEFAULT_STATE, positions=None)},
            },
        ],
        [
            {
                "row": {**nifty, "quantity": 10},
                "outcomes": ["placed", "placed"],
                "states": {"t2": dict(DEFAULT_STATE, pnl_today=-(10.0**9))},
            },
            {"row": {**nifty, "quantity": "x"}, "outcomes": ["placed", "placed"]},
        ],
        [
            {"row": {**nifty, "quantity": "x"}, "outcomes": ["placed", "placed"]},
        ],
        [
            {"row": {**rel, "quantity": 3}, "outcomes": ["placed", "placed"]},
            {"row": {**rel, "quantity": 3}, "outcomes": ["failed", "failed"]},
            {"row": {**rel, "product": "CNC", "quantity": 3}, "outcomes": ["placed", "placed"]},
        ],
    ]
    primed = [{**rel, "quantity": 2}]
    for steps in sequences:
        cases.append(session_sequence(base, good, primed, steps))
    write("sessions.json", {"cases": cases})


def record_admission() -> None:
    cases = []
    accounts = [acct("t", max_loss=1000.0), acct("z", max_loss=0.0), acct("n", max_loss=-1.0)]
    values: list[Any] = [
        0.0,
        5,
        -999.99,
        -1000.0,
        -1000.01,
        None,
        True,
        "12.5",
        " -1000 ",
        "abc",
        "nan",
        "inf",
        float("nan"),
    ]
    for account in accounts:
        for pnl in values:
            for missing in (None, "available_balance", "positions"):
                state: dict[str, Any] = dict(DEFAULT_STATE, pnl_today=pnl)
                if missing is not None:
                    state.pop(missing)
                try:
                    _validate_target_risk_state(account, state)
                    answer: Any = "ok"
                except Exception as exc:  # noqa: BLE001 - the refusal's message is the vector
                    answer = str(exc)
                json_state = {
                    k: (None if isinstance(v, float) and not math.isfinite(v) else v) for k, v in state.items()
                }
                nan_state = any(isinstance(v, float) and not math.isfinite(v) for v in state.values())
                cases.append(
                    {
                        "account": acct_json(account),
                        "state": json_state,
                        "non_finite": nan_state,
                        "python": answer,
                    }
                )
    for field in ("available_balance", "used_margin", "total_balance", "positions"):
        for value in (None, False, "1e3", 7):
            state = dict(DEFAULT_STATE)
            state[field] = value
            try:
                _validate_target_risk_state(accounts[0], state)
                answer = "ok"
            except Exception as exc:  # noqa: BLE001 - the refusal's message is the vector
                answer = str(exc)
            cases.append({"account": acct_json(accounts[0]), "state": state, "non_finite": False, "python": answer})
    write("admission.json", {"cases": cases})


def exact_row(account: BrokerAccount, state: dict[str, Any]) -> dict[str, Any]:
    def finite(value: Any) -> Decimal:
        try:
            number = float(value)
        except TypeError, ValueError:
            return Decimal(0)
        return dec(number) if math.isfinite(number) else Decimal(0)

    capital = finite(state.get("total_balance"))
    used = finite(state.get("used_margin"))
    pnl = finite(state.get("pnl_today"))
    limit = dec(account.max_loss_daily)
    if not account.enabled:
        status = "PAUSED"
    elif pnl < 0 and limit > 0:
        loss = -pnl
        status = "CRITICAL" if loss >= limit else "WARNING" if loss * 10 >= limit * 8 else "OK"
    else:
        status = "OK"
    with localcontext() as ctx:
        ctx.prec = 80
        pct = half_even(used * 100 / capital, "0.01") if capital > 0 else Decimal(0)
    return {"margin_used_pct": pct, "risk_status": status}


def record_snapshot() -> None:
    cases = []
    sets: list[tuple[list[BrokerAccount], dict[str, Any]]] = [
        (
            [acct("a", max_loss=1000.0, name="Alpha"), acct("b", max_loss=1000.0), acct("c", enabled=False)],
            {
                "a": {"total_balance": 300000.0, "used_margin": 100000.0, "pnl_today": -800.0, "positions": 3.9},
                "b": {"total_balance": 0.0, "used_margin": 5.0, "pnl_today": -1000.0, "positions": "2"},
                "c": {"total_balance": "abc", "used_margin": None, "pnl_today": 12.5, "positions": True},
            },
        ),
        (
            [acct("a", max_loss=0.0), acct("b", max_loss=100.0)],
            {
                "a": {"total_balance": 1000.0, "used_margin": 2.675, "pnl_today": -5000.0, "positions": -1.5},
                "b": {"total_balance": 3.0, "used_margin": 1.0, "pnl_today": -79.99, "positions": float("nan")},
            },
        ),
        (
            [acct("t", max_loss=33.3), acct("u", max_loss=0.3), acct("v", max_loss=0.3), acct("w", max_loss=1.1)],
            {
                "t": {"total_balance": 100.0, "used_margin": 1.125, "pnl_today": -26.64, "positions": 1},
                "u": {"total_balance": 3.0, "used_margin": 0.0001, "pnl_today": -0.24, "positions": 0},
                "v": {"total_balance": 100.0, "used_margin": 2.675, "pnl_today": -0.3, "positions": 0},
                "w": {"total_balance": 100.0, "used_margin": 0.0, "pnl_today": -0.88, "positions": 0},
            },
        ),
        ([], {}),
    ]
    rng = random.Random(11)
    for _ in range(60):
        accounts = []
        states = {}
        for i in range(rng.randint(1, 4)):
            account = acct(f"r{i}", max_loss=rng.choice([0.0, 100.0, 1000.0, 33.3]), enabled=rng.random() > 0.2)
            accounts.append(account)
            states[account.account_id] = {
                "total_balance": round(rng.uniform(-10, 1000), rng.choice([0, 1, 2, 3])),
                "used_margin": round(rng.uniform(0, 1000), rng.choice([0, 1, 2, 3])),
                "pnl_today": round(rng.uniform(-1200, 200), rng.choice([0, 1, 2])),
                "positions": rng.randint(0, 9),
            }
        sets.append((accounts, states))
    for accounts, states in sets:
        if not clean(states):
            continue
        runtime = DittoRuntime(
            account_provider=lambda a=accounts: list(a),
            router_owner_factory=lambda targets, _actor, s=states: _Owner(targets, s),
        )
        snap = runtime.risk_snapshot()
        exact = [exact_row(a, states[a.account_id]) for a in accounts]
        json_states = {
            k: {f: (None if isinstance(v, float) and not math.isfinite(v) else v) for f, v in s.items()}
            for k, s in states.items()
        }
        case: dict[str, Any] = {
            "accounts": [acct_json(a) for a in accounts],
            "states": json_states,
            "python": snap,
        }
        differs = any(
            dec(row_["margin_used_pct"]) != e["margin_used_pct"] or row_["risk_status"] != e["risk_status"]
            for row_, e in zip(snap["accounts"], exact, strict=True)
        )
        if differs:
            case["register"] = EXACT
            case["rust"] = [
                {"margin_used_pct": str(e["margin_used_pct"]), "risk_status": e["risk_status"]} for e in exact
            ]
        if clean(case):
            cases.append(case)
    write("snapshot.json", {"cases": cases})


# ---------------------------------------------------------------------------
# Risk book
# ---------------------------------------------------------------------------


def config_json(config: RiskConfig) -> dict[str, Any]:
    return {
        "max_loss_daily": config.max_loss_daily,
        "max_loss_combined": config.max_loss_combined,
        "max_positions": config.max_positions,
        "margin_warn_pct": config.margin_warn_pct,
        "margin_block_pct": config.margin_block_pct,
        "max_single_trade_loss": config.max_single_trade_loss,
    }


def state_json(manager: RiskManager, account_id: str) -> dict[str, Any]:
    state = manager.get_state(account_id)
    return {
        "status": state.status,
        "daily_pnl": state.daily_pnl,
        "position_count": state.position_count,
        "margin": state.margin_utilization_pct,
        "trade_count": state.trade_count,
        "winning_trades": state.winning_trades,
        "losing_trades": state.losing_trades,
        "win_rate": state.win_rate,
        "alerts": list(state.alerts),
    }


def run_risk(default: RiskConfig, ops: list[dict[str, Any]]) -> dict[str, Any]:
    manager = RiskManager(default)
    steps = []
    exact_pnl: dict[str, Decimal] = {}
    for op in ops:
        kind = op["op"]
        account_id = op.get("account", "")
        result: Any = None
        register = False
        if kind == "config":
            manager.set_config(account_id, RiskConfig(**op["config"]))
        elif kind == "pnl":
            manager.update_pnl(account_id, op["value"])
            exact_pnl[account_id] = dec(op["value"])
        elif kind == "positions":
            manager.update_positions(account_id, op["value"])
        elif kind == "margin":
            manager.update_margin(account_id, op["value"])
        elif kind == "trade":
            manager.record_trade(account_id, op["value"])
        elif kind == "check":
            check = manager.check_order(account_id, trade_loss_potential=op["value"])
            result = {"allowed": check.allowed, "reason": check.reason, "status": check.risk_status}
        elif kind == "pause":
            manager.pause_account(account_id)
        elif kind == "resume":
            manager.resume_account(account_id)
        elif kind == "reset":
            manager.reset_daily()
            exact_pnl = dict.fromkeys(exact_pnl, Decimal(0))
        elif kind == "combined":
            python = manager.combined_daily_pnl()
            exact = sum(exact_pnl.values(), Decimal(0))
            result = {"python": python}
            if dec(python) != exact:
                result["rust"] = str(exact)
                register = True
        elif kind == "within":
            python_within = manager.check_combined_loss(op.get("value"))
            limit = op.get("value") or default.max_loss_combined
            exact_within = sum(exact_pnl.values(), Decimal(0)) > -dec(limit)
            result = {"python": python_within}
            if exact_within != python_within:
                result["rust"] = exact_within
                register = True
        step: dict[str, Any] = {"op": op, "result": result}
        if account_id:
            step["state"] = state_json(manager, account_id)
        if register:
            step["register"] = EXACT
        steps.append(step)
    return {"default": config_json(default), "steps": steps}


def record_risk() -> None:
    a, b = "acc1", "acc2"
    tight = {
        "max_loss_daily": 1000.0,
        "max_loss_combined": 1500.0,
        "max_positions": 3,
        "margin_warn_pct": 60.5,
        "margin_block_pct": 80.0,
        "max_single_trade_loss": 250.0,
    }
    sequences = [
        [
            {"op": "pnl", "account": a, "value": -30000.0},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "pnl", "account": a, "value": -50000.0},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "pnl", "account": a, "value": -49999.5},
            {"op": "check", "account": a, "value": 25000.0},
            {"op": "check", "account": a, "value": 25000.5},
        ],
        [
            {"op": "positions", "account": a, "value": 10},
            {"op": "margin", "account": a, "value": 95.5},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "margin", "account": a, "value": 10.0},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "positions", "account": a, "value": 9},
            {"op": "check", "account": a, "value": 0.0},
        ],
        [
            {"op": "margin", "account": a, "value": 70.0},
            {"op": "margin", "account": a, "value": 69.99},
            {"op": "margin", "account": a, "value": 90.0},
            {"op": "positions", "account": a, "value": 11},
            {"op": "margin", "account": a, "value": 0.0},
            {"op": "positions", "account": a, "value": 0},
        ],
        [
            {"op": "pause", "account": a},
            {"op": "pause", "account": a},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "margin", "account": a, "value": 75.0},
            {"op": "pause", "account": a},
            {"op": "resume", "account": a},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "pause", "account": a},
            {"op": "positions", "account": a, "value": 1},
        ],
        [
            {"op": "trade", "account": a, "value": 100.0},
            {"op": "trade", "account": a, "value": 0.0},
            {"op": "trade", "account": a, "value": -50.0},
            {"op": "pnl", "account": a, "value": -60000.0},
            {"op": "margin", "account": b, "value": 95.0},
            {"op": "reset"},
            {"op": "check", "account": a, "value": 0.0},
            {"op": "check", "account": b, "value": 0.0},
        ],
        [
            {"op": "config", "account": a, "config": tight},
            {"op": "pnl", "account": a, "value": -999.99},
            {"op": "margin", "account": a, "value": 60.5},
            {"op": "positions", "account": a, "value": 3},
            {"op": "check", "account": a, "value": 250.0},
            {"op": "pnl", "account": b, "value": -100000.0},
            {"op": "combined"},
            {"op": "within"},
            {"op": "within", "value": 0.0},
            {"op": "within", "value": 100999.99},
            {"op": "within", "value": 101000.0},
            {"op": "check", "account": a, "value": 250.01},
            {"op": "pnl", "account": a, "value": -1000.0},
        ],
        [
            {"op": "pnl", "account": a, "value": 0.1},
            {"op": "pnl", "account": b, "value": 0.2},
            {"op": "combined"},
            {"op": "within", "value": 0.3},
            {"op": "pnl", "account": "acc3", "value": -0.3},
            {"op": "combined"},
            {"op": "within", "value": 1e-17},
        ],
        [
            {"op": "pnl", "account": a, "value": -1234567.5},
            {"op": "pnl", "account": a, "value": 2.5},
            {"op": "resume", "account": a},
            {"op": "margin", "account": a, "value": 89.5},
            {"op": "margin", "account": a, "value": 100.5},
            {"op": "check", "account": a, "value": 1234567.5},
        ],
    ]
    rng = random.Random(23)
    pnls = [-60000.0, -50000.0, -49999.5, -1500.25, 0.0, 100.25, 0.1, 0.2]
    margins = [0.0, 69.99, 70.0, 75.5, 89.9, 90.0, 95.5]
    for _ in range(30):
        ops = []
        for _ in range(25):
            account = rng.choice([a, b, "acc3"])
            kind = rng.choice(
                [
                    "pnl",
                    "positions",
                    "margin",
                    "trade",
                    "check",
                    "check",
                    "pause",
                    "resume",
                    "reset",
                    "combined",
                    "within",
                ]
            )
            op: dict[str, Any] = {"op": kind}
            if kind not in ("reset", "combined", "within"):
                op["account"] = account
            if kind == "pnl":
                op["value"] = rng.choice(pnls)
            elif kind == "positions":
                op["value"] = rng.choice([0, 9, 10, 11, 3])
            elif kind == "margin":
                op["value"] = rng.choice(margins)
            elif kind == "trade":
                op["value"] = rng.choice([-10.0, 0.0, 15.5])
            elif kind == "check":
                op["value"] = rng.choice([0.0, 24999.99, 25000.0, 25000.01])
            elif kind == "within":
                op["value"] = rng.choice([None, 0.0, 50000.0, 120000.0])
            ops.append(op)
        sequences.append(ops)
    out = [run_risk(RiskConfig(), ops) for ops in sequences]
    out.append(run_risk(RiskConfig(**tight), sequences[2]))
    write("risk.json", {"sequences": out})


# ---------------------------------------------------------------------------
# Trailing stop-losses
# ---------------------------------------------------------------------------


def exact_atr(highs: list[float], lows: list[float], closes: list[float], period: int) -> list[Decimal]:
    n = len(closes)
    if n < 2:
        return [Decimal(0)] * n
    h = [dec(x) for x in highs]
    lo = [dec(x) for x in lows]
    c = [dec(x) for x in closes]
    tr = [h[0] - lo[0]]
    for i in range(1, n):
        tr.append(max(h[i] - lo[i], abs(h[i] - c[i - 1]), abs(lo[i] - c[i - 1])))
    atr = [Decimal(0)] * n
    if n >= period:
        atr[period - 1] = sum(tr[:period], Decimal(0)) / period
        for i in range(period, n):
            atr[i] = (atr[i - 1] * (period - 1) + tr[i]) / period
    return atr


def exact_supertrend(
    highs: list[float], lows: list[float], closes: list[float], period: int, multiplier: float
) -> tuple[list[Decimal], list[bool]]:
    n = len(closes)
    if n < period + 1:
        return [Decimal(0)] * n, [True] * n
    atr = exact_atr(highs, lows, closes, period)
    h = [dec(x) for x in highs]
    lo = [dec(x) for x in lows]
    c = [dec(x) for x in closes]
    m = dec(multiplier)
    st = [Decimal(0)] * n
    up = [True] * n
    for i in range(period, n):
        mid = (h[i] + lo[i]) / 2
        upper = mid + m * atr[i]
        lower = mid - m * atr[i]
        if i == period:
            st[i] = lower if c[i] > lower else upper
            up[i] = c[i] > lower
            continue
        if up[i - 1]:
            st[i] = max(lower, st[i - 1]) if c[i] > st[i - 1] else upper
        else:
            st[i] = min(upper, st[i - 1]) if c[i] < st[i - 1] else lower
        up[i] = c[i] > st[i]
    return st, up


class ExactTracker:
    def __init__(self, tracker: SLTracker) -> None:
        self.is_long = tracker.is_long
        self.mode = tracker.trail_mode
        self.value = dec(tracker.trail_value)
        self.current = dec(tracker.current_sl)
        self.peak = dec(tracker.peak_price)
        self.trough: Decimal | None = None if math.isinf(tracker.trough_price) else dec(tracker.trough_price)

    def trail(self, price: float, bars: dict[str, list[float]] | None) -> Decimal | None:
        p = dec(price)
        bars = bars or {"highs": [], "lows": [], "closes": []}
        if self.is_long:
            if p > self.peak:
                self.peak = p
            best = self.peak
        else:
            if self.trough is None or p < self.trough:
                self.trough = p
            best = self.trough
        sign = -1 if self.is_long else 1
        with localcontext() as ctx:
            ctx.prec = 50
            if self.mode == "POINTS":
                new = best + sign * self.value
            elif self.mode == "PERCENTAGE":
                new = best * (100 + sign * self.value) / 100
            elif self.mode == "ATR":
                atr = exact_atr(bars["highs"], bars["lows"], bars["closes"], 14) if bars["closes"] else [Decimal(0)]
                new = best + sign * self.value * (atr[-1] if atr else Decimal(0))
            elif self.mode == "SUPERTREND":
                if len(bars["closes"]) < 11:
                    new = Decimal(0)
                else:
                    new = exact_supertrend(bars["highs"], bars["lows"], bars["closes"], 10, 3.0)[0][-1]
            else:
                return None
        if self.is_long:
            return half_even(new, "0.01") if new > self.current else None
        return half_even(new, "0.01") if self.current == 0 or new < self.current else None


def tracker_json(tracker: SLTracker) -> dict[str, Any]:
    return {
        "position_id": tracker.position_id,
        "symbol": tracker.symbol,
        "side": tracker.side,
        "entry_price": tracker.entry_price,
        "current_sl": tracker.current_sl,
        "peak_price": tracker.peak_price,
        "trough_price": None if math.isinf(tracker.trough_price) else tracker.trough_price,
        "trail_mode": tracker.trail_mode,
        "trail_value": tracker.trail_value,
        "adjustments": tracker.adjustments,
    }


def bars_walk(rng: random.Random, n: int, start: float) -> dict[str, list[float]]:
    closes, highs, lows = [], [], []
    price = start
    for _ in range(n):
        price = round(max(1.0, price + rng.choice([-1, 1]) * rng.randint(0, 400) * 0.05), 2)
        high = round(price + rng.randint(0, 200) * 0.05, 2)
        low = round(max(0.05, price - rng.randint(0, 200) * 0.05), 2)
        closes.append(price)
        highs.append(high)
        lows.append(low)
    return {"highs": highs, "lows": lows, "closes": closes}


def series_case(bars: dict[str, list[float]], period: int, multiplier: float) -> dict[str, Any]:
    atr = compute_atr(bars["highs"], bars["lows"], bars["closes"], period)
    st, up = compute_supertrend(bars["highs"], bars["lows"], bars["closes"], period, multiplier)
    e_atr = exact_atr(bars["highs"], bars["lows"], bars["closes"], period)
    e_st, e_up = exact_supertrend(bars["highs"], bars["lows"], bars["closes"], period, multiplier)
    return {
        "bars": bars,
        "period": period,
        "multiplier": multiplier,
        "atr": atr,
        "supertrend": st,
        "uptrend": up,
        "rust_atr": [str(x) for x in e_atr],
        "rust_supertrend": [str(x) for x in e_st],
        "rust_uptrend": e_up,
    }


def record_trailing() -> None:
    rng = random.Random(5)
    sequences = []

    def run(trackers: list[SLTracker], steps: list[dict[str, Any]]) -> bool:
        """Record one sequence; ``False`` when it must be drawn again."""
        manager = TrailingSLManager()
        exact: dict[str, ExactTracker] = {}
        initial = [tracker_json(t) for t in trackers]
        for t in trackers:
            manager.add_tracker(t)
            exact[t.position_id] = ExactTracker(t)
        out = []
        for step in steps:
            if "prices" in step:
                adjustments = manager.update_all(step["prices"])
                rust = []
                for pos_id, t in manager.trackers.items():
                    price = step["prices"].get(t.symbol, 0.0)
                    if price > 0:
                        new = exact[pos_id].trail(price, None)
                        if new is not None and new != exact[pos_id].current:
                            rust.append(
                                {"position_id": pos_id, "old_sl": str(exact[pos_id].current), "new_sl": str(new)}
                            )
                            exact[pos_id].current = new
            elif "remove" in step:
                manager.remove_tracker(step["remove"])
                exact.pop(step["remove"], None)
                adjustments, rust = [], []
            else:
                adj = manager.update(step["position_id"], step["price"], **(step.get("bars") or {}))
                adjustments = [adj] if adj else []
                rust = []
                if step["position_id"] in exact:
                    e = exact[step["position_id"]]
                    new = e.trail(step["price"], step.get("bars"))
                    if new is not None and new != e.current:
                        rust.append({"position_id": step["position_id"], "old_sl": str(e.current), "new_sl": str(new)})
                        e.current = new
            python = [
                {
                    "position_id": a.position_id,
                    "old_sl": a.old_sl,
                    "new_sl": a.new_sl,
                    "trigger_price": a.trigger_price,
                    "mode": a.mode,
                }
                for a in adjustments
            ]
            record: dict[str, Any] = {
                "step": step,
                "adjustments": python,
                "trackers": [tracker_json(t) for t in manager.trackers.values()],
            }
            same = len(rust) == len(python) and all(
                r["position_id"] == p["position_id"]
                and Decimal(r["new_sl"]) == dec(p["new_sl"])
                and Decimal(r["old_sl"]) == dec(p["old_sl"])
                for r, p in zip(rust, python, strict=True)
            )
            if not same:
                record["register"] = EXACT
                record["rust"] = rust
                # Keep the exact trackers on the Rust path from here on.
            out.append(record)
        sequence = {"trackers": initial, "steps": out}
        if not clean(sequence):
            return False
        sequences.append(sequence)
        return True

    def tracker(pid: str, symbol: str, side: str, entry: float, sl: float, mode: str, value: float) -> SLTracker:
        return SLTracker(
            position_id=pid,
            symbol=symbol,
            side=side,
            entry_price=entry,
            current_sl=sl,
            trail_mode=mode,
            trail_value=value,
        )

    run(
        [tracker("p1", "NIFTY", "BUY", 24000.0, 23900.0, "POINTS", 100.0)],
        [
            {"position_id": "p1", "price": 24200.0},
            {"position_id": "p1", "price": 24050.0},
            {"position_id": "p1", "price": 24200.0},
            {"position_id": "p1", "price": 24333.35},
            {"position_id": "nope", "price": 1.0},
        ],
    )
    run(
        [tracker("s1", "BANKNIFTY", "SELL", 51000.0, 0.0, "PERCENTAGE", 0.5)],
        [
            {"position_id": "s1", "price": 51000.0},
            {"position_id": "s1", "price": 50800.0},
            {"position_id": "s1", "price": 50900.0},
            {"position_id": "s1", "price": 50123.45},
        ],
    )
    run(
        [
            tracker("a", "X", "BUY", 100.0, 0.0, "PERCENTAGE", 1.5),
            tracker("b", "Y", "sell", 200.0, 210.0, "POINTS", 2.5),
            tracker("c", "X", "BUY", 100.0, 95.0, "FOO", 1.0),
            tracker("d", "Z", "BUY", 0.0, 0.0, "POINTS", 0.0),
        ],
        [
            {"prices": {"X": 101.0, "Y": 199.0, "Z": 5.0}},
            {"prices": {"X": 101.0, "Y": 0.0}},
            {"prices": {"X": 103.27, "Y": 190.13, "Z": 4.0}},
            {"remove": "a"},
            {"prices": {"X": 150.0, "Y": 180.0}},
            {"remove": "missing"},
        ],
    )
    for mode in ("ATR", "SUPERTREND"):
        for side in ("BUY", "SELL"):
            drawn = 0
            while drawn < 4:
                start = round(rng.uniform(100, 3000), 1)
                bars = bars_walk(rng, rng.choice([5, 11, 15, 30]), start)
                t = tracker(
                    "q",
                    "Q",
                    side,
                    start,
                    0.0 if side == "SELL" else round(start * 0.9, 2),
                    mode,
                    rng.choice([1.0, 1.5, 2.0]),
                )
                steps = []
                for k in range(3, len(bars["closes"]) + 1, max(1, len(bars["closes"]) // 6)):
                    window = {key: values[:k] for key, values in bars.items()}
                    steps.append({"position_id": "q", "price": window["closes"][-1], "bars": window})
                drawn += run([t], steps)
    drawn = 0
    while drawn < 40:
        side = rng.choice(["BUY", "SELL"])
        mode = rng.choice(["POINTS", "PERCENTAGE"])
        entry = round(rng.uniform(10, 5000), 2)
        t = tracker(
            "r",
            "R",
            side,
            entry,
            0.0 if rng.random() < 0.5 else round(entry * rng.uniform(0.9, 1.1), 2),
            mode,
            round(rng.uniform(0.05, 5), rng.choice([1, 2, 3])),
        )
        prices = [round(entry * rng.uniform(0.9, 1.1), 2) for _ in range(8)]
        drawn += run([t], [{"position_id": "r", "price": p} for p in prices])

    raw = []
    for side in ("BUY", "SELL"):
        for mode in ("POINTS", "PERCENTAGE", "ATR", "SUPERTREND", "FOO"):
            t = tracker("raw", "R", side, 100.0, 0.0, mode, 2.0)
            e = ExactTracker(t)
            python = calculate_trailing_sl(t, 98.5)
            exact = e.trail(98.5, None)
            case: dict[str, Any] = {
                "tracker": tracker_json(
                    SLTracker(
                        position_id="raw", symbol="R", side=side, entry_price=100.0, trail_mode=mode, trail_value=2.0
                    )
                ),
                "price": 98.5,
                "python": python,
                "after": tracker_json(t),
            }
            if (exact is None) != (python is None) or (exact is not None and exact != dec(python)):
                case["register"] = EXACT
                case["rust"] = None if exact is None else str(exact)
            raw.append(case)

    series = []
    for n, period, mult in [
        (1, 3, 3.0),
        (2, 3, 3.0),
        (3, 3, 3.0),
        (4, 3, 3.0),
        (20, 5, 2.0),
        (40, 10, 3.0),
        (40, 14, 1.5),
        (12, 1, 3.0),
    ]:
        case = series_case(bars_walk(rng, n, 500.0), period, mult)
        while not clean(case):
            case = series_case(bars_walk(rng, n, 500.0), period, mult)
        series.append(case)
    write("trailing.json", {"sequences": sequences, "raw": raw, "series": series})


def main() -> None:
    record_accounts()
    record_allocation()
    record_plans()
    record_positions()
    record_sessions()
    record_admission()
    record_snapshot()
    record_risk()
    record_trailing()


if __name__ == "__main__":
    main()
