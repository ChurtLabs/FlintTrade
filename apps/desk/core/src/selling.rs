//! Approving the sale of shares held: what the page in Settings shows, and
//! which shares it asks for. Nothing here sells anything, and the TPIN is
//! typed on the depository's page only.

use flinttrade_core::Decimal;
use flinttrade_view::broker_held::{ApprovalWay, SellApproval};
use flinttrade_view::engine::{AccountHolding, AccountList, route};
use rust_decimal::prelude::ToPrimitive;
use serde::Serialize;

use crate::engine::client::Held;

/// The most shares one approval may name.
const MOST: usize = 100;

/// What an account may sell, and what it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Selling {
    /// What the broker says of approvals.
    pub approval: Held<SellApproval>,
    /// Its holdings, for the shares' names.
    pub holdings: Held<AccountList<AccountHolding>>,
}

/// One share to approve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToApprove {
    /// Its ISIN.
    pub isin: String,
    /// How many.
    pub quantity: u32,
}

/// One share on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// Its name, or its ISIN when the holdings do not name it.
    pub name: String,
    /// Its ISIN.
    pub isin: String,
    /// How many are held and delivered.
    pub held: Decimal,
    /// How many may be sold today; `None` when the broker does not say.
    pub approved: Option<Decimal>,
}

/// What the page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// A standing permission makes it needless.
    None,
    /// It is given in the broker's own app.
    InTheApp,
    /// It is given on a page the desk can open.
    Page {
        /// Whether the depository can be asked to send the TPIN.
        pin: bool,
    },
}

impl Selling {
    /// What there is to do; `None` while the broker gave no answer.
    #[must_use]
    pub fn need(&self) -> Option<Need> {
        let approval = self.approval.read()?;
        Some(match (approval.needed, approval.way) {
            (Some(false), _) => Need::None,
            (_, ApprovalWay::BrokersApp) => Need::InTheApp,
            (_, ApprovalWay::Page) => Need::Page { pin: approval.pin },
        })
    }

    /// The shares held, by name: as the broker counts them for a sale, or
    /// else those of the holdings that are delivered and not pledged.
    #[must_use]
    pub fn shares(&self) -> Vec<Share> {
        let holdings = self.holdings.read().map_or(&[][..], |list| &list.rows);
        let named = |isin: &str| {
            holdings
                .iter()
                .find(|row| row.isin.as_deref() == Some(isin))
                .map_or_else(|| isin.to_owned(), |row| row.symbol.clone())
        };
        let told = self.approval.read().and_then(|a| a.shares.as_ref());
        let mut shares: Vec<Share> = if let Some(told) = told {
            let share = |row: &flinttrade_view::broker_held::ApprovedShare| Share {
                name: named(&row.isin),
                isin: row.isin.clone(),
                held: row.held,
                approved: Some(row.approved),
            };
            told.rows.iter().map(share).collect()
        } else {
            // One share may be listed once for each exchange or product.
            let mut all: Vec<Share> = Vec::new();
            for row in holdings {
                let Some(isin) = row.isin.clone().filter(|isin| !isin.is_empty()) else {
                    continue;
                };
                let held = row.quantity - row.awaiting_delivery - row.pledged;
                match all.iter_mut().find(|share| share.isin == isin) {
                    Some(share) => share.held += held,
                    None => all.push(Share {
                        name: row.symbol.clone(),
                        isin,
                        held,
                        approved: None,
                    }),
                }
            }
            all
        };
        shares.retain(|share| share.held > Decimal::ZERO);
        shares.sort_by(|a, b| a.name.cmp(&b.name));
        shares
    }

    /// Whether some shares could not be read.
    #[must_use]
    pub fn some_unread(&self) -> bool {
        let told = self.approval.read().and_then(|a| a.shares.as_ref());
        match told {
            Some(told) => !told.unread.is_empty(),
            None => self
                .holdings
                .read()
                .is_none_or(|list| !list.unread.is_empty()),
        }
    }
}

/// What to ask approval for: of each share, how many are not approved yet.
#[must_use]
pub fn to_approve(shares: &[Share]) -> Vec<ToApprove> {
    shares
        .iter()
        .filter_map(|share| {
            let left = share.held - share.approved.unwrap_or_default();
            let quantity = left.trunc().to_u32().filter(|units| *units > 0)?;
            Some(ToApprove {
                isin: share.isin.clone(),
                quantity,
            })
        })
        .take(MOST)
        .collect()
}

/// The address to open for the page the engine named: a secure page
/// elsewhere, or one the engine at `engine` keeps itself. Any other is not
/// opened.
#[must_use]
pub fn page_address(url: &str, engine: &str) -> Option<String> {
    let plain = |text: &str| !text.contains(|c: char| c.is_whitespace() || c.is_control());
    if let Some(key) = url.strip_prefix(route::APPROVAL_FORMS) {
        let whole = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        return whole.then(|| format!("{engine}{url}"));
    }
    (url.starts_with("https://") && plain(url)).then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    fn from<T: DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).expect("reads")
    }

    fn holding(symbol: &str, isin: Option<&str>, [all, on_way, pledged]: [&str; 3]) -> Value {
        json!({"symbol": symbol, "exchange": "NSE", "isin": isin, "quantity": all,
            "awaiting_delivery": on_way, "pledged": pledged})
    }

    fn selling(approval: Value, holdings: &[Value]) -> Selling {
        Selling {
            approval: Held::Read(from(approval)),
            holdings: Held::Read(from(json!({"rows": holdings, "unread": []}))),
        }
    }

    #[test]
    fn what_there_is_to_do_follows_the_broker() {
        let of = |approval: Value| selling(approval, &[]).need();
        assert_eq!(
            of(json!({"needed": false, "way": "page", "pin": true, "shares": null})),
            Some(Need::None)
        );
        assert_eq!(
            of(json!({"needed": null, "way": "brokers_app", "pin": false, "shares": null})),
            Some(Need::InTheApp)
        );
        assert_eq!(
            of(json!({"needed": true, "way": "page", "pin": true})),
            Some(Need::Page { pin: true })
        );
        let mut none = selling(json!({"needed": null, "way": "page"}), &[]);
        none.approval = Held::NoAnswer;
        assert_eq!(none.need(), None);
    }

    #[test]
    fn only_shares_delivered_and_not_approved_are_asked_for() {
        // The broker says nothing of each share: the holdings do.
        let rows = [
            holding("TCS", Some("INE467B01029"), ["10", "4", "1"]),
            holding("TCS", Some("INE467B01029"), ["2", "0", "0"]),
            holding("ITC", Some("INE154A01025"), ["5", "5", "0"]),
            holding("ODD", None, ["5", "0", "0"]),
        ];
        let read = selling(json!({"needed": true, "way": "page"}), &rows);
        let shares = read.shares();
        assert_eq!(shares.len(), 1);
        assert_eq!(to_approve(&shares)[0].quantity, 7);

        // It does: its own counts, by the holdings' names.
        let told = json!({"needed": true, "way": "page", "shares": {"unread": [{}], "rows": [
            {"isin": "INE467B01029", "held": "10", "approved": "4"},
            {"isin": "INE154A01025", "held": "5", "approved": "5"},
        ]}});
        let read = selling(told, &rows);
        assert!(read.some_unread());
        let shares = read.shares();
        assert_eq!(shares[0].name, "ITC");
        assert_eq!(
            to_approve(&shares),
            [ToApprove {
                isin: "INE467B01029".to_owned(),
                quantity: 6
            }]
        );
    }

    #[test]
    fn only_a_secure_page_or_the_engines_own_is_opened() {
        let engine = "http://localhost:5100";
        let own = format!("{}ab12-cd", route::APPROVAL_FORMS);
        assert_eq!(page_address(&own, engine), Some(format!("{engine}{own}")));
        let zerodha = "https://kite.example/connect/portfolio/authorise?a=1";
        assert_eq!(page_address(zerodha, engine).as_deref(), Some(zerodha));
        for wrong in [
            "http://kite.example/",
            "file:///etc/passwd",
            "/api/v1/native/accounts/approval/../../x",
            "/api/v1/native/accounts/approval/",
            "https://kite.example/ x",
            "",
        ] {
            assert_eq!(page_address(wrong, engine), None, "{wrong}");
        }
    }
}
