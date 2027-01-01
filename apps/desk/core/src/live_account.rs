//! The account Live orders go to: one the person picks, of those signed in.
//!
//! Its id at the broker is shown masked. Nothing here sends an order.

use flinttrade_view::brokers::masked_id;
use flinttrade_view::engine::AccountStatusPage;

use crate::engine::client::AccountId;

/// A broker account that is signed in now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveAccount {
    /// Its ids, as the engine knows it.
    pub id: AccountId,
    /// Its broker and masked id: `Upstox ••••12AB`.
    pub name: String,
    /// Whether its broker takes an order with its stop-loss and target in
    /// one.
    pub whole: bool,
    /// Whether FlintTrade's orders at its broker were tried with real money.
    pub tried: bool,
}

/// The accounts of `page` that are signed in, in the engine's order. One
/// signed in for reading only takes no order, so it is not among them.
#[must_use]
pub fn signed_in(page: &AccountStatusPage) -> Vec<LiveAccount> {
    page.accounts
        .iter()
        .filter(|account| account.connected && account.read_only != Some(true))
        .map(|account| {
            let broker = account.broker_display.as_deref().unwrap_or(&account.broker);
            LiveAccount {
                id: AccountId {
                    adapter: account.broker.clone(),
                    account: account.account_id.clone(),
                },
                name: format!("{broker} {}", masked_id(&account.account_id)),
                whole: account.exits_with_entry == Some(true),
                tried: account.tried_with_real_money == Some(true),
            }
        })
        .collect()
}

/// The account orders go to: the one `picked` while it is signed in, and
/// the only one there is when none was picked. An account picked and signed
/// out since is not replaced by another.
#[must_use]
pub fn in_use<'a>(
    accounts: &'a [LiveAccount],
    picked: Option<&AccountId>,
) -> Option<&'a LiveAccount> {
    match (picked, accounts) {
        (Some(id), _) => accounts.iter().find(|account| account.id == *id),
        (None, [only]) => Some(only),
        (None, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(rows: &[(&str, &str, bool)]) -> AccountStatusPage {
        let accounts: Vec<_> = rows
            .iter()
            .map(|(broker, id, connected)| {
                serde_json::json!({"broker": broker, "broker_display": "Upstox",
                    "account_id": id, "name": id, "enabled": true, "connected": connected,
                    "authenticated": connected, "needs_reauth": false})
            })
            .collect();
        serde_json::from_value(serde_json::json!({"accounts": accounts, "summary":
            {"total": 0, "connected": 0, "authenticated": 0, "needs_reauth": 0}}))
        .expect("page")
    }

    #[test]
    fn only_signed_in_accounts_are_offered_and_their_ids_are_masked() {
        let all = signed_in(&page(&[
            ("upstox", "AB12CD34", true),
            ("upstox", "ZZ99YY88", false),
        ]));
        assert_eq!(all.len(), 1);
        assert!(all[0].name.starts_with("Upstox "));
        assert!(!all[0].name.contains("AB12CD34"));
    }

    #[test]
    fn an_account_signed_in_for_reading_only_is_not_offered() {
        let mut one = page(&[("upstox", "AB12CD34", true)]);
        one.accounts[0].read_only = Some(true);
        assert_eq!(signed_in(&one), []);
        one.accounts[0].read_only = Some(false);
        assert_eq!(signed_in(&one).len(), 1);
    }

    #[test]
    fn a_picked_account_that_signed_out_is_not_replaced() {
        let two = signed_in(&page(&[("upstox", "A1", true), ("zerodha", "B2", true)]));
        assert_eq!(in_use(&two, None), None, "two: the person picks");
        assert_eq!(in_use(&two, Some(&two[1].id)), Some(&two[1]));
        let one = &two[..1];
        assert_eq!(in_use(one, None), Some(&two[0]));
        assert_eq!(in_use(one, Some(&two[1].id)), None);
    }
}
