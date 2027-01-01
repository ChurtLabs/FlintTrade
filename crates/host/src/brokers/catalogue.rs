//! What a person is told of the brokers signed in to here: their names, the
//! ways in and what each asks for, written into Flask's list of brokers.
//!
//! Flask's list says which brokers its own Python adapters reach. Here a row
//! of a broker in [`Accounts`](super::Accounts) is opened, and a broker Flask
//! does not know is added after the rest. The names of the fields come from
//! the broker's own [`Way`]s, so a form cannot ask for something its sign-in
//! does not take.

use std::sync::Arc;

use flinttrade_brokers::BrokerAccount;
use flinttrade_brokers::signin::{Field, Way};
use serde_json::{Map, Value, json};

use super::accounts::PAGE;

/// Said under every way in while no order goes to these brokers from here.
const READS_ONLY: &str = "FlintTrade reads this account; it does not send live orders to it yet.";

/// The brokers whose orders people have confirmed with real money. A code goes
/// in here only once they have, for what FlintTrade then says of the broker.
const TRIED_WITH_REAL_MONEY: &[&str] = &[];

/// Whether orders at the broker `code` were.
pub(super) fn tried_with_real_money(code: &str) -> bool {
    TRIED_WITH_REAL_MONEY.contains(&code)
}

/// A broker, in words.
struct Words {
    /// [`Broker::code`](flinttrade_core::brokers::Broker::code).
    code: &'static str,
    name: &'static str,
    exchanges: &'static [&'static str],
    /// Whether it takes orders only from a registered address.
    fixed_address: bool,
    ways: &'static [WayWords],
}

/// One way in, in words.
struct WayWords {
    /// [`Way::code`].
    code: &'static str,
    label: &'static str,
    description: &'static str,
}

const fn way(code: &'static str, label: &'static str, description: &'static str) -> WayWords {
    WayWords {
        code,
        label,
        description,
    }
}

const BROKERS: &[Words] = &[
    Words {
        code: "upstox",
        name: "Upstox",
        exchanges: &["NSE", "BSE", "NFO", "BFO", "CDS", "BCD", "MCX"],
        fixed_address: true,
        ways: &[
            way(
                PAGE,
                "Log in with Upstox",
                "Approve access on Upstox's page. Register the redirect URL shown here with your app under Developer, Apps.",
            ),
            way(
                "token",
                "Access token",
                "Paste an access token you already made with your Upstox app. It ends at 3:30 in the morning.",
            ),
        ],
    },
    Words {
        code: "zerodha",
        name: "Zerodha",
        exchanges: &["NSE", "BSE", "NFO", "BFO", "CDS", "BCD", "MCX"],
        fixed_address: true,
        ways: &[way(
            PAGE,
            "Log in with Kite",
            "Approve access on Kite's page, once each day. Register the redirect URL shown here with your Kite Connect app.",
        )],
    },
    Words {
        code: "tradesmart",
        name: "TradeSmart",
        exchanges: &["NSE", "BSE", "NFO", "BFO", "CDS", "MCX"],
        fixed_address: true,
        ways: &[way(
            PAGE,
            "Log in with TradeSmart",
            "Approve access on TradeSmart's page. Register the redirect URL shown here with your API key.",
        )],
    },
    Words {
        code: "deltaexchange",
        name: "Delta Exchange",
        exchanges: &["CRYPTO"],
        fixed_address: false,
        ways: &[way(
            "token",
            "API key and secret",
            "Paste an API key and its secret. A key works only at the venue it was made at.",
        )],
    },
    Words {
        code: "dhan",
        name: "Dhan",
        exchanges: &["NSE", "BSE", "NFO", "BFO", "CDS", "BCD", "MCX"],
        fixed_address: true,
        ways: &[
            way(
                PAGE,
                "Log in with Dhan",
                "Approve access on Dhan's page. Name the account by your Dhan client ID, and register the redirect URL shown here with your app.",
            ),
            way(
                "token",
                "Access token",
                "Paste a token made on web.dhan.co, under Access DhanHQ APIs. It lasts a day.",
            ),
        ],
    },
    Words {
        code: "groww",
        name: "Groww",
        exchanges: &["NSE", "BSE", "NFO", "BFO"],
        fixed_address: true,
        ways: &[
            way(
                "approval",
                "API key and secret",
                "Approve the key on Groww's API Keys page first; Groww asks for that every day.",
            ),
            way(
                "totp",
                "API key and one-time code",
                "Enter the API key and the code your authenticator app shows now.",
            ),
            way(
                "token",
                "Access token",
                "Paste a token made on Groww's API Keys page. It ends at 6 in the morning.",
            ),
        ],
    },
    Words {
        code: "indmoney",
        name: "INDmoney",
        exchanges: &["NSE", "BSE", "NFO", "BFO", "MCX"],
        fixed_address: true,
        ways: &[
            way(
                "totp",
                "PIN and one-time code",
                "Enter your PIN and the code your authenticator app shows now. FlintTrade does not keep the PIN.",
            ),
            way(
                "token",
                "Access token",
                "Paste a token made on INDstocks' API page. It ends at 7 in the morning.",
            ),
        ],
    },
    Words {
        code: "kotakneo",
        name: "Kotak Neo",
        exchanges: &["NSE", "BSE", "NFO", "BFO", "CDS", "BCD", "MCX"],
        fixed_address: true,
        ways: &[way(
            "totp",
            "PIN and one-time code",
            "Name the account by your client code (UCC), shown in your profile in the Neo app. Enter the access token from Trade API in the Neo app, your mobile number, your PIN and the code your authenticator app shows now. FlintTrade does not keep the PIN.",
        )],
    },
];

fn words(code: &str) -> Option<&'static Words> {
    BROKERS.iter().find(|words| words.code == code)
}

/// Every broker's code and name, in the order they are shown.
pub(crate) fn names() -> impl Iterator<Item = (&'static str, &'static str)> {
    BROKERS.iter().map(|words| (words.code, words.name))
}

/// The name of the broker `code` is for, or the code itself.
pub(super) fn name(code: &str) -> &str {
    words(code).map_or(code, |words| words.name)
}

/// What a field is called, and a line of help.
fn field_words(name: &str) -> (&str, &'static str) {
    match name {
        "api_key" => ("API key", ""),
        "api_secret" => ("API secret", ""),
        "access_token" => ("Access token", ""),
        "client_id" => ("Client ID", ""),
        "mobile_number" => ("Mobile number", ""),
        "totp" => ("6-digit one-time code", ""),
        "mpin" => ("PIN", "Asked for at each sign-in, and never kept."),
        "environment" => (
            "Venue",
            "One of india_prod, india_testnet, global_prod, global_testnet.",
        ),
        other => (other, ""),
    }
}

fn form_field(field: &Field) -> Value {
    let (label, help) = field_words(field.name);
    json!({
        "name": field.name, "label": label, "secret": field.hidden,
        "required": true, "help": help,
    })
}

fn form(way: &Way, words: Option<&WayWords>) -> Value {
    let page = way.code == PAGE;
    let fields: Vec<_> = way
        .fields
        .iter()
        // The account's own name is the client id, at Kotak Neo too.
        .filter(|field| field.name != "ucc" && (!page || field.name != "client_id"))
        .map(form_field)
        .collect();
    let (label, how) = words.map_or((way.code, ""), |words| (words.label, words.description));
    json!({
        "id": way.code,
        "label": label,
        "kind": if page { "oauth" } else { "direct" },
        "description": format!("{how} {READS_ONLY}").trim_start(),
        "fields": fields,
        "credential_defaults": {},
    })
}

/// The forms for each way in to `broker`.
fn forms(broker: &dyn BrokerAccount, words: Option<&Words>) -> Vec<Value> {
    let worded = |way: &Way| words?.ways.iter().find(|words| words.code == way.code);
    let mut forms: Vec<_> = broker
        .ways()
        .iter()
        .map(|way| form(way, worded(way)))
        .collect();
    if broker.broker().code() == "upstox" {
        // The same field as a day's token, for one that never trades.
        let year_long = broker.ways().iter().find(|way| way.code == "token");
        forms.extend(year_long.map(|way| {
            let words = self::way(
                "analytics",
                "Analytics token (read-only)",
                "Paste the year-long Analytics token from Upstox's Developer page. It never trades, and reads the account only from an address registered with Upstox.",
            );
            let mut form = form(way, Some(&words));
            form["id"] = json!(words.code);
            form["credential_defaults"] = json!({"read_only": "true"});
            form
        }));
    }
    forms
}

/// Opens `row`: nothing of Flask's stands between a person and the sign-in.
fn open(row: &mut Map<String, Value>) {
    row.insert("connectable".into(), json!(true));
    row.insert("native_connect_blockers".into(), json!([]));
    row.insert("sdk_pin".into(), Value::Null);
    row.insert(
        "sdk_attestation".into(),
        json!({"pin": null, "pinned_version": null, "installed_version": null,
               "status": "not_required"}),
    );
}

/// Writes `brokers` into Flask's list of brokers to connect, or into its
/// list of brokers with tools of their own; `false` when it is neither.
pub(super) fn tell(list: &mut Value, brokers: &[Arc<dyn BrokerAccount>], redirect: &str) -> bool {
    if let Some(rows) = list
        .pointer_mut("/data/brokers")
        .and_then(Value::as_array_mut)
    {
        for broker in brokers {
            connect_row(rows, broker.as_ref(), redirect);
        }
        return true;
    }
    let Some(rows) = list.get_mut("brokers").and_then(Value::as_array_mut) else {
        return false;
    };
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        if brokers
            .iter()
            .any(|broker| is_row_of(row, broker.broker().code()))
        {
            open(row);
        }
    }
    true
}

fn is_row_of(row: &Map<String, Value>, code: &str) -> bool {
    row.get("adapter_id").and_then(Value::as_str) == Some(code)
}

fn connect_row(rows: &mut Vec<Value>, broker: &dyn BrokerAccount, redirect: &str) {
    let code = broker.broker().code();
    let words = words(code);
    let known = rows
        .iter()
        .position(|row| row.as_object().is_some_and(|row| is_row_of(row, code)));
    let at = known.unwrap_or_else(|| {
        rows.push(json!({
            "adapter_id": code,
            "display_name": name(code),
            "requires_static_ip": words.is_some_and(|words| words.fixed_address),
            "mcp": null,
            // No order updates are taken from these brokers.
            "postback_uri": "",
        }));
        rows.len() - 1
    });
    let Some(row) = rows.get_mut(at).and_then(Value::as_object_mut) else {
        return;
    };
    open(row);
    row.insert("auth_methods".into(), json!(forms(broker, words)));
    row.insert("oauth_redirect_uri".into(), json!(redirect));
    row.insert(
        "tried_with_real_money".into(),
        json!(tried_with_real_money(code)),
    );
    if let Some(words) = words {
        // Flask's list is of its own adapters, such as Groww's with MCX.
        row.insert("exchanges".into(), json!(words.exchanges));
    }
}
