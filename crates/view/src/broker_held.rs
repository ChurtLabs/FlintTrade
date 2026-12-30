//! What a broker says of the shares a person may sell, and what changed on
//! an account while FlintTrade was not looking.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

use crate::engine::AccountList;

/// Whether the shares held may be sold: the reading `approval` of an account.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SellApproval {
    /// Whether each sale needs the person's approval at the depository;
    /// `None` when the broker does not say.
    pub needed: Option<bool>,
    /// Where it is given.
    pub way: ApprovalWay,
    /// Whether the engine can have the depository send the person a TPIN.
    #[serde(default)]
    pub pin: bool,
    /// The shares, when the broker says.
    #[serde(default)]
    pub shares: Option<AccountList<ApprovedShare>>,
}

/// Where a sale is approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalWay {
    /// On a page the engine can give the address of.
    Page,
    /// In the broker's own app or site.
    #[serde(other)]
    BrokersApp,
}

/// One share held, and how many of it may be sold today.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ApprovedShare {
    /// Its ISIN.
    pub isin: String,
    /// How many the broker counts as held.
    pub held: Decimal,
    /// How many are approved.
    pub approved: Decimal,
}

/// The page to approve on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ApprovalPage {
    /// Its address: the broker's, or a path on the engine.
    pub url: String,
}

/// [`crate::engine::route::ACCOUNT_CHANGES`]'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct AccountChanges {
    /// One for each account signed in.
    pub accounts: Vec<AccountChange>,
}

/// What the first look at an account gave, after a start or a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AccountChange {
    /// Its broker.
    pub adapter_id: String,
    /// Its id there.
    pub account_id: String,
    /// How far the look is.
    pub state: LookState,
    /// When the engine last looked before.
    #[serde(default)]
    pub since: Option<IstDateTime>,
    /// What differs from then.
    #[serde(default)]
    pub changes: Vec<HeldChange>,
}

/// How far the first look at an account is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookState {
    /// Compared with what it held before.
    Compared,
    /// Nothing was kept of it before.
    FirstLook,
    /// What was kept does not read.
    Unreadable,
    /// Not read whole yet.
    #[serde(other)]
    Waiting,
}

/// One quantity that is not what it was, in signed units.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HeldChange {
    /// The contract or share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// The product.
    pub product: String,
    /// What it was.
    pub was: Decimal,
    /// What it is.
    pub now: Decimal,
}
