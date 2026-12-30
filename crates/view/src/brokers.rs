//! The Brokers section's view model: the broker accounts in the engine's
//! vault and whether each is signed in, the brokers FlintTrade has adapters
//! for, and their API rate limits, in words.
//!
//! Built from the answers in [`crate::engine`]: the catalogue
//! ([`BrokerCatalogue`]), the vault's accounts ([`VaultAccounts`]), their
//! sign-in state ([`AccountStatusPage`]) and the rate limits
//! ([`RateLimits`]). It merges what the React terminal showed on two
//! screens, the Brokers page and the Accounts screen that took over from
//! Ditto, into one list.
//!
//! Read only, and nothing here holds a credential. An account's id is
//! shown by its last characters only ([`masked_id`]), and wherever the
//! engine's own text could hold the id (its row name, a label) the id is
//! masked there too. The engine's English reasons for a failed sign-in are
//! not shown; the state is worded from the flags.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use rust_decimal::prelude::FromPrimitive;

use crate::en_in;
use crate::engine::{
    AccountState, AccountStatusPage, BrokerCatalogue, CatalogueBroker, LoginKind, RateLimit,
    RateLimits, SdkAttestation, SdkStatus, SignInOutcome, VaultAccount, VaultAccounts,
};
use crate::system::{Line, Tone};
use crate::words::brokers as w;

/// The brokers whose accounts the engine signs in for reads today, as the
/// React terminal named them: a session there reads quotes and depth, and
/// live orders stay closed.
pub const CONNECTED_READ: [&str; 2] = ["dhan", "kotakneo"];

/// How many characters of an account id are shown.
const SHOWN: usize = 4;

/// `Upstox ••••4821`: an account by its broker's name and its masked id.
#[must_use]
pub fn account_name(broker: &str, account: &str) -> String {
    format!("{} {}", broker_name(broker), masked_id(account))
}

/// `Upstox` for the engine's `upstox`; the code itself when it is new.
#[must_use]
pub fn broker_name(code: &str) -> &str {
    crate::words::upkeep::BROKERS
        .iter()
        .find(|(known, _)| *known == code)
        .map_or(code, |(_, name)| name)
}

/// An account id by its last four characters: `••••4821`. An id of eight
/// characters or fewer shows only its last two, and one of four or fewer
/// none at all, so a short id is never shown whole.
#[must_use]
pub fn masked_id(id: &str) -> String {
    let chars: Vec<char> = id.trim().chars().collect();
    let shown = match chars.len() {
        0..=4 => 0,
        5..=8 => 2,
        _ => SHOWN,
    };
    let tail: String = chars[chars.len() - shown..].iter().collect();
    format!("••••{tail}")
}

/// Whether the broker with FlintTrade's id `adapter` holds dollars.
#[must_use]
pub fn holds_dollars(adapter: &str) -> bool {
    adapter == "delta"
}

/// `text` with every whole copy of `id` in it masked.
fn mask_in(text: &str, id: &str) -> String {
    let id = id.trim();
    if id.is_empty() {
        return text.to_owned();
    }
    text.replace(id, &masked_id(id))
}

/// One account, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    /// The label given to it, else the broker's name.
    pub title: String,
    /// The broker's name.
    pub broker: String,
    /// The account's id, masked.
    pub id: String,
    /// Primary and Read only, when they hold.
    pub tags: Vec<&'static str>,
    /// Where it stands.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// A line under it: what the state means, or when the session ends.
    pub detail: Option<String>,
    /// What to do, when something needs doing.
    pub next: Option<&'static str>,
}

/// One broker in the catalogue, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerRow {
    /// FlintTrade's id for it.
    pub adapter: String,
    /// The broker's name.
    pub name: String,
    /// Whether an account can be signed in to it now.
    pub open: bool,
    /// Sign-in open, or coming soon.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// Tags: the fixed outbound address, when the broker needs one.
    pub tags: Vec<&'static str>,
    /// Whether nobody has confirmed its orders with real money.
    pub untried: bool,
    /// What still keeps sign-in closed, in the engine's words.
    pub waiting_on: Vec<String>,
    /// The ways to sign in, by name.
    pub methods: Vec<String>,
    /// The exchanges.
    pub exchanges: String,
    /// The SDK's state.
    pub sdk: String,
    /// How that looks.
    pub sdk_tone: Tone,
    /// How many of the vault's accounts are at this broker.
    pub accounts: String,
}

/// One broker's rate limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitRow {
    /// The broker's name.
    pub broker: String,
    /// Orders a second.
    pub orders: String,
    /// Data reads a second.
    pub data: String,
    /// Quote reads a second, where the broker counts them apart.
    pub quotes: Option<String>,
}

/// What the section shows, from what was read. A part not read is `None`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Brokers<'a> {
    /// The catalogue.
    pub catalogue: Option<&'a BrokerCatalogue>,
    /// The vault's accounts.
    pub accounts: Option<&'a VaultAccounts>,
    /// Their sign-in state.
    pub status: Option<&'a AccountStatusPage>,
    /// The rate limits.
    pub limits: Option<&'a RateLimits>,
}

impl Brokers<'_> {
    fn broker(&self, id: &str) -> Option<&CatalogueBroker> {
        self.catalogue?.brokers.iter().find(|b| b.adapter_id == id)
    }

    /// A broker's name: the catalogue's, then the status row's, else its id.
    fn broker_name(&self, id: &str, display: Option<&str>) -> String {
        self.broker(id)
            .map(|b| b.display_name.clone())
            .or_else(|| display.map(str::to_owned))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                if id.trim().is_empty() {
                    w::UNKNOWN_BROKER.to_owned()
                } else {
                    id.to_owned()
                }
            })
    }

    fn status_of(&self, broker: &str, account: &str) -> Option<&AccountState> {
        self.status?
            .accounts
            .iter()
            .find(|s| s.broker == broker && s.account_id == account)
    }

    /// The figures over the lists: accounts, signed in, needing a fresh
    /// sign-in, and brokers open for sign-in. A figure that was not read is
    /// left out.
    #[must_use]
    pub fn tiles(&self) -> Vec<Line> {
        let mut tiles = Vec::new();
        let rows = self.account_rows();
        let counts = self.status.map(|s| s.summary).or_else(|| {
            self.accounts.map(|_| crate::engine::AccountSummary {
                total: count(rows.len()),
                connected: count(
                    rows.iter()
                        .filter(|r| matches!(r.state, w::CONNECTED | w::CONNECTED_READ))
                        .count(),
                ),
                authenticated: 0,
                needs_reauth: count(
                    rows.iter()
                        .filter(|r| r.state == w::NEEDS_FRESH_SIGN_IN)
                        .count(),
                ),
            })
        });
        if let Some(summary) = counts {
            tiles.push(tile(
                w::ACCOUNTS,
                en_in::quantity(i64::from(summary.total)),
                Tone::Plain,
            ));
            tiles.push(tile(
                w::SIGNED_IN,
                w::of(summary.connected, summary.total),
                if summary.connected > 0 {
                    Tone::Good
                } else {
                    Tone::Plain
                },
            ));
            tiles.push(tile(
                w::NEED_SIGN_IN,
                en_in::quantity(i64::from(summary.needs_reauth)),
                if summary.needs_reauth > 0 {
                    Tone::Warn
                } else {
                    Tone::Plain
                },
            ));
        }
        if let Some(catalogue) = self.catalogue {
            let open = catalogue.brokers.iter().filter(|b| b.connectable).count();
            tiles.push(tile(
                w::OPEN_BROKERS,
                w::of(count(open), count(catalogue.brokers.len())),
                Tone::Plain,
            ));
        }
        tiles
    }

    /// Every account, in the vault's order, with its sign-in state. Read
    /// from the vault's list when it was read, else from the status rows.
    #[must_use]
    pub fn account_rows(&self) -> Vec<AccountRow> {
        if let Some(accounts) = self.accounts {
            return accounts
                .accounts
                .iter()
                .map(|a| self.vault_row(a))
                .collect();
        }
        self.status
            .map(|page| page.accounts.iter().map(|s| self.status_row(s)).collect())
            .unwrap_or_default()
    }

    fn vault_row(&self, account: &VaultAccount) -> AccountRow {
        let status = self.status_of(&account.adapter_id, &account.account_id);
        let broker = self.broker_name(
            &account.adapter_id,
            status.and_then(|s| s.broker_display.as_deref()),
        );
        let open = status.map_or_else(|| self.sign_in_open(&account.adapter_id), |s| s.enabled);
        let session = account.has_session == Some(true);
        let facts = Facts {
            session,
            read_checked: account.read_smoke_ok == Some(true),
            open,
            sign_in: account.sign_in,
            needs_fresh: account.needs_relogin == Some(true)
                || status.is_some_and(|s| s.needs_reauth),
            retry_later: account.login_retryable == Some(true)
                || status.is_some_and(|s| s.login_retryable),
            ends: account.expires_at.as_ref().and_then(unix_seconds),
        };
        let mut tags = Vec::new();
        if account.is_primary {
            tags.push(w::PRIMARY);
        }
        if session && account.read_only == Some(true) {
            tags.push(w::READ_ONLY);
        }
        let title = account
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty() && *label != account.adapter_id)
            .map_or_else(
                || broker.clone(),
                |label| mask_in(label, &account.account_id),
            );
        facts.row(
            &account.adapter_id,
            title,
            broker,
            &account.account_id,
            tags,
        )
    }

    fn status_row(&self, state: &AccountState) -> AccountRow {
        let broker = self.broker_name(&state.broker, state.broker_display.as_deref());
        let facts = Facts {
            session: state.connected,
            read_checked: false,
            open: state.enabled,
            sign_in: None,
            needs_fresh: state.needs_reauth,
            retry_later: state.login_retryable,
            ends: state.expires_at.as_ref().and_then(unix_seconds),
        };
        // The row's name is its label, or the broker and the full id: a
        // name that holds the id is not shown, the broker's name is.
        let name = state.name.trim();
        let title = if name.is_empty() || name.contains(state.account_id.trim()) {
            broker.clone()
        } else {
            name.to_owned()
        };
        facts.row(&state.broker, title, broker, &state.account_id, Vec::new())
    }

    fn sign_in_open(&self, broker: &str) -> bool {
        self.broker(broker)
            .map_or_else(|| CONNECTED_READ.contains(&broker), |b| b.connectable)
    }

    /// The brokers with an account here whose orders nobody has confirmed
    /// with real money, each once. None before the catalogue was read.
    #[must_use]
    pub fn untried(&self) -> Vec<&str> {
        let held = |id: &str| {
            let vault = self.accounts.map(|list| &list.accounts);
            vault.is_some_and(|all| all.iter().any(|a| a.adapter_id == id))
                || self
                    .status
                    .is_some_and(|page| page.accounts.iter().any(|s| s.broker == id))
        };
        self.catalogue.map_or_else(Vec::new, |catalogue| {
            let brokers = catalogue.brokers.iter();
            brokers
                .filter(|b| !b.tried_with_real_money && held(&b.adapter_id))
                .map(|b| b.display_name.as_str())
                .collect()
        })
    }

    /// Every broker in the catalogue, in its order.
    #[must_use]
    pub fn broker_rows(&self) -> Vec<BrokerRow> {
        let Some(catalogue) = self.catalogue else {
            return Vec::new();
        };
        catalogue
            .brokers
            .iter()
            .map(|b| {
                let (sdk, sdk_tone) = sdk_words(b.sdk_pin.as_deref(), b.sdk_attestation.as_ref());
                let held = self.accounts.map_or_else(
                    || {
                        self.status.map_or(0, |page| {
                            page.accounts
                                .iter()
                                .filter(|s| s.broker == b.adapter_id)
                                .count()
                        })
                    },
                    |list| {
                        list.accounts
                            .iter()
                            .filter(|a| a.adapter_id == b.adapter_id)
                            .count()
                    },
                );
                BrokerRow {
                    adapter: b.adapter_id.clone(),
                    name: b.display_name.clone(),
                    open: b.connectable && !b.auth_methods.is_empty(),
                    state: if b.connectable {
                        w::SIGN_IN_OPEN
                    } else {
                        w::COMING_SOON
                    },
                    tone: if b.connectable {
                        Tone::Good
                    } else {
                        Tone::Plain
                    },
                    tags: if b.requires_static_ip {
                        vec![w::STATIC_IP]
                    } else {
                        Vec::new()
                    },
                    untried: !b.tried_with_real_money,
                    waiting_on: if b.connectable {
                        Vec::new()
                    } else {
                        b.native_connect_blockers.clone()
                    },
                    methods: b
                        .auth_methods
                        .iter()
                        .map(|m| match m.kind {
                            LoginKind::Oauth => format!("{} ({})", m.label, w::IN_BROWSER),
                            LoginKind::Direct | LoginKind::Other => m.label.clone(),
                        })
                        .collect(),
                    exchanges: b.exchanges.join(", "),
                    sdk,
                    sdk_tone,
                    accounts: w::accounts(held),
                }
            })
            .collect()
    }

    /// Each throttled broker's limits, by the broker's name.
    #[must_use]
    pub fn limit_rows(&self) -> Vec<LimitRow> {
        let Some(limits) = self.limits else {
            return Vec::new();
        };
        let mut rows: Vec<LimitRow> = limits
            .limits
            .iter()
            .map(|(id, limit)| limit_row(self.broker_name(id, None), limit))
            .collect();
        rows.sort_by(|a, b| a.broker.cmp(&b.broker));
        rows
    }
}

/// What decides an account's state.
struct Facts {
    session: bool,
    read_checked: bool,
    open: bool,
    sign_in: Option<SignInOutcome>,
    needs_fresh: bool,
    retry_later: bool,
    ends: Option<IstDateTime>,
}

impl Facts {
    /// The row, worded in the order the React terminal checked: a sign-in
    /// held for the operator first, then a live session, then sign-in not
    /// open, a fresh sign-in needed, a retry later, and no session.
    fn row(
        &self,
        adapter: &str,
        title: String,
        broker: String,
        account_id: &str,
        tags: Vec<&'static str>,
    ) -> AccountRow {
        let until = self
            .ends
            .map(|moment| w::session_until(&en_in::date_time(moment)));
        let (state, tone, detail, next) = match self.sign_in {
            Some(SignInOutcome::Rejected) => (
                w::SIGN_IN_REJECTED,
                Tone::Bad,
                Some(w::rejected_line(&broker)),
                Some(w::SIGN_IN_AGAIN_LINE),
            ),
            Some(SignInOutcome::Unconfirmed) => (
                w::SIGN_IN_UNCONFIRMED,
                Tone::Warn,
                Some(w::unconfirmed_line(&broker)),
                Some(w::SIGN_IN_AGAIN_LINE),
            ),
            _ if self.session => {
                let read = self.read_checked || !CONNECTED_READ.contains(&adapter);
                let detail = match (adapter == "kotakneo", until) {
                    (true, Some(until)) => Some(format!("{} {until}", w::NEO_READ_ONLY)),
                    (true, None) => Some(w::NEO_READ_ONLY.to_owned()),
                    (false, until) => until,
                };
                (
                    if read {
                        w::CONNECTED_READ
                    } else {
                        w::CONNECTED
                    },
                    Tone::Good,
                    detail,
                    None,
                )
            }
            _ if !self.open => (
                w::COMING_SOON,
                Tone::Plain,
                Some(w::coming_soon_line(&broker)),
                None,
            ),
            _ if self.needs_fresh => (
                w::NEEDS_FRESH_SIGN_IN,
                Tone::Warn,
                None,
                Some(w::SIGN_IN_AGAIN_LINE),
            ),
            _ if self.retry_later => (
                w::RETRY_LATER,
                Tone::Warn,
                Some(w::retry_line(&broker)),
                None,
            ),
            _ => (
                w::NO_SESSION,
                Tone::Plain,
                None,
                Some(w::SIGN_IN_AGAIN_LINE),
            ),
        };
        AccountRow {
            title,
            broker,
            id: masked_id(account_id),
            tags,
            state,
            tone,
            detail,
            next,
        }
    }
}

fn tile(label: &'static str, value: String, tone: Tone) -> Line {
    Line {
        label,
        value,
        detail: None,
        tone,
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The SDK's state, as the catalogue gives it.
fn sdk_words(pin: Option<&str>, attestation: Option<&SdkAttestation>) -> (String, Tone) {
    let Some(attestation) = attestation else {
        return (w::SDK_UNKNOWN.to_owned(), Tone::Warn);
    };
    let package = attestation.pin.as_deref().or(pin).unwrap_or_default();
    let pinned = match attestation.pinned_version.as_deref() {
        Some(version) if !version.trim().is_empty() => format!("{package} {version}"),
        _ => package.to_owned(),
    };
    match attestation.status {
        SdkStatus::NotRequired => (w::SDK_NOT_NEEDED.to_owned(), Tone::Good),
        SdkStatus::Ok => (w::sdk_ready(&pinned), Tone::Good),
        SdkStatus::Missing => (w::sdk_missing(&pinned), Tone::Bad),
        SdkStatus::Mismatch => (
            w::sdk_mismatch(&pinned, attestation.installed_version.as_deref()),
            Tone::Bad,
        ),
        SdkStatus::Skipped => (w::sdk_not_pinned(package), Tone::Warn),
        SdkStatus::Unknown if package.is_empty() => (w::SDK_UNKNOWN.to_owned(), Tone::Warn),
        SdkStatus::Unknown => (w::sdk_not_checked(package), Tone::Warn),
    }
}

fn limit_row(broker: String, limit: &RateLimit) -> LimitRow {
    LimitRow {
        broker,
        orders: rate(limit.order, false),
        data: rate(limit.data, true),
        quotes: limit.quote.map(|q| rate(Some(q), true)),
    }
}

/// A rate in words. For data and quotes, 0 is no limit of FlintTrade's own.
fn rate(value: Option<f64>, zero_is_off: bool) -> String {
    let Some(value) = value.filter(|v| v.is_finite() && *v >= 0.0) else {
        return w::NOT_SET.to_owned();
    };
    if zero_is_off && value == 0.0 {
        return w::NO_LIMIT.to_owned();
    }
    Decimal::from_f64(value).map_or_else(
        || w::NOT_SET.to_owned(),
        |d| w::per_second(&en_in::number(d.normalize(), d.normalize().scale().min(2))),
    )
}

/// Unix seconds, in IST.
fn unix_seconds(seconds: &serde_json::Number) -> Option<IstDateTime> {
    let seconds = seconds.as_f64()?;
    if !seconds.is_finite() {
        return None;
    }
    let millis = Decimal::from_f64(seconds * 1000.0)?.round();
    IstDateTime::from_unix_millis(i64::try_from(millis).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_show_only_their_last_characters() {
        assert_eq!(masked_id("DH-SAMPLE-4821"), "••••4821");
        assert_eq!(masked_id("AB12345"), "••••45");
        assert_eq!(masked_id("A123"), "••••");
        assert_eq!(masked_id(""), "••••");
        assert_eq!(
            mask_in("Main DH-SAMPLE-4821", "DH-SAMPLE-4821"),
            "Main ••••4821"
        );
        assert_eq!(mask_in("Main", ""), "Main");
    }

    #[test]
    fn a_broker_is_untried_until_the_engine_says_otherwise() {
        let catalogue: BrokerCatalogue = serde_json::from_value(serde_json::json!({"brokers": [
            {"adapter_id": "dhan", "display_name": "Dhan"},
            {"adapter_id": "upstox", "display_name": "Upstox", "tried_with_real_money": true},
            {"adapter_id": "groww", "display_name": "Groww", "tried_with_real_money": false},
        ]}))
        .unwrap();
        let account = |id: &str| serde_json::json!({"adapter_id": id, "account_id": "A1"});
        let accounts: VaultAccounts = serde_json::from_value(serde_json::json!({
            "accounts": [account("dhan"), account("upstox"), account("dhan")],
        }))
        .unwrap();
        let mut read = Brokers {
            catalogue: Some(&catalogue),
            accounts: Some(&accounts),
            ..Brokers::default()
        };
        let rows: Vec<bool> = read.broker_rows().iter().map(|row| row.untried).collect();
        assert_eq!(rows, [true, false, true]);
        assert_eq!(read.untried(), ["Dhan"]);
        assert_eq!(
            w::not_tried_here(&read.untried()),
            "Not yet tried with real money: Dhan."
        );
        read.catalogue = None;
        assert!(read.untried().is_empty(), "nothing is claimed unread");
    }

    #[test]
    fn rates_read_in_words() {
        assert_eq!(rate(Some(10.0), false), "10 a second");
        assert_eq!(rate(Some(2.5), true), "2.5 a second");
        assert_eq!(rate(Some(0.0), true), w::NO_LIMIT);
        assert_eq!(rate(Some(0.0), false), "0 a second");
        assert_eq!(rate(None, true), w::NOT_SET);
        assert_eq!(rate(Some(f64::NAN), true), w::NOT_SET);
        assert_eq!(rate(Some(-1.0), true), w::NOT_SET);
    }

    #[test]
    fn sdk_states_read_as_the_terminal_said_them() {
        let attest = |status, installed: Option<&str>| SdkAttestation {
            pin: Some("pkg".into()),
            pinned_version: Some("1.0".into()),
            installed_version: installed.map(str::to_owned),
            status,
        };
        assert_eq!(sdk_words(None, None), (w::SDK_UNKNOWN.into(), Tone::Warn));
        assert_eq!(
            sdk_words(None, Some(&attest(SdkStatus::Ok, Some("1.0")))),
            ("pkg 1.0, ready".into(), Tone::Good)
        );
        assert_eq!(
            sdk_words(None, Some(&attest(SdkStatus::Mismatch, Some("0.9")))).0,
            "pkg 1.0 wanted, 0.9 installed"
        );
        assert_eq!(
            sdk_words(None, Some(&attest(SdkStatus::Missing, None))).1,
            Tone::Bad
        );
        assert_eq!(
            sdk_words(None, Some(&attest(SdkStatus::Skipped, None))).0,
            "pkg, not pinned yet"
        );
        assert_eq!(
            sdk_words(None, Some(&attest(SdkStatus::NotRequired, None))).0,
            w::SDK_NOT_NEEDED
        );
    }
}
