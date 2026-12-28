//! Handing the engine the decision model the user chose.
//!
//! The engine asks the model with a key of its own, never the user's. With
//! the user's full key the desk has Studio make an inference-only
//! `FlintTrade orders` key, and passes Studio's answer straight on to the
//! engine on this computer, which takes no other kind. The desk keeps
//! neither the key nor the answer. Once the engine has the new key, the
//! order keys FlintTrade made before are revoked in Studio; a key the user
//! made never is.
//!
//! These calls block, so they run on the background executor.

use std::time::Duration;

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::ApiKeyCreate;
use flinttrade_studio::client::{self, Client as Studio, read_created_key};
use flinttrade_studio::key::ApiKey;
use flinttrade_studio::keys::{ApiKeyList, stale_order_keys};
use zeroize::Zeroizing;

use crate::engine::client::{Client, LinkError, Session};
use crate::engine::http::{self, Failure, Limits, json_string};
use crate::engine::order_model::OrderModel;

/// Making, listing and revoking keys.
const KEYS: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(10),
    body: 1 << 20,
};

/// Where the engine's decision model stands after [`sync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Synced {
    /// The engine's Rust order routes are off: it asks no model through
    /// this route, and no key was made.
    NotServed,
    /// The engine has the chosen model already.
    Stands(OrderModel),
    /// The engine has another model, or none, and it is too soon to hand
    /// this one over again.
    Waiting,
    /// The chosen model was handed over now.
    HandedOver(OrderModel),
}

/// Why the model could not be handed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The engine did not take it.
    Engine(LinkError),
    /// Studio did not answer.
    Studio(Failure),
    /// Studio did not make an inference-only key.
    NoKey,
}

/// Studio at one address, with the user's full key.
struct Keys<'a> {
    address: &'a StudioAddress,
    client: Studio,
    key: &'a ApiKey,
}

impl Keys<'_> {
    fn revoke(&self, id: &str) {
        // Best effort: a key left behind still reaches only inference.
        if let Ok(request) = self.client.revoke_key(self.key, id) {
            let _ = http::send_studio(self.address, request, KEYS);
        }
    }

    fn revoke_older_than(&self, id: &str) {
        let Ok(request) = self.client.keys(self.key) else {
            return;
        };
        let Ok(answer) = http::send_studio(self.address, request, KEYS) else {
            return;
        };
        if let Ok(list) = client::read::<ApiKeyList>(answer.status, &answer.body) {
            for stale in stale_order_keys(&list, Some(id)) {
                self.revoke(&stale);
            }
        }
    }
}

/// Reads how the engine's decision model stands and, when it is not `model`
/// in the Studio at `address`, hands that over with a new order key, if
/// `may_hand_over`.
///
/// # Errors
///
/// [`Fault`]. A key made for a hand-over the engine did not take is
/// revoked.
pub fn sync(
    engine: &Client,
    session: &Session,
    address: &StudioAddress,
    key: &ApiKey,
    model: &str,
    may_hand_over: bool,
) -> Result<Synced, Fault> {
    let base = address.base_url();
    match engine.order_model(session).map_err(Fault::Engine)? {
        None => return Ok(Synced::NotServed),
        Some(now) if now.is(&base, model) => return Ok(Synced::Stands(now)),
        Some(_) if !may_hand_over => return Ok(Synced::Waiting),
        Some(_) => {}
    }
    let keys = Keys {
        address,
        client: Studio::new(address.clone()),
        key,
    };
    let request = keys
        .client
        .create_key(key, &ApiKeyCreate::for_orders())
        .map_err(|_| Fault::NoKey)?;
    let made = http::send_studio(address, request, KEYS).map_err(Fault::Studio)?;
    let id = read_created_key(made.status, &made.body)
        .map_err(|_| Fault::NoKey)?
        .id()
        .to_owned();

    // Sized first, so the key is never left behind in a buffer that grew.
    let mut body = Zeroizing::new(Vec::with_capacity(
        2 * (base.len() + model.len()) + made.body.len() + 64,
    ));
    body.extend_from_slice(b"{\"address\":");
    json_string(&mut body, base.as_bytes());
    body.extend_from_slice(b",\"model\":");
    json_string(&mut body, model.as_bytes());
    body.extend_from_slice(b",\"created_key\":");
    body.extend_from_slice(&made.body);
    body.push(b'}');

    match engine.hand_over_order_model(session, &body) {
        Ok(Some(stands)) => {
            keys.revoke_older_than(&id);
            Ok(Synced::HandedOver(stands))
        }
        Ok(None) => {
            keys.revoke(&id);
            Ok(Synced::NotServed)
        }
        Err(error) => {
            keys.revoke(&id);
            Err(Fault::Engine(error))
        }
    }
}
