//! The order gate: the one-shot ticket every broker write carries.
//!
//! In the engine, `gate_order` is the only producer of a `SafetyContext`,
//! and the broker router refuses any write whose context does not verify
//! against the very order, caller, account and clock in front of it. The
//! context is an HMAC-SHA256 over a signed tuple: a random gate id, the
//! order's hash, the request's mode, token id (jti), actor type, intent
//! source and external-nonce hash, the resolved adapter and account, the
//! operator's failover allow list, the expiry (10 seconds by default) and
//! the backend's incarnation. The gate id is consumed once
//! ([`GateLedger`]).
//!
//! This module ports that contract byte for byte: a context minted here
//! carries the same gate id, hash, expiry and signature as the engine's for
//! the same inputs, so either side verifies the other's. The type system
//! adds what Python could only check by grep:
//!
//! - A [`SafetyContext`] has private fields and no constructor; only
//!   [`gate_order`] (and [`gate_broker_write`], which goes through it) can
//!   make one. It is neither `Clone` nor `Copy`.
//! - [`verify_at_broker`] takes the context by value, so a context is
//!   spent by its one check, passed or refused, and gives back a
//!   [`GatedOrder`]: the only value a broker write will accept.
//!
//! The live-order route runs the five layers before it gates;
//! [`admit_order`] composes [`check_order`](super::check_order) and
//! [`gate_order`] in that order.
//!
//! # What the caller supplies
//!
//! No input or output happens here. The caller passes the secret (loaded
//! once at start, at least 32 bytes), the 18 random bytes of each gate id,
//! the clock, and the backend's incarnation once its lease is proven
//! (`None` when it is not held). Secrets are never read from the
//! environment or files.

pub(crate) mod canonical;
mod ledger;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime, UtcOffset};

pub use canonical::{Payload, Value};
pub use ledger::{DEFAULT_MARKER_TTL, GateLedger};

use super::{
    InputError, OrderCheckInputs, OrderFields, Refusal, SafetyConfig, check_order, daily, kill,
};
use crate::ist::IstDateTime;

/// The fewest secret bytes the gate takes.
pub const MIN_SECRET_LEN: usize = 32;

/// How long a context lives unless the caller says otherwise, in seconds.
pub const DEFAULT_TTL_SECONDS: i64 = 10;

/// The random bytes in a gate id (24 characters of URL-safe base64).
pub const GATE_ID_BYTES: usize = 18;

/// The extended broker write verbs beyond place, modify and cancel that a
/// context can be minted for, sorted.
pub const GATED_WRITE_VERBS: [&str; 13] = [
    "cancel_all_orders",
    "cancel_conditional_trigger",
    "cancel_forever",
    "cancel_smart_order",
    "cancel_super_order",
    "convert_position",
    "exit_all_positions",
    "modify_conditional_trigger",
    "modify_forever",
    "modify_super_order",
    "place_conditional_trigger",
    "place_multi_order",
    "place_reducing_order",
];

// ---------------------------------------------------------------------------
// The secret
// ---------------------------------------------------------------------------

/// The process's dedicated gate secret. It is never printed.
pub struct GateSecret(Vec<u8>);

impl GateSecret {
    /// Takes the secret's bytes.
    ///
    /// # Errors
    ///
    /// [`SecretTooShort`] below [`MIN_SECRET_LEN`] bytes.
    pub fn new(bytes: &[u8]) -> Result<Self, SecretTooShort> {
        if bytes.len() < MIN_SECRET_LEN {
            return Err(SecretTooShort {
                length: bytes.len(),
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    fn sign(&self, material: &str) -> Vec<u8> {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.0)
            .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
        mac.update(material.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
}

impl std::fmt::Debug for GateSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GateSecret(..)")
    }
}

/// A secret shorter than [`MIN_SECRET_LEN`] bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretTooShort {
    /// The length given.
    pub length: usize,
}

// ---------------------------------------------------------------------------
// Who asks
// ---------------------------------------------------------------------------

/// The trading mode a request runs in.
///
/// FlintTrade has two modes, Practice and Live, both on a broker
/// connection; the engine's third, `explore`, is not one of them
/// (register: `gate-two-modes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Orders go to the practice book.
    Practice,
    /// Orders go to the broker.
    Live,
}

impl Mode {
    /// The engine's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Practice => "practice",
            Self::Live => "live",
        }
    }

    /// Reads the engine's code.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "practice" => Some(Self::Practice),
            "live" => Some(Self::Live),
            _ => None,
        }
    }
}

/// Who is behind a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActorType {
    /// The owner, at a screen.
    Human,
    /// An AI agent acting for the owner.
    Agent,
    /// An outside signal, such as a webhook.
    ExternalIntent,
}

impl ActorType {
    /// The engine's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
            Self::ExternalIntent => "external_intent",
        }
    }

    /// Reads the engine's code.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "human" => Some(Self::Human),
            "agent" => Some(Self::Agent),
            "external_intent" => Some(Self::ExternalIntent),
            _ => None,
        }
    }
}

/// The identity a request carries, made only at the verified request
/// boundary (the engine's `RequestContext`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestIdentity {
    /// The session token's id.
    pub jti: String,
    /// Who is behind it.
    pub actor_type: ActorType,
    /// Which one of them; not signed.
    pub actor_id: String,
    /// The mode it runs in.
    pub mode: Mode,
    /// Where an outside intent came from.
    pub intent_source: Option<String>,
    /// The SHA-256 (lower-case hex) of an outside intent's nonce.
    pub external_nonce_hash: Option<String>,
}

// ---------------------------------------------------------------------------
// An order's payload
// ---------------------------------------------------------------------------

/// An order as the engine's `Order` model holds it: every field the gate
/// signs, with the model's defaults. Codes and numbers are text.
/// The fields keep the engine's names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateOrder {
    pub symbol: String,
    pub action: String,
    pub exchange: String,
    pub product: String,
    pub pricetype: String,
    pub quantity: String,
    pub price: String,
    pub trigger_price: String,
    pub disclosed_quantity: String,
    pub strategy: String,
    pub admission_note: String,
    pub variety: String,
    pub validity: Option<String>,
    pub amo_time: Option<String>,
    pub market_protection: Option<bool>,
    pub target_price: String,
    pub stop_loss_price: String,
    pub trailing_jump: String,
    pub iceberg_legs: String,
    pub price1: Option<String>,
    pub trigger_price1: Option<String>,
    pub quantity1: Option<String>,
    pub entry_trigger_type: Option<String>,
    pub stop_loss_trigger_type: Option<String>,
    pub target_trigger_type: Option<String>,
    pub exit_only: bool,
}

impl GateOrder {
    /// An order for `symbol` on `action` (BUY or SELL), with the model's
    /// defaults: an NSE intraday market order for one unit.
    #[must_use]
    pub fn new(symbol: impl Into<String>, action: impl Into<String>) -> Self {
        let zero = || "0".to_owned();
        Self {
            symbol: symbol.into(),
            action: action.into(),
            exchange: "NSE".into(),
            product: "MIS".into(),
            pricetype: "MARKET".into(),
            quantity: "1".into(),
            price: zero(),
            trigger_price: zero(),
            disclosed_quantity: zero(),
            strategy: "Flint".into(),
            admission_note: String::new(),
            variety: "regular".into(),
            validity: None,
            amo_time: None,
            market_protection: None,
            target_price: zero(),
            stop_loss_price: zero(),
            trailing_jump: zero(),
            iceberg_legs: zero(),
            price1: None,
            trigger_price1: None,
            quantity1: None,
            entry_trigger_type: None,
            stop_loss_trigger_type: None,
            target_trigger_type: None,
            exit_only: false,
        }
    }

    /// The payload the gate signs: every field, unset ones as null.
    #[must_use]
    pub fn payload(&self) -> Payload {
        let fields = [
            ("symbol", Value::from(self.symbol.as_str())),
            ("action", self.action.as_str().into()),
            ("exchange", self.exchange.as_str().into()),
            ("product", self.product.as_str().into()),
            ("pricetype", self.pricetype.as_str().into()),
            ("quantity", self.quantity.as_str().into()),
            ("price", self.price.as_str().into()),
            ("trigger_price", self.trigger_price.as_str().into()),
            (
                "disclosed_quantity",
                self.disclosed_quantity.as_str().into(),
            ),
            ("strategy", self.strategy.as_str().into()),
            ("admission_note", self.admission_note.as_str().into()),
            ("variety", self.variety.as_str().into()),
            ("validity", self.validity.as_deref().into()),
            ("amo_time", self.amo_time.as_deref().into()),
            ("market_protection", self.market_protection.into()),
            ("target_price", self.target_price.as_str().into()),
            ("stop_loss_price", self.stop_loss_price.as_str().into()),
            ("trailing_jump", self.trailing_jump.as_str().into()),
            ("iceberg_legs", self.iceberg_legs.as_str().into()),
            ("price1", self.price1.as_deref().into()),
            ("trigger_price1", self.trigger_price1.as_deref().into()),
            ("quantity1", self.quantity1.as_deref().into()),
            (
                "entry_trigger_type",
                self.entry_trigger_type.as_deref().into(),
            ),
            (
                "stop_loss_trigger_type",
                self.stop_loss_trigger_type.as_deref().into(),
            ),
            (
                "target_trigger_type",
                self.target_trigger_type.as_deref().into(),
            ),
            ("exit_only", self.exit_only.into()),
        ];
        Payload::new(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    /// The fields the five layers read.
    #[must_use]
    pub fn fields(&self) -> OrderFields<'_> {
        OrderFields {
            exchange: &self.exchange,
            symbol: &self.symbol,
            action: &self.action,
            product: &self.product,
            price_type: &self.pricetype,
            quantity: &self.quantity,
            price: &self.price,
            trigger_price: Some(&self.trigger_price),
            quantity1: self.quantity1.as_deref(),
            validity: self.validity.as_deref(),
        }
    }
}

// ---------------------------------------------------------------------------
// Minting
// ---------------------------------------------------------------------------

/// What the gate is asked besides the order and the request. The defaults
/// are the engine's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateOptions {
    /// The resolved account within the adapter.
    pub account_id: String,
    /// The actor the caller says is behind the order; it must be the
    /// request's.
    pub actor_type: Option<ActorType>,
    /// The intent source the caller says; it must be the request's.
    pub intent_source: Option<String>,
    /// An outside intent's nonce; its SHA-256 must be the request's hash
    /// when the request carries one, and is signed.
    pub external_nonce: Option<String>,
    /// Bare adapter ids the operator allowed a failover to, in order.
    pub failover_allowed_adapters: Vec<String>,
    /// Seconds the context lives.
    pub ttl_seconds: i64,
}

impl Default for GateOptions {
    fn default() -> Self {
        Self {
            account_id: "default".into(),
            actor_type: None,
            intent_source: None,
            external_nonce: None,
            failover_allowed_adapters: Vec::new(),
            ttl_seconds: DEFAULT_TTL_SECONDS,
        }
    }
}

/// What the process supplies to mint: the secret, the backend's proven
/// incarnation, the gate id's random bytes and the clock.
#[derive(Debug, Clone, Copy)]
pub struct Minting<'a> {
    /// The gate secret.
    pub secret: &'a GateSecret,
    /// The backend's incarnation once its lease is proven; `None` when the
    /// lease is not held.
    pub backend_incarnation: Option<&'a str>,
    /// Fresh random bytes for the gate id, from the OS.
    pub gate_bytes: [u8; GATE_ID_BYTES],
    /// Now.
    pub now: IstDateTime,
}

/// Why the gate refused to mint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateRefusal {
    /// The backend's lease is not held.
    BackendLeaseUnavailable,
    /// The caller named another actor than the request carries.
    ActorTypeMismatch {
        /// What the caller passed.
        given: ActorType,
        /// What the request carries.
        carried: ActorType,
    },
    /// The caller named another intent source than the request carries.
    IntentSourceMismatch {
        /// What the caller passed.
        given: String,
        /// What the request carries.
        carried: Option<String>,
    },
    /// The nonce's SHA-256 is not the request's.
    ExternalNonceMismatch,
    /// Not one of [`GATED_WRITE_VERBS`].
    UnknownWriteVerb {
        /// The verb asked for.
        verb: String,
    },
    /// The payload's `_op` is not the verb.
    WriteVerbMismatch {
        /// The payload's `_op`, when it has one.
        op: Option<Value>,
        /// The verb asked for.
        verb: String,
    },
    /// The expiry is past the calendar's range.
    ExpiryOutOfRange,
}

impl GateRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::BackendLeaseUnavailable => "backend_lease_unavailable",
            Self::ActorTypeMismatch { .. } => "actor_type_mismatch",
            Self::IntentSourceMismatch { .. } => "intent_source_mismatch",
            Self::ExternalNonceMismatch => "external_nonce_mismatch",
            Self::UnknownWriteVerb { .. } => "unknown_write_verb",
            Self::WriteVerbMismatch { .. } => "write_verb_mismatch",
            Self::ExpiryOutOfRange => "expiry_out_of_range",
        }
    }
}

/// The one-shot ticket that authorises one broker write.
///
/// Only [`gate_order`] makes one. It is not `Clone`: it is spent by
/// [`verify_at_broker`].
#[derive(Debug)]
#[must_use = "a context authorises one broker write; pass it to verify_at_broker"]
pub struct SafetyContext {
    gate_id: String,
    order_hash: String,
    mode: Mode,
    user_jti: String,
    adapter_id: String,
    account_id: String,
    actor_type: ActorType,
    intent_source: Option<String>,
    external_nonce_hash: Option<String>,
    failover_allowed_adapters: Vec<String>,
    expires_at: OffsetDateTime,
    signature: Vec<u8>,
    backend_incarnation: String,
}

impl SafetyContext {
    /// The one-shot gate id.
    #[must_use]
    pub fn gate_id(&self) -> &str {
        &self.gate_id
    }

    /// The hash of the payload it was minted for.
    #[must_use]
    pub fn order_hash(&self) -> &str {
        &self.order_hash
    }

    /// The adapter it was minted for.
    #[must_use]
    pub fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    /// The account it was minted for.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    /// The mode it was minted in.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// When it stops verifying.
    #[must_use]
    pub fn expires_at(&self) -> IstDateTime {
        IstDateTime::from_offset(self.expires_at)
    }

    /// The backend incarnation it was minted under.
    #[must_use]
    pub fn backend_incarnation(&self) -> &str {
        &self.backend_incarnation
    }

    /// The HMAC-SHA256 over the signed tuple.
    #[must_use]
    pub fn signature(&self) -> &[u8] {
        &self.signature
    }

    /// The exact text the signature is taken over: the signed tuple as a
    /// compact JSON list, non-ASCII text as it stands.
    #[must_use]
    pub fn signed_text(&self) -> String {
        signed_text(&Signed {
            gate_id: &self.gate_id,
            order_hash: &self.order_hash,
            mode: self.mode,
            user_jti: &self.user_jti,
            adapter_id: &self.adapter_id,
            account_id: &self.account_id,
            actor_type: self.actor_type,
            intent_source: self.intent_source.as_deref(),
            external_nonce_hash: self.external_nonce_hash.as_deref(),
            failover_allowed_adapters: &self.failover_allowed_adapters,
            expires_at: self.expires_at,
            backend_incarnation: &self.backend_incarnation,
        })
    }

    /// Whether the signature is authentic and every signed field matches
    /// the payload, the request, the resolved adapter and account, and the
    /// clock (it has not expired). The engine's `SafetyContext.verify`;
    /// this check alone consumes nothing.
    #[must_use]
    pub fn verify(
        &self,
        payload: &Payload,
        request: &RequestIdentity,
        adapter_id: &str,
        account_id: &str,
        secret: &GateSecret,
        now: IstDateTime,
    ) -> bool {
        if !constant_time_eq(&secret.sign(&self.signed_text()), &self.signature) {
            return false;
        }
        if !constant_time_eq(payload.order_hash().as_bytes(), self.order_hash.as_bytes()) {
            return false;
        }
        request.mode == self.mode
            && request.jti == self.user_jti
            && adapter_id == self.adapter_id
            && account_id == self.account_id
            && request.actor_type == self.actor_type
            && request.intent_source == self.intent_source
            && request.external_nonce_hash == self.external_nonce_hash
            && to_micros(now.as_offset()) < self.expires_at
    }
}

struct Signed<'a> {
    gate_id: &'a str,
    order_hash: &'a str,
    mode: Mode,
    user_jti: &'a str,
    adapter_id: &'a str,
    account_id: &'a str,
    actor_type: ActorType,
    intent_source: Option<&'a str>,
    external_nonce_hash: Option<&'a str>,
    failover_allowed_adapters: &'a [String],
    expires_at: OffsetDateTime,
    backend_incarnation: &'a str,
}

/// The engine's `_hmac_canonical` material: `json.dumps([...],
/// separators=(",", ":"), ensure_ascii=False)`.
fn signed_text(signed: &Signed<'_>) -> String {
    let mut out = String::from("[");
    let text = |out: &mut String, value: &str| {
        canonical::push_string(out, value, false);
        out.push(',');
    };
    let optional = |out: &mut String, value: Option<&str>| {
        match value {
            Some(value) => canonical::push_string(out, value, false),
            None => out.push_str("null"),
        }
        out.push(',');
    };
    text(&mut out, signed.gate_id);
    text(&mut out, signed.order_hash);
    text(&mut out, signed.mode.code());
    text(&mut out, signed.user_jti);
    text(&mut out, signed.adapter_id);
    text(&mut out, signed.account_id);
    text(&mut out, signed.actor_type.code());
    optional(&mut out, signed.intent_source);
    optional(&mut out, signed.external_nonce_hash);
    out.push('[');
    for (index, adapter) in signed.failover_allowed_adapters.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        canonical::push_string(&mut out, adapter, false);
    }
    out.push_str("],");
    text(&mut out, &iso_utc(signed.expires_at));
    canonical::push_string(&mut out, signed.backend_incarnation, false);
    out.push(']');
    out
}

/// Python's `datetime.astimezone(UTC).isoformat()`: microseconds only when
/// there are any.
fn iso_utc(moment: OffsetDateTime) -> String {
    let utc = moment.to_offset(UtcOffset::UTC);
    let mut out = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        utc.year(),
        u8::from(utc.month()),
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second()
    );
    if utc.microsecond() != 0 {
        out.push_str(&format!(".{:06}", utc.microsecond()));
    }
    out.push_str("+00:00");
    out
}

/// Python's clock has microseconds; finer time is dropped (never rounded
/// up, so an expiry is never later than the engine's).
fn to_micros(moment: OffsetDateTime) -> OffsetDateTime {
    moment - Duration::nanoseconds(i64::from(moment.nanosecond() % 1_000))
}

/// The gate id: the bytes as URL-safe base64 with no padding, as Python's
/// `secrets.token_urlsafe` writes them.
fn gate_id(bytes: &[u8; GATE_ID_BYTES]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(GATE_ID_BYTES / 3 * 4);
    for [a, b, c] in bytes.as_chunks::<3>().0 {
        let word = (u32::from(*a) << 16) | (u32::from(*b) << 8) | u32::from(*c);
        for shift in [18, 12, 6, 0] {
            out.push(char::from(ALPHABET[((word >> shift) & 0x3f) as usize]));
        }
    }
    out
}

pub(crate) fn sha256_hex(text: &str) -> String {
    canonical::hex(&Sha256::digest(text.as_bytes()))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Mints the one-shot context for one broker write of `payload` to
/// `adapter_id`, for `request`. The engine's `gate_order`, in its order:
///
/// 1. the backend's lease must be held;
/// 2. an actor type the caller names must be the request's;
/// 3. an intent source the caller names must be the request's;
/// 4. an external nonce's SHA-256 must be the request's hash, when the
///    request carries one; the nonce's hash is what is signed;
/// 5. mint: the gate id from the caller's random bytes, the expiry
///    `ttl_seconds` from now, the payload's hash, and the signature.
///
/// # Errors
///
/// [`GateRefusal`] at the first step that refuses.
pub fn gate_order(
    payload: &Payload,
    request: &RequestIdentity,
    adapter_id: &str,
    options: &GateOptions,
    minting: &Minting<'_>,
) -> Result<SafetyContext, GateRefusal> {
    let Some(incarnation) = minting.backend_incarnation else {
        return Err(GateRefusal::BackendLeaseUnavailable);
    };
    if let Some(given) = options.actor_type
        && given != request.actor_type
    {
        return Err(GateRefusal::ActorTypeMismatch {
            given,
            carried: request.actor_type,
        });
    }
    if let Some(given) = &options.intent_source
        && Some(given) != request.intent_source.as_ref()
    {
        return Err(GateRefusal::IntentSourceMismatch {
            given: given.clone(),
            carried: request.intent_source.clone(),
        });
    }
    let mut external_nonce_hash = request.external_nonce_hash.clone();
    if let Some(nonce) = &options.external_nonce {
        let computed = sha256_hex(nonce);
        if let Some(carried) = &request.external_nonce_hash
            && !constant_time_eq(computed.as_bytes(), carried.as_bytes())
        {
            return Err(GateRefusal::ExternalNonceMismatch);
        }
        external_nonce_hash = Some(computed);
    }

    let expires_at = to_micros(minting.now.as_offset())
        .to_offset(UtcOffset::UTC)
        .checked_add(Duration::seconds(options.ttl_seconds))
        .ok_or(GateRefusal::ExpiryOutOfRange)?;
    let mut context = SafetyContext {
        gate_id: gate_id(&minting.gate_bytes),
        order_hash: payload.order_hash(),
        mode: request.mode,
        user_jti: request.jti.clone(),
        adapter_id: adapter_id.to_owned(),
        account_id: options.account_id.clone(),
        actor_type: request.actor_type,
        intent_source: request.intent_source.clone(),
        external_nonce_hash,
        failover_allowed_adapters: options.failover_allowed_adapters.clone(),
        expires_at,
        signature: Vec::new(),
        backend_incarnation: incarnation.to_owned(),
    };
    context.signature = minting.secret.sign(&context.signed_text());
    Ok(context)
}

/// Mints the context for one of the extended write verbs
/// ([`GATED_WRITE_VERBS`]). The payload is the verb's whole fingerprint and
/// its `_op` field must be the verb, so the verb is signed with it. The
/// engine's `gate_broker_write`: the lease is checked first, then the verb,
/// then `_op`, then [`gate_order`].
///
/// # Errors
///
/// [`GateRefusal`] at the first step that refuses.
pub fn gate_broker_write(
    verb: &str,
    payload: &Payload,
    request: &RequestIdentity,
    adapter_id: &str,
    options: &GateOptions,
    minting: &Minting<'_>,
) -> Result<SafetyContext, GateRefusal> {
    if minting.backend_incarnation.is_none() {
        return Err(GateRefusal::BackendLeaseUnavailable);
    }
    if !GATED_WRITE_VERBS.contains(&verb) {
        return Err(GateRefusal::UnknownWriteVerb {
            verb: verb.to_owned(),
        });
    }
    match payload.get("_op") {
        Some(Value::Text(op)) if op == verb => {}
        op => {
            return Err(GateRefusal::WriteVerbMismatch {
                op: op.cloned(),
                verb: verb.to_owned(),
            });
        }
    }
    gate_order(payload, request, adapter_id, options, minting)
}

// ---------------------------------------------------------------------------
// The broker boundary
// ---------------------------------------------------------------------------

/// What the broker boundary holds: the secret, the router's own proven
/// backend incarnation, and the clock.
#[derive(Debug, Clone, Copy)]
pub struct Boundary<'a> {
    /// The gate secret.
    pub secret: &'a GateSecret,
    /// The router's backend incarnation once its lease is proven; `None`
    /// when the lease is not held.
    pub backend_incarnation: Option<&'a str>,
    /// Now.
    pub now: IstDateTime,
}

/// Why the broker boundary refused a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryRefusal {
    /// The router's backend lease is not held; the caller revokes the
    /// router.
    BackendLeaseUnavailable,
    /// The context was minted under another backend incarnation.
    BackendIncarnationMismatch,
    /// The context did not verify.
    VerificationFailed,
    /// The gate id was already consumed (a replay).
    GateAlreadyConsumed,
}

impl BoundaryRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::BackendLeaseUnavailable => "backend_lease_unavailable",
            Self::BackendIncarnationMismatch => "backend_incarnation_mismatch",
            Self::VerificationFailed => "verification_failed",
            Self::GateAlreadyConsumed => "gate_already_consumed",
        }
    }
}

/// A payload that passed the broker boundary for one adapter and account:
/// the only thing a broker write accepts. Only [`verify_at_broker`] makes
/// one, and it is not `Clone`.
#[derive(Debug)]
#[must_use = "a gated order is the authority for exactly one broker write"]
pub struct GatedOrder {
    payload: Payload,
    adapter_id: String,
    account_id: String,
    gate_id: String,
}

impl GatedOrder {
    /// The verified payload.
    #[must_use]
    pub const fn payload(&self) -> &Payload {
        &self.payload
    }

    /// The adapter it goes to.
    #[must_use]
    pub fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    /// The account it goes to.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    /// The gate id it consumed.
    #[must_use]
    pub fn gate_id(&self) -> &str {
        &self.gate_id
    }
}

/// The broker router's check before any write (the engine's
/// `BrokerRouter._verify_safety`), in its order:
///
/// 1. the router's own backend lease must be held, and the context must be
///    from the same backend incarnation;
/// 2. the context must verify against this payload, request, adapter,
///    account and clock ([`SafetyContext::verify`]);
/// 3. its gate id is consumed in `ledger`; a second use is a replay.
///
/// The context is spent either way. A refused check consumes no gate id.
///
/// # Errors
///
/// [`BoundaryRefusal`] at the first step that refuses.
pub fn verify_at_broker(
    context: SafetyContext,
    payload: Payload,
    request: &RequestIdentity,
    adapter_id: &str,
    account_id: &str,
    boundary: &Boundary<'_>,
    ledger: &mut GateLedger,
) -> Result<GatedOrder, BoundaryRefusal> {
    let Some(incarnation) = boundary.backend_incarnation else {
        return Err(BoundaryRefusal::BackendLeaseUnavailable);
    };
    if context.backend_incarnation != incarnation {
        return Err(BoundaryRefusal::BackendIncarnationMismatch);
    }
    if !context.verify(
        &payload,
        request,
        adapter_id,
        account_id,
        boundary.secret,
        boundary.now,
    ) {
        return Err(BoundaryRefusal::VerificationFailed);
    }
    if !ledger.consume(&context.gate_id, boundary.now, DEFAULT_MARKER_TTL) {
        return Err(BoundaryRefusal::GateAlreadyConsumed);
    }
    Ok(GatedOrder {
        payload,
        adapter_id: context.adapter_id,
        account_id: context.account_id,
        gate_id: context.gate_id,
    })
}

// ---------------------------------------------------------------------------
// The live-order route's admission
// ---------------------------------------------------------------------------

/// Why an order was not admitted.
#[derive(Debug, Clone, PartialEq)]
pub enum AdmissionRefusal {
    /// The order is malformed: a quantity or price the layers cannot read.
    /// The route answers 400.
    Invalid(InputError),
    /// A layer refused it. The route answers 403.
    Blocked(Refusal),
    /// The gate refused to mint.
    Gate(GateRefusal),
}

/// What [`admit_order`] decided.
#[derive(Debug)]
pub struct Admission {
    /// What L4 asks the caller to store, whatever the outcome.
    pub daily_effect: daily::Effect,
    /// The context, or why there is none.
    pub outcome: Result<SafetyContext, AdmissionRefusal>,
}

/// The gate's side of an admission: who asks, where the order goes, what
/// the caller adds, and what the process supplies.
#[derive(Debug, Clone, Copy)]
pub struct GateCall<'a> {
    /// The request's identity.
    pub request: &'a RequestIdentity,
    /// The resolved adapter.
    pub adapter_id: &'a str,
    /// The account and the caller's assertions.
    pub options: &'a GateOptions,
    /// The secret, the backend's incarnation, the gate bytes and the clock.
    pub minting: Minting<'a>,
}

/// The live-order route's admission up to the gate: the five layers
/// ([`check_order`](super::check_order): L5, L4, L1, L2, L3, stopping at
/// the first refusal), then [`gate_order`] over the same order. The order
/// that is checked is the order whose hash is signed.
pub fn admit_order(
    config: &SafetyConfig,
    kill_switch: &kill::KillSwitch,
    order: &GateOrder,
    inputs: &OrderCheckInputs<'_>,
    gate: &GateCall<'_>,
) -> Admission {
    let check = match check_order(config, kill_switch, &order.fields(), inputs) {
        Ok(check) => check,
        Err(error) => {
            return Admission {
                daily_effect: error.daily_effect,
                outcome: Err(AdmissionRefusal::Invalid(error.input)),
            };
        }
    };
    let blocked = check
        .results
        .iter()
        .find_map(|result| result.refusal.clone());
    let outcome = match blocked {
        Some(refusal) => Err(AdmissionRefusal::Blocked(refusal)),
        None => gate_order(
            &order.payload(),
            gate.request,
            gate.adapter_id,
            gate.options,
            &gate.minting,
        )
        .map_err(AdmissionRefusal::Gate),
    };
    Admission {
        daily_effect: check.daily_effect,
        outcome,
    }
}

#[cfg(test)]
mod tests;
