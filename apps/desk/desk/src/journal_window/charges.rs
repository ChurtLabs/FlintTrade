//! The Charges tab: what each Upstox account was charged on the days
//! chosen, beside FlintTrade's estimates for the trades it kept there.

use flinttrade_core::Decimal;
use flinttrade_desk_core::engine::client::{BrokerTold, Client, LinkError, Part as Read, Session};
use flinttrade_screens::tracking::{
    Tone as PageTone,
    board::{Cell, Column, Table},
    page::{Part, Tile},
};
use flinttrade_view::broker_charges::{BrokerCharges, MOST_DAYS, TELL};
use flinttrade_view::en_in;
use flinttrade_view::words::broker_charges as w;
use gpui_kit::Task;
use time::Date;

use crate::engine::now_ist;
use crate::page::{Builder, column};

/// One account by its name, and what its broker said.
pub(super) type Account = (String, BrokerTold<BrokerCharges>);

/// What the tab knows.
#[derive(Default)]
pub(super) struct Charges {
    /// The accounts, `None` while they are read.
    pub(super) accounts: Option<Vec<Account>>,
    /// The days they were read for.
    pub(super) of: Option<(Date, Date)>,
    /// The read on its way.
    pub(super) reading: Option<Task<()>>,
    /// The engine gave no answer.
    pub(super) failed: bool,
}

/// Whether `range` is more days than one ask takes.
pub(super) fn too_long((start, end): (Date, Date)) -> bool {
    (end - start).whole_days() >= MOST_DAYS
}

/// Reads every account of a broker that says what it charged, one after the
/// other.
pub(super) fn read(
    client: &Client,
    session: &Session,
    range: (Date, Date),
) -> Result<Vec<Account>, LinkError> {
    // No broker answers for days still to come.
    let range = (range.0, range.1.min(now_ist().date()));
    let Read::Read(vault) = client.broker_accounts(session)? else {
        return Ok(Vec::new());
    };
    vault
        .accounts
        .iter()
        .filter(|one| TELL.contains(&one.adapter_id.as_str()))
        .map(|one| {
            let of = (one.adapter_id.as_str(), one.account_id.as_str());
            let name = flinttrade_view::brokers::account_name(of.0, of.1);
            Ok((name, client.broker_charges(session, of, range)?))
        })
        .collect()
}

/// A gap between charged and estimated: how far, and which way.
fn gap(difference: Option<Decimal>) -> String {
    difference.map_or_else(
        || w::NOT_KNOWN.to_owned(),
        |gap| format!("₹{}", en_in::signed(gap, 2)).replacen("₹+", "+₹", 1),
    )
}

fn rupees(amount: Option<Decimal>) -> String {
    amount.map_or_else(
        || w::NOT_KNOWN.to_owned(),
        |amount| en_in::rupees(amount, 2),
    )
}

/// The tab for `range`.
pub(super) fn page(b: &mut Builder, range: (Date, Date), charges: &Charges) {
    b.quiet("charges-detail", w::DETAIL);
    if too_long(range) {
        b.warning("charges-long", w::TOO_LONG);
        return;
    }
    let Some(accounts) = &charges.accounts else {
        let why = if charges.failed { w::LATER } else { w::READING };
        b.quiet("charges-reading", why);
        return;
    };
    if accounts.is_empty() {
        b.quiet("charges-none", w::NO_ACCOUNT);
    }
    for (at, (name, told)) in accounts.iter().enumerate() {
        b.heading(&format!("charges-{at}"), name, None);
        let why = match told {
            BrokerTold::Read(charges) if !charges.segments.is_empty() => {
                account(b, at, charges);
                continue;
            }
            BrokerTold::Read(charges) if !charges.unread.is_empty() => w::LATER,
            BrokerTold::Read(_) | BrokerTold::None => w::NOTHING,
            BrokerTold::SignIn => w::SIGN_IN,
            BrokerTold::Later => w::LATER,
            BrokerTold::Plan | BrokerTold::Never => w::NEVER,
        };
        b.quiet(&format!("charges-why-{at}"), why);
    }
}

fn account(b: &mut Builder, at: usize, charges: &BrokerCharges) {
    let tile = |label: &str, value: String| Tile {
        label: label.to_owned(),
        value,
        tone: PageTone::Plain,
        detail: None,
    };
    b.add(
        format!("charges-tiles-{at}"),
        Part::Tiles {
            tiles: vec![
                tile(w::CHARGED, rupees(Some(charges.total.charged))),
                tile(w::ESTIMATED, rupees(charges.total.estimated)),
                tile(w::DIFFERENCE, gap(charges.difference())),
            ],
        },
    );
    if !charges.unread.is_empty() {
        let kinds: Vec<&str> = charges.unread.iter().map(|code| w::kind(code)).collect();
        b.warning(&format!("charges-unread-{at}"), w::unread(&kinds));
    }
    if charges.not_estimated() > 0 {
        b.quiet(
            &format!("charges-short-{at}"),
            w::not_estimated(charges.not_estimated()),
        );
    }
    let figures = |title: &str| Column {
        numbers: true,
        ..column(title, 120.0, false)
    };
    b.table(
        &format!("charges-kinds-{at}"),
        Table {
            columns: vec![
                column(w::KIND, 180.0, false),
                figures(w::TRADES),
                figures(w::CHARGED),
                figures(w::ESTIMATED),
                figures(w::DIFFERENCE),
            ],
            rows: charges
                .segments
                .iter()
                .map(|one| {
                    vec![
                        Cell::plain(w::kind(&one.segment)),
                        Cell::plain(one.trades.to_string()),
                        Cell::plain(rupees(Some(one.charged.total))),
                        Cell::plain(rupees(one.estimated)),
                        Cell::plain(gap(one.difference())),
                    ]
                })
                .collect(),
        },
    );
    let kinds = charges.by_kind();
    if !kinds.is_empty() {
        b.table(
            &format!("charges-parts-{at}"),
            Table {
                columns: vec![column(w::BY_KIND, 180.0, false), figures(w::CHARGED)],
                rows: kinds
                    .into_iter()
                    .map(|(name, amount)| {
                        vec![Cell::plain(name), Cell::plain(rupees(Some(amount)))]
                    })
                    .collect(),
            },
        );
    }
    b.quiet(&format!("charges-kept-{at}"), w::KEPT_ONLY);
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const WEEK: (Date, Date) = (date!(2026 - 12 - 21), date!(2026 - 12 - 27));

    fn text(range: (Date, Date), accounts: Option<Vec<Account>>) -> String {
        let charges = Charges {
            accounts,
            ..Charges::default()
        };
        let mut b = Builder::window();
        page(&mut b, range, &charges);
        serde_json::to_string(&b.finish()).expect("page")
    }

    fn charges(not_estimated: u32) -> BrokerCharges {
        serde_json::from_str(&format!(
            r#"{{"account":"upstox/main","segments":[{{"segment":"shares","charged":{{
            "total":"59.77","brokerage":"20","gst":"3.7","stt":"15","stamp_duty":"2",
            "exchange":"0.56","clearing":"0","ipft":"0","sebi":"0.01","depository":"18.5",
            "others":"0"}},"estimated":"58","trades":2,"not_estimated":{not_estimated}}}],
            "total":{{"charged":"59.77","estimated":"58"}},"unread":["currency"]}}"#
        ))
        .expect("charges")
    }

    #[::core::prelude::v1::test]
    fn charged_stands_beside_estimated() {
        let told = vec![("Upstox".to_owned(), BrokerTold::Read(charges(0)))];
        let all = text(WEEK, Some(told));
        for said in ["₹59.77", "₹58.00", "+₹1.77", w::BROKERAGE, "currency"] {
            assert!(all.contains(said), "{said}");
        }
        // A trade with no estimate leaves nothing to compare.
        let told = vec![("Upstox".to_owned(), BrokerTold::Read(charges(1)))];
        let all = text(WEEK, Some(told));
        assert!(!all.contains("+₹1.77") && all.contains(w::NOT_KNOWN));
        assert!(all.contains(&w::not_estimated(1)));
    }

    #[::core::prelude::v1::test]
    fn what_cannot_be_read_says_why() {
        let said = |told| text(WEEK, Some(vec![("Upstox".to_owned(), told)]));
        assert!(said(BrokerTold::SignIn).contains(w::SIGN_IN));
        assert!(said(BrokerTold::Later).contains(w::LATER));
        assert!(said(BrokerTold::None).contains(w::NOTHING));
        assert!(text(WEEK, None).contains(w::READING));
        assert!(text(WEEK, Some(Vec::new())).contains(w::NO_ACCOUNT));
    }

    #[::core::prelude::v1::test]
    fn a_year_is_the_most_of_one_ask() {
        assert!(!too_long((date!(2026 - 01 - 01), date!(2026 - 12 - 31))));
        assert!(!too_long((date!(2026 - 01 - 01), date!(2027 - 01 - 01))));
        assert!(too_long((date!(2026 - 01 - 01), date!(2027 - 01 - 02))));
        assert!(text((date!(2025 - 01 - 01), date!(2026 - 12 - 31)), None).contains(w::TOO_LONG));
    }
}
