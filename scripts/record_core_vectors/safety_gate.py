"""Record golden vectors for flinttrade-core's order gate.

``flinttrade_core::safety::gate`` ports the one-shot ``SafetyContext`` that
``flinttrade_engine.safety.gate_order`` mints and the broker router checks
before every broker write. This script drives the real Python with a fixed
secret, a fixed clock, fixed random gate bytes and a stand-in backend lease
proof, and writes ``crates/core/tests/vectors/safety/gate.json``:

    canonical  payloads (Order models and plain mappings) with the exact
               canonical JSON the order hash is taken over, and the hash
    mint       gate_order and gate_broker_write calls: the refusal Python
               raised, or every field of the context it minted, with the
               exact text the HMAC signed
    verify     SafetyContext.verify against the live request, the order, the
               resolved account, the clock and a rotated secret
    tamper     SafetyContext.verify after one signed field of the context
               itself was edited (dataclasses.replace)
    ledger     SafetyGate.consume sequences on a fixed wall clock
    boundary   BrokerRouter._verify_safety (backend proof, verify, one-shot
               consume) in sequences, on a stand-in router
    admit      the live-order route's admission: SafetySystem.check_order
               (L5, L4, L1, L2, L3) and then gate_order, with the sentence
               the route answers when a layer refuses or the order is
               malformed

Times are recorded as ISO text with microseconds; the wall clock of the
ledger as the float seconds Python was given. Bytes are lower-case hex.

The recorder only reads Python and may be run again at any time::

    python scripts/record_core_vectors/safety_gate.py
"""

from __future__ import annotations

import base64
import dataclasses
import json
import logging
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from datetime import UTC, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from uuid import UUID

import flinttrade_native

import flinttrade_engine.safety as safety_module
from flinttrade_core.backend_instance import BackendLeaseUnavailable
from flinttrade_core.exceptions import SafetyBypassError
from flinttrade_core.models import Order
from flinttrade_engine.request_context import RequestContext
from flinttrade_engine.safety import (
    GATED_WRITE_VERBS,
    SafetyConfig,
    SafetyContext,
    SafetyGate,
    SafetySystem,
    gate_broker_write,
    gate_order,
    set_safety_gate_secret,
)
from flinttrade_gateway.router import BrokerRouter

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "safety"

SECRET = bytes(range(0x40, 0x60))
ROTATED = bytes(range(0x60, 0x80))
INCARNATION = "3f2a9c1e-5b7d-4e8f-9a10-2c3d4e5f6a7b"
OTHER_INCARNATION = "0b1c2d3e-4f50-4617-8899-aabbccddeeff"
NOW = datetime(2026, 12, 21, 5, 40, 12, 345678, tzinfo=UTC)
GATE = bytes(range(18))


def write(name: str, value: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, indent=None, separators=(",", ":"), allow_nan=False)
    (OUT / name).write_text(text + "\n", encoding="utf-8")
    print(f"wrote {name}")


def raised(exc: BaseException) -> dict[str, Any]:
    return {"raises": type(exc).__name__, "message": str(exc)}


def iso(moment: datetime) -> str:
    return moment.astimezone(UTC).isoformat(timespec="microseconds")


# ---------------------------------------------------------------------------
# Stand-ins for the process: the clock, the random gate id, the lease proof
# ---------------------------------------------------------------------------


def stand_in_proof(proof: object) -> object:
    """The lease check, with ``None`` as the only proof that is not held."""
    if proof is None:
        raise BackendLeaseUnavailable
    return proof


def proof(incarnation: str = INCARNATION) -> SimpleNamespace:
    return SimpleNamespace(incarnation=UUID(incarnation))


@contextmanager
def process(now: datetime, gate: bytes = GATE) -> Iterator[None]:
    """Fix the wall clock and the gate id's 18 random bytes."""

    class Clock(datetime):
        @classmethod
        def now(cls, tz: Any = None) -> datetime:  # type: ignore[override]
            return now.astimezone(tz) if tz is not None else now.replace(tzinfo=None)

    saved = (safety_module.datetime, safety_module.secrets, safety_module.require_backend_lease_proof)
    safety_module.datetime = Clock  # type: ignore[misc]
    safety_module.secrets = SimpleNamespace(  # type: ignore[assignment]
        token_urlsafe=lambda n: base64.urlsafe_b64encode(gate[:n]).rstrip(b"=").decode("ascii")
    )
    safety_module.require_backend_lease_proof = stand_in_proof  # type: ignore[assignment]
    try:
        yield
    finally:
        safety_module.datetime, safety_module.secrets, safety_module.require_backend_lease_proof = saved


def material(ctx: SafetyContext) -> str:
    """The exact text ``_hmac_canonical`` signs, rebuilt from the context."""
    return json.dumps(
        [
            ctx.gate_id,
            ctx.order_hash,
            ctx.mode,
            ctx.user_jti,
            ctx.adapter_id,
            ctx.account_id,
            ctx.actor_type,
            ctx.intent_source,
            ctx.external_nonce_hash,
            list(ctx.failover_allowed_adapters),
            ctx.expires_at.astimezone(UTC).isoformat(),
            ctx.backend_incarnation,
        ],
        separators=(",", ":"),
        ensure_ascii=False,
    )


def context_json(ctx: SafetyContext) -> dict[str, Any]:
    return {
        "gate_id": ctx.gate_id,
        "order_hash": ctx.order_hash,
        "mode": ctx.mode,
        "user_jti": ctx.user_jti,
        "adapter_id": ctx.adapter_id,
        "account_id": ctx.account_id,
        "actor_type": ctx.actor_type,
        "intent_source": ctx.intent_source,
        "external_nonce_hash": ctx.external_nonce_hash,
        "failover_allowed_adapters": list(ctx.failover_allowed_adapters),
        "expires_at": ctx.expires_at.astimezone(UTC).isoformat(),
        "backend_incarnation": ctx.backend_incarnation,
        "material": material(ctx),
        "signature": ctx.signature.hex(),
    }


# ---------------------------------------------------------------------------
# Payloads
# ---------------------------------------------------------------------------


def order_payload(**fields: Any) -> dict[str, Any]:
    """An Order model's fields as recorded: every one, defaults included."""
    model = Order(**fields)
    return {"kind": "order", "fields": json.loads(json.dumps(model.__dict__, default=str)), "model": model}


def map_payload(value: dict[str, Any]) -> dict[str, Any]:
    return {"kind": "map", "fields": value, "model": value}


def payload_json(payload: dict[str, Any]) -> dict[str, Any]:
    return {"kind": payload["kind"], "fields": payload["fields"]}


ORDERS: dict[str, dict[str, Any]] = {
    "market buy": order_payload(symbol="RELIANCE", action="BUY"),
    "limit sell": order_payload(
        symbol="NIFTY26DEC24000CE",
        action="SELL",
        exchange="NFO",
        product="NRML",
        pricetype="LIMIT",
        quantity="75",
        price="112.35",
        validity="DAY",
        market_protection=True,
        exit_only=True,
    ),
    "advanced legs": order_payload(
        symbol="BANKNIFTY26DECFUT",
        action="BUY",
        exchange="NFO",
        pricetype="SL",
        quantity="30",
        price="51210.5",
        trigger_price="51200",
        target_price="51400",
        stop_loss_price="51100",
        trailing_jump="5",
        price1="51300",
        trigger_price1="51290",
        quantity1="30",
        entry_trigger_type="LTP",
        amo_time="OPEN",
    ),
    "text to escape": order_payload(
        symbol="TATAMOTORS",
        action="BUY",
        strategy='Flint "swing" \\ \u00e9t\u00e9 \u20b9 \U0001f680',
        admission_note="line one\nline two\ttab\r\b\f\x00\x1f\x7f end",
    ),
    "dict body": map_payload(
        {
            "symbol": "SBIN",
            "action": "BUY",
            "exchange": "NSE",
            "quantity": 10,
            "price": "812.4",
            "flags": [True, False, None, -3, 0],
            "nested": {"z": "last", "a": "first", "\u00fc": "non-ascii key"},
            "note": "\u0928\u092e\u0938\u094d\u0924\u0947 \U0001d11e",
        }
    ),
    "dict body reordered": map_payload(
        {
            "price": "812.4",
            "note": "\u0928\u092e\u0938\u094d\u0924\u0947 \U0001d11e",
            "nested": {"\u00fc": "non-ascii key", "a": "first", "z": "last"},
            "flags": [True, False, None, -3, 0],
            "quantity": 10,
            "exchange": "NSE",
            "action": "BUY",
            "symbol": "SBIN",
        }
    ),
    "empty map": map_payload({}),
    "cancel all": map_payload({"_op": "cancel_all_orders", "segment": "DERIVATIVE"}),
    "exit all": map_payload({"_op": "exit_all_positions"}),
    "op missing": map_payload({"segment": "EQUITY"}),
    "op number": map_payload({"_op": 7}),
}


def canonical_vectors() -> list[dict[str, Any]]:
    out = []
    for name, payload in ORDERS.items():
        model = payload["model"]
        data = model if isinstance(model, dict) else model.__dict__
        text = json.dumps(data, sort_keys=True, separators=(",", ":"), default=str)
        out.append(
            {
                "name": name,
                "payload": payload_json(payload),
                "canonical": text,
                "order_hash": SafetyContext.order_hash_for(model),
            }
        )
    return out


# ---------------------------------------------------------------------------
# Requests
# ---------------------------------------------------------------------------


def nonce_hash(nonce: str) -> str:
    import hashlib

    return hashlib.sha256(nonce.encode("utf-8")).hexdigest()


REQUESTS: dict[str, RequestContext] = {
    "human live": RequestContext(jti="jti-7c1f", actor_type="human", actor_id="owner", mode="live"),
    "human practice": RequestContext(jti="jti-7c1f", actor_type="human", actor_id="owner", mode="practice"),
    "agent practice": RequestContext(
        jti="jti-\u00f1-\u20b9", actor_type="agent", actor_id="assistant", mode="practice"
    ),
    "agent live": RequestContext(jti="jti-7c1f", actor_type="agent", actor_id="owner", mode="live"),
    "other jti": RequestContext(jti="jti-0000", actor_type="human", actor_id="owner", mode="live"),
    "other actor id": RequestContext(jti="jti-7c1f", actor_type="human", actor_id="someone", mode="live"),
    "webhook": RequestContext(
        jti="jti-hook",
        actor_type="external_intent",
        actor_id="tv",
        mode="live",
        intent_source="webhook:tradingview",
        external_nonce_hash=nonce_hash("nonce-1"),
    ),
    "webhook other source": RequestContext(
        jti="jti-hook",
        actor_type="external_intent",
        actor_id="tv",
        mode="live",
        intent_source="webhook:other",
        external_nonce_hash=nonce_hash("nonce-1"),
    ),
    "webhook other nonce": RequestContext(
        jti="jti-hook",
        actor_type="external_intent",
        actor_id="tv",
        mode="live",
        intent_source="webhook:tradingview",
        external_nonce_hash=nonce_hash("nonce-2"),
    ),
    "webhook no nonce": RequestContext(
        jti="jti-hook",
        actor_type="external_intent",
        actor_id="tv",
        mode="live",
        intent_source="webhook:tradingview",
    ),
    "escaped jti": RequestContext(
        jti='j"t\\i\n\t\x01\x7f\u00e9\U0001f680', actor_type="human", actor_id="owner", mode="live"
    ),
    "explore": RequestContext(jti="jti-7c1f", actor_type="human", actor_id="owner", mode="explore"),
}


def request_json(ctx: RequestContext) -> dict[str, Any]:
    return {
        "jti": ctx.jti,
        "actor_type": ctx.actor_type,
        "actor_id": ctx.actor_id,
        "mode": ctx.mode,
        "intent_source": ctx.intent_source,
        "external_nonce_hash": ctx.external_nonce_hash,
    }


# ---------------------------------------------------------------------------
# Minting
# ---------------------------------------------------------------------------


@dataclasses.dataclass
class Mint:
    name: str
    payload: str
    request: str
    adapter_id: str = "dhan"
    verb: str | None = None
    account_id: str | None = None
    actor_type: str | None = None
    intent_source: str | None = None
    external_nonce: str | None = None
    failover: tuple[str, ...] = ()
    ttl_seconds: int | None = None
    incarnation: str | None = INCARNATION
    now: datetime = NOW
    gate: bytes = GATE

    def kwargs(self) -> dict[str, Any]:
        kwargs: dict[str, Any] = {"backend_lease_proof": proof(self.incarnation) if self.incarnation else None}
        for key in ("account_id", "actor_type", "intent_source", "external_nonce", "ttl_seconds"):
            value = getattr(self, key)
            if value is not None:
                kwargs[key] = value
        if self.failover:
            kwargs["failover_allowed_adapters"] = self.failover
        return kwargs

    def call(self) -> SafetyContext:
        request = REQUESTS[self.request]
        model = ORDERS[self.payload]["model"]
        with process(self.now, self.gate):
            if self.verb is not None:
                return gate_broker_write(self.verb, model, request, self.adapter_id, **self.kwargs())
            return gate_order(model, request, self.adapter_id, **self.kwargs())

    def as_json(self) -> dict[str, Any]:
        return {
            "name": self.name,
            "payload": payload_json(ORDERS[self.payload]),
            "request": request_json(REQUESTS[self.request]),
            "adapter_id": self.adapter_id,
            "verb": self.verb,
            "account_id": self.account_id,
            "actor_type": self.actor_type,
            "intent_source": self.intent_source,
            "external_nonce": self.external_nonce,
            "failover_allowed_adapters": list(self.failover),
            "ttl_seconds": self.ttl_seconds,
            "backend_incarnation": self.incarnation,
            "now": iso(self.now),
            "gate_bytes": self.gate.hex(),
        }


MINTS = [
    Mint("human live market order", "market buy", "human live"),
    Mint("practice limit sell on an account", "limit sell", "human practice", adapter_id="upstox", account_id="main"),
    Mint("agent with non-ASCII jti", "advanced legs", "agent practice", account_id="sub:desk"),
    Mint("text the canonical form escapes", "text to escape", "escaped jti"),
    Mint("dict body", "dict body", "human live"),
    Mint("empty map", "empty map", "human live"),
    Mint("actor type given and matching", "market buy", "agent live", actor_type="agent"),
    Mint("actor type mismatch", "market buy", "agent live", actor_type="human"),
    Mint("actor type mismatch on a webhook", "market buy", "webhook", actor_type="agent"),
    Mint("intent source matching", "market buy", "webhook", intent_source="webhook:tradingview"),
    Mint("intent source given, request has none", "market buy", "human live", intent_source="webhook:tradingview"),
    Mint("intent source mismatch", "market buy", "webhook", intent_source="webhook:other"),
    Mint("external nonce matching", "limit sell", "webhook", external_nonce="nonce-1"),
    Mint("external nonce mismatch", "limit sell", "webhook", external_nonce="nonce-2"),
    Mint("external nonce, request carries no hash", "limit sell", "webhook no nonce", external_nonce="nonce-1"),
    Mint("non-ASCII external nonce", "limit sell", "webhook no nonce", external_nonce="n\u00f6nce \U0001f680"),
    Mint("webhook without a nonce argument", "limit sell", "webhook"),
    Mint("failover allow list", "market buy", "human live", failover=("upstox", "groww", "kotakneo")),
    Mint("ttl 30", "market buy", "human live", ttl_seconds=30),
    Mint("ttl 0", "market buy", "human live", ttl_seconds=0),
    Mint("negative ttl", "market buy", "human live", ttl_seconds=-5),
    Mint("whole second clock", "market buy", "human live", now=datetime(2026, 12, 21, 6, 0, 0, tzinfo=UTC)),
    Mint("other gate bytes", "market buy", "human live", gate=bytes(range(200, 218))),
    Mint("gate bytes with url-safe characters", "market buy", "human live", gate=bytes([0xFB, 0xFF, 0xBF] * 6)),
    Mint("other incarnation", "market buy", "human live", incarnation=OTHER_INCARNATION),
    Mint("no backend lease", "market buy", "human live", incarnation=None),
    Mint("no backend lease before an actor mismatch", "market buy", "agent live", actor_type="human", incarnation=None),
    Mint("explore mode", "market buy", "explore"),
    Mint("broker write cancel all", "cancel all", "human live", verb="cancel_all_orders"),
    Mint("broker write exit all", "exit all", "agent live", verb="exit_all_positions", account_id="main"),
    Mint("broker write unknown verb", "cancel all", "human live", verb="place_order"),
    Mint("broker write op mismatch", "cancel all", "human live", verb="exit_all_positions"),
    Mint("broker write op missing", "op missing", "human live", verb="cancel_all_orders"),
    Mint("broker write op not text", "op number", "human live", verb="cancel_all_orders"),
    Mint("broker write without a lease", "cancel all", "human live", verb="place_order", incarnation=None),
    Mint("broker write actor mismatch", "cancel all", "agent live", verb="cancel_all_orders", actor_type="human"),
]


def mint_vectors() -> list[dict[str, Any]]:
    out = []
    for mint in MINTS:
        entry = mint.as_json()
        try:
            entry["context"] = context_json(mint.call())
        except (SafetyBypassError, ValueError) as exc:
            entry["raised"] = raised(exc)
        out.append(entry)
    return out


# ---------------------------------------------------------------------------
# Verification
# ---------------------------------------------------------------------------


def verify(
    ctx: SafetyContext,
    payload: str,
    request: str,
    adapter_id: str,
    account_id: str,
    now: datetime,
    secret: bytes = SECRET,
) -> bool:
    set_safety_gate_secret(secret)
    try:
        with process(now):
            return ctx.verify(ORDERS[payload]["model"], REQUESTS[request], adapter_id, account_id)
    finally:
        set_safety_gate_secret(SECRET)


def micro(seconds: int = 0, micros: int = 0) -> timedelta:
    return timedelta(seconds=seconds, microseconds=micros)


VERIFY_BASES = {
    "human live market order": Mint("base", "market buy", "human live"),
    "webhook with nonce": Mint("base", "limit sell", "webhook", account_id="main", external_nonce="nonce-1"),
    "dict body": Mint("base", "dict body", "human live", adapter_id="upstox", account_id="main"),
    "nonce signed without a request hash": Mint("base", "limit sell", "webhook no nonce", external_nonce="nonce-1"),
    "negative ttl": Mint("base", "market buy", "human live", ttl_seconds=-5),
}


def verify_vectors() -> list[dict[str, Any]]:
    out = []
    for base_name, base in VERIFY_BASES.items():
        ctx = base.call()
        adapter, account = base.adapter_id, base.account_id or "default"
        expires = ctx.expires_at
        variants: list[tuple[str, dict[str, Any]]] = [
            ("as minted", {}),
            ("a moment later", {"now": NOW + micro(1)}),
            ("one microsecond before expiry", {"now": expires - micro(micros=1)}),
            ("at expiry", {"now": expires}),
            ("after expiry", {"now": expires + micro(5)}),
            ("before it was minted", {"now": NOW - micro(3600)}),
            ("other order", {"payload": "limit sell" if base.payload != "limit sell" else "market buy"}),
            ("other adapter", {"adapter_id": "groww"}),
            ("other account", {"account_id": "other"}),
            ("default account", {"account_id": "default"}),
            ("other mode", {"request": "human practice"}),
            ("other jti", {"request": "other jti"}),
            ("other actor id", {"request": "other actor id"}),
            ("other actor type", {"request": "agent live"}),
            ("webhook request", {"request": "webhook"}),
            ("other intent source", {"request": "webhook other source"}),
            ("other nonce", {"request": "webhook other nonce"}),
            ("no nonce", {"request": "webhook no nonce"}),
            ("rotated secret", {"secret": ROTATED}),
        ]
        if base.payload == "dict body":
            variants.append(("same body, keys in another order", {"payload": "dict body reordered"}))
        for name, change in variants:
            args = {
                "payload": base.payload,
                "request": base.request,
                "adapter_id": adapter,
                "account_id": account,
                "now": NOW,
                "secret": SECRET,
            }
            args.update(change)
            result = verify(ctx, **args)
            out.append(
                {
                    "name": f"{base_name}: {name}",
                    "mint": base.as_json(),
                    "payload": payload_json(ORDERS[args["payload"]]),
                    "request": request_json(REQUESTS[args["request"]]),
                    "adapter_id": args["adapter_id"],
                    "account_id": args["account_id"],
                    "now": iso(args["now"]),
                    "rotated_secret": args["secret"] == ROTATED,
                    "verified": result,
                }
            )
    return out


def flipped(signature: bytes) -> bytes:
    return bytes([signature[0] ^ 0x01]) + signature[1:]


TAMPERS: list[tuple[str, Callable[[SafetyContext], dict[str, Any]], dict[str, Any]]] = [
    ("nothing edited", lambda ctx: {}, {}),
    ("signature bit flipped", lambda ctx: {"signature": flipped(ctx.signature)}, {}),
    ("signature truncated", lambda ctx: {"signature": ctx.signature[:31]}, {}),
    ("gate id edited", lambda ctx: {"gate_id": "B" + ctx.gate_id[1:]}, {}),
    (
        "order hash swapped with the request's order",
        lambda ctx: {"order_hash": SafetyContext.order_hash_for(ORDERS["limit sell"]["model"])},
        {"payload": "limit sell"},
    ),
    ("mode edited to match the request", lambda ctx: {"mode": "practice"}, {"request": "human practice"}),
    ("jti edited to match the request", lambda ctx: {"user_jti": "jti-0000"}, {"request": "other jti"}),
    ("adapter edited to match", lambda ctx: {"adapter_id": "groww"}, {"adapter_id": "groww"}),
    ("account edited to match", lambda ctx: {"account_id": "other"}, {"account_id": "other"}),
    ("actor type edited to match", lambda ctx: {"actor_type": "agent"}, {"request": "agent live"}),
    ("failover list edited", lambda ctx: {"failover_allowed_adapters": ("upstox",)}, {}),
    ("failover list reordered", lambda ctx: {"failover_allowed_adapters": ("groww", "upstox")}, {}),
    ("expiry extended", lambda ctx: {"expires_at": ctx.expires_at + timedelta(seconds=60)}, {}),
    ("expiry moved by a microsecond", lambda ctx: {"expires_at": ctx.expires_at + micro(micros=1)}, {}),
    ("backend incarnation edited", lambda ctx: {"backend_incarnation": OTHER_INCARNATION}, {}),
]


def tamper_vectors() -> list[dict[str, Any]]:
    base = Mint("base", "market buy", "human live", failover=("upstox", "groww"))
    ctx = base.call()
    out = []
    for name, edit, change in TAMPERS:
        fields = edit(ctx)
        edited = dataclasses.replace(ctx, **fields)
        args = {
            "payload": base.payload,
            "request": base.request,
            "adapter_id": base.adapter_id,
            "account_id": "default",
            "now": NOW,
        }
        args.update(change)
        recorded_fields = {
            key: (
                value.hex()
                if isinstance(value, bytes)
                else list(value)
                if isinstance(value, tuple)
                else value.astimezone(UTC).isoformat()
                if isinstance(value, datetime)
                else value
            )
            for key, value in fields.items()
        }
        out.append(
            {
                "name": name,
                "mint": base.as_json(),
                "context": context_json(ctx),
                "edit": recorded_fields,
                "payload": payload_json(ORDERS[args["payload"]]),
                "request": request_json(REQUESTS[args["request"]]),
                "adapter_id": args["adapter_id"],
                "account_id": args["account_id"],
                "now": iso(args["now"]),
                "verified": verify(edited, **args),
            }
        )
    return out


# ---------------------------------------------------------------------------
# The one-shot ledger
# ---------------------------------------------------------------------------


@contextmanager
def wall_clock(clock: list[float]) -> Iterator[None]:
    saved = safety_module.time
    safety_module.time = SimpleNamespace(time=lambda: clock[0])  # type: ignore[assignment]
    try:
        yield
    finally:
        safety_module.time = saved


LEDGER_SEQUENCES: list[tuple[str, list[tuple[str, float, float | None]]]] = [
    ("first use, then a replay", [("g1", 1000.0, None), ("g1", 1000.5, None), ("g2", 1000.5, None)]),
    (
        "a marker held for its ttl",
        [("g1", 1000.0, None), ("g1", 1059.5, None), ("g1", 1060.0, None), ("g1", 1061.0, None)],
    ),
    ("a short ttl", [("g1", 50.0, 10.0), ("g1", 59.75, 10.0), ("g1", 60.0, 10.0), ("g1", 60.25, 10.0)]),
    ("a zero ttl", [("g1", 5.0, 0.0), ("g1", 5.0, 0.0)]),
    ("a negative ttl", [("g1", 5.0, -1.0), ("g1", 5.0, -1.0)]),
    ("ids are compared whole", [("abc", 1.0, None), ("abcd", 1.0, None), ("ab", 1.0, None), ("abc", 1.0, None)]),
    ("the clock going back", [("g1", 1000.0, None), ("g1", 900.0, None), ("g2", 900.0, None)]),
]


def ledger_vectors() -> list[dict[str, Any]]:
    out = []
    for name, steps in LEDGER_SEQUENCES:
        gate = SafetyGate()
        clock = [0.0]
        recorded = []
        with wall_clock(clock):
            for gate_id, now, ttl in steps:
                clock[0] = now
                result = gate.consume(gate_id) if ttl is None else gate.consume(gate_id, ttl)
                recorded.append({"gate_id": gate_id, "now": now, "ttl": ttl, "consumed": result})
        out.append({"name": name, "steps": recorded})

    # Pruning: more than 256 markers are held, then the expired ones go.
    gate = SafetyGate()
    clock = [0.0]
    steps = []
    with wall_clock(clock):
        for index in range(300):
            clock[0] = float(index)
            steps.append(
                {"gate_id": f"g{index}", "now": float(index), "ttl": None, "consumed": gate.consume(f"g{index}")}
            )
        for gate_id, now in (("g299", 300.0), ("g0", 300.0), ("g250", 300.0), ("g250", 301.0), ("g240", 301.0)):
            clock[0] = now
            steps.append({"gate_id": gate_id, "now": now, "ttl": None, "consumed": gate.consume(gate_id)})
        held = len(gate._consumed)
    out.append({"name": "more than 256 markers", "steps": steps, "held_after": held})
    return out


# ---------------------------------------------------------------------------
# The broker boundary
# ---------------------------------------------------------------------------


class StandInRouter:
    """The router's own boundary methods, on a stand-in with a real ledger."""

    _verify_safety = BrokerRouter._verify_safety
    _require_backend_proof = BrokerRouter._require_backend_proof

    def __init__(self, incarnation: str | None, gate: SafetyGate) -> None:
        self._backend_lease_proof = proof(incarnation) if incarnation else None
        self._consume_gate = gate.consume
        self.revoked = False

    def revoke_and_drain(self, timeout: float = 0) -> None:
        self.revoked = True


BOUNDARY = [
    (
        "verified, then replayed",
        [
            ("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE),
            ("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE),
        ],
        [("market buy", "human live", "dhan", "default", NOW), ("market buy", "human live", "dhan", "default", NOW)],
    ),
    (
        "a refused check consumes nothing",
        [
            ("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE),
            ("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE),
        ],
        [("limit sell", "human live", "dhan", "default", NOW), ("market buy", "human live", "dhan", "default", NOW)],
    ),
    (
        "the router's incarnation changed",
        [("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE)],
        [("market buy", "human live", "dhan", "default", NOW)],
    ),
    (
        "the router holds no lease",
        [("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE)],
        [("market buy", "human live", "dhan", "default", NOW)],
    ),
    (
        "expired at the boundary",
        [("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE)],
        [("market buy", "human live", "dhan", "default", NOW + timedelta(seconds=10))],
    ),
    (
        "two gates",
        [
            ("market buy", INCARNATION, "human live", "dhan", "default", NOW, GATE),
            ("limit sell", INCARNATION, "human live", "dhan", "default", NOW, bytes(range(1, 19))),
        ],
        [("market buy", "human live", "dhan", "default", NOW), ("limit sell", "human live", "dhan", "default", NOW)],
    ),
]

ROUTER_INCARNATION = {
    "the router's incarnation changed": OTHER_INCARNATION,
    "the router holds no lease": None,
}


def boundary_vectors() -> list[dict[str, Any]]:
    out = []
    for name, mints, checks in BOUNDARY:
        gate = SafetyGate()
        router_incarnation = ROUTER_INCARNATION.get(name, INCARNATION)
        router = StandInRouter(INCARNATION, gate)
        router._backend_lease_proof = proof(router_incarnation) if router_incarnation else None
        steps = []
        clock = [NOW.timestamp()]
        for (payload, incarnation, request, adapter, account, now, gate_bytes), check in zip(
            mints, checks, strict=True
        ):
            minted = Mint(
                "step",
                payload,
                request,
                adapter_id=adapter,
                account_id=account,
                incarnation=incarnation,
                now=now,
                gate=gate_bytes,
            )
            ctx = minted.call()
            c_payload, c_request, c_adapter, c_account, c_now = check
            clock[0] = c_now.timestamp()
            with process(c_now), wall_clock(clock):
                try:
                    router._verify_safety(REQUESTS[c_request], ORDERS[c_payload]["model"], ctx, c_adapter, c_account)
                    result: dict[str, Any] = {"passed": True}
                except SafetyBypassError as exc:
                    result = raised(exc)
            steps.append(
                {
                    "mint": minted.as_json(),
                    "payload": payload_json(ORDERS[c_payload]),
                    "request": request_json(REQUESTS[c_request]),
                    "adapter_id": c_adapter,
                    "account_id": c_account,
                    "now": iso(c_now),
                    "result": result,
                }
            )
        out.append({"name": name, "router_incarnation": router_incarnation, "steps": steps, "revoked": router.revoked})
    return out


# ---------------------------------------------------------------------------
# The live-order route's admission: check_order, then gate_order
# ---------------------------------------------------------------------------

MONDAY = datetime(2026, 12, 21, 11, 0, tzinfo=safety_module.IST)


class Scheduler:
    """What ``_market_calendar`` reads: a scheduler with no holidays."""

    def session_calendar(self) -> Any:
        return flinttrade_native.SessionCalendar(holidays=[])


def admit_order(**fields: Any) -> Order:
    base: dict[str, Any] = {
        "symbol": "RELIANCE",
        "action": "BUY",
        "exchange": "NSE",
        "product": "MIS",
        "pricetype": "LIMIT",
        "quantity": "10",
        "price": "2450.5",
    }
    base.update(fields)
    return Order(**base)


def route_admission(
    system: SafetySystem,
    order: Order,
    request: RequestContext,
    state: dict[str, Any],
    mint: Mint,
) -> dict[str, Any]:
    """``_admit_and_route_live_order`` up to the gate, without its I/O."""
    try:
        results = system.check_order(
            order,
            selector="dhan:main",
            positions=[],
            used_margin=state["used_margin"],
            total_balance=state["total_balance"],
            daily_pnl=state["daily_pnl"],
            starting_capital=state["starting_capital"],
            ltp=state["ltp"],
            net_delta=state["net_delta"],
            net_vega=state["net_vega"],
            at=MONDAY,
            expiry_calendar=None,
            market_calendar=Scheduler(),
        )
    except ValueError:
        message = "Order validation failed"
        raw_quantity = order.quantity
        try:
            if not float(raw_quantity).is_integer():
                message = "Invalid order quantity"
        except TypeError, ValueError:
            message = "Invalid order quantity"
        return {"invalid": {"status": 400, "message": message}}
    blocked = next((r for r in results if not r.passed), None)
    if blocked is not None:
        return {
            "blocked": {
                "status": 403,
                "layer": blocked.layer,
                "reason": blocked.reason,
                "message": f"Order blocked by safety system [{blocked.layer}]: {blocked.reason}",
            }
        }
    with process(mint.now, mint.gate):
        try:
            ctx = gate_order(order, request, "dhan", **mint.kwargs())
        except SafetyBypassError as exc:
            return {"raised": raised(exc)}
    return {"context": context_json(ctx)}


ADMIT_STATE = {
    "ltp": 2450.0,
    "used_margin": 10_000.0,
    "total_balance": 100_000.0,
    "daily_pnl": 0.0,
    "starting_capital": 100_000.0,
    "net_delta": 0.0,
    "net_vega": 0.0,
}

ADMITS: list[tuple[str, dict[str, Any], dict[str, Any], str | None, str, dict[str, Any]]] = [
    ("every layer passes", {}, {}, None, "human live", {}),
    ("kill switch latched", {}, {}, "manual stop", "human live", {}),
    ("daily hard stop", {}, {"daily_pnl": -20_000.0}, None, "human live", {}),
    ("quantity above the exchange limit", {"quantity": "60000"}, {}, None, "human live", {}),
    ("price outside the band", {"price": "2700"}, {}, None, "human live", {}),
    ("margin at the limit", {}, {"used_margin": 60_000.0}, None, "human live", {}),
    ("net delta above the limit", {}, {"net_delta": 600.0}, None, "human live", {}),
    ("quantity not whole", {"quantity": "1.5"}, {}, None, "human live", {}),
    ("quantity not a number", {"quantity": "ten"}, {}, None, "human live", {}),
    ("price not a number", {"price": "abc"}, {}, None, "human live", {}),
    ("passes, then an actor mismatch at the gate", {}, {}, None, "agent live", {"actor_type": "human"}),
    ("passes, then no backend lease", {}, {}, None, "human live", {"incarnation": None}),
    ("passes as a webhook with its nonce", {}, {}, None, "webhook", {"external_nonce": "nonce-1"}),
]


def admit_vectors() -> list[dict[str, Any]]:
    out = []
    for name, fields, state_change, kill, request_name, gate_args in ADMITS:
        system = SafetySystem(SafetyConfig())
        if kill is not None:
            system.l5_kill.activate(kill)
        order = admit_order(**fields)
        state = {**ADMIT_STATE, **state_change}
        mint = Mint("admit", "market buy", request_name, adapter_id="dhan", account_id="main", **gate_args)
        out.append(
            {
                "name": name,
                "order": json.loads(json.dumps(order.__dict__, default=str)),
                "state": state,
                "kill": kill,
                "at": MONDAY.isoformat(),
                "request": request_json(REQUESTS[request_name]),
                "adapter_id": "dhan",
                "account_id": "main",
                "actor_type": mint.actor_type,
                "external_nonce": mint.external_nonce,
                "backend_incarnation": mint.incarnation,
                "now": iso(mint.now),
                "gate_bytes": mint.gate.hex(),
                "outcome": route_admission(system, order, REQUESTS[request_name], state, mint),
            }
        )
    return out


def secret_vectors() -> list[dict[str, Any]]:
    out = []
    for name, value in (
        ("32 bytes", bytes(32)),
        ("31 bytes", bytes(31)),
        ("empty", b""),
        ("64 bytes", bytes(range(64))),
    ):
        try:
            set_safety_gate_secret(value)
            out.append({"name": name, "length": len(value), "accepted": True})
        except ValueError as exc:
            out.append({"name": name, "length": len(value), "accepted": False, "raised": raised(exc)})
    set_safety_gate_secret(SECRET)
    return out


def main() -> None:
    logging.disable(logging.CRITICAL)
    set_safety_gate_secret(SECRET)
    write(
        "gate.json",
        {
            "secret": SECRET.hex(),
            "rotated_secret": ROTATED.hex(),
            "gated_write_verbs": sorted(GATED_WRITE_VERBS),
            "secrets": secret_vectors(),
            "canonical": canonical_vectors(),
            "mint": mint_vectors(),
            "verify": verify_vectors(),
            "tamper": tamper_vectors(),
            "ledger": ledger_vectors(),
            "boundary": boundary_vectors(),
            "admit": admit_vectors(),
        },
    )


if __name__ == "__main__":
    main()
