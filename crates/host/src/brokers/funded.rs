//! `GET …/<broker>/<account>/funded-shares`: the shares the broker lends money
//! to buy (MTF).
//!
//! Only Upstox publishes such a list that FlintTrade reads. At another broker
//! an order for a share it does not fund comes back refused.

use flinttrade_core::brokers::Broker;
use http::{Response, StatusCode};
use serde_json::json;

use super::{BrokerRoutes, READ_SCOPE, Refusal, answer};
use crate::link::AccountRef;
use crate::reply::Body;

fn unavailable(reason: &str) -> Refusal {
    Box::new(answer(
        StatusCode::CONFLICT,
        json!({"error": "funded_shares_unavailable", "reason": reason}),
    ))
}

impl BrokerRoutes {
    /// The shares the account's broker funds, and the day its list is from.
    pub(super) fn funded_shares(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        if Broker::from_code(&account.adapter) != Some(Broker::Upstox) {
            return Err(unavailable("unsupported"));
        }
        let listed = self.accounts.names().upstox.funded();
        let (day, shares) = listed.ok_or_else(|| unavailable("not_read"))?;
        let shares: Vec<_> = shares
            .iter()
            .map(|(exchange, symbol)| json!({"exchange": exchange.code(), "symbol": symbol}))
            .collect();
        Ok(answer(
            StatusCode::OK,
            json!({"status": "success", "data": {"as_of": day.to_string(), "shares": shares}}),
        ))
    }
}
