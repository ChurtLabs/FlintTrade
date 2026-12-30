//! The depository's approval for selling shares.
//!
//! Shares lie in a person's demat account, and a broker may take them out for
//! a sale only with their approval: for good by a signed DDPI or power of
//! attorney, or each time with the TPIN the depository (CDSL) sends them. The
//! person gives that approval on a page of the depository's or the broker's.
//! FlintTrade opens the page and reads what was approved; it never sees the
//! TPIN, and nothing here sells anything.

use flinttrade_core::accounts::book::Book;
use rust_decimal::Decimal;
use serde::Serialize;
use time::Date;

use crate::account::{Call, ReadError};
use crate::signin::BrokerSession;

/// Where the person approves a sale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalWay {
    /// On a page FlintTrade can open ([`SellApproval::approval_page`]).
    Page,
    /// Only in the broker's own app or site: its API has no way.
    #[default]
    BrokersApp,
}

/// One share held, and how many of it may be sold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approved {
    /// The ISIN.
    pub isin: String,
    /// How many the broker counts as held.
    pub held: Decimal,
    /// How many are approved for sale today.
    pub approved: Decimal,
}

/// What a broker says of an account's approvals.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Approvals {
    /// Whether each sale needs the person's approval; `None` when the broker
    /// does not say. `false` with a DDPI or power of attorney.
    pub needed: Option<bool>,
    /// Where it is given.
    pub way: ApprovalWay,
    /// Whether [`SellApproval::send_pin`] sends the TPIN. Without it the page
    /// does.
    pub pin: bool,
    /// The shares, when the broker says.
    pub shares: Option<Book<Approved>>,
}

/// Shares a person wants to be able to sell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToApprove {
    /// The ISIN.
    pub isin: String,
    /// How many.
    pub units: u32,
}

/// The page an approval is given on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalPage {
    /// The broker's page, by address.
    Url(String),
    /// A form the broker wrote for the depository's page. It is someone
    /// else's HTML: show it only cut off from FlintTrade's own pages.
    Html(String),
}

/// Approving sales at a broker. One whose API has no way keeps the answers
/// here: the person approves in the broker's own app.
pub trait SellApproval: Send + Sync {
    /// What is approved, on `today` in India.
    fn approvals<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _today: Date,
    ) -> Call<'a, Approvals, ReadError> {
        Box::pin(async { Ok(Approvals::default()) })
    }

    /// Has the depository send the person their TPIN.
    fn send_pin<'a>(&'a self, _session: &'a BrokerSession) -> Call<'a, (), ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }

    /// The page to approve selling `shares` on.
    fn approval_page<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _shares: &'a [ToApprove],
    ) -> Call<'a, ApprovalPage, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}

/// Whether an approval is needed, from the two flags that make it needless.
/// One that is not told leaves the answer open, unless the other settles it.
pub(crate) fn needed(standing: &[Option<bool>]) -> Option<bool> {
    if standing.contains(&Some(true)) {
        return Some(false);
    }
    standing.iter().all(Option::is_some).then_some(true)
}
