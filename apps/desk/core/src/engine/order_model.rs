//! The decision model the engine asks about new orders: how it stands, and
//! handing the engine its connection to Unsloth Studio.
//!
//! The engine's host answers one route for it ([`route::ORDER_MODEL`]) and
//! only while its Rust order routes are on; otherwise the route is unknown
//! and [`Client::order_model`] reads `None`. The host never gives a key
//! back.

use flinttrade_view::engine::route;
use serde::Deserialize;

use super::client::{Client, LinkError, Session, link_failure};
use super::http::{self, Method, Request, Response};

/// How the engine's decision model stands.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct OrderModel {
    /// Whether the engine has a connection to a Studio.
    pub connected: bool,
    /// Studio's address, while connected.
    #[serde(default)]
    pub address: Option<String>,
    /// The model's exact name, while connected.
    #[serde(default)]
    pub model: Option<String>,
    /// The engine's code for how it stands: `ready`, `not_ready`,
    /// `studio_down` and so on.
    #[serde(default)]
    pub state: Option<String>,
}

impl OrderModel {
    /// Whether this is `model` in the Studio at `address`, on a key Studio
    /// still takes.
    #[must_use]
    pub fn is(&self, address: &str, model: &str) -> bool {
        self.connected
            && self.address.as_deref() == Some(address)
            && self.model.as_deref() == Some(model)
            && self.state.as_deref() != Some("key_refused")
    }
}

#[derive(Deserialize)]
struct Answer {
    data: OrderModel,
}

fn read(answer: &Response) -> Result<Option<OrderModel>, LinkError> {
    match answer.status {
        200 => serde_json::from_slice::<Answer>(&answer.body)
            .map(|answer| Some(answer.data))
            .map_err(|_| LinkError::Unreadable("decision model: unreadable JSON".to_owned())),
        401 => Err(LinkError::SessionEnded),
        404 | 405 => Ok(None),
        502 | 504 => Err(LinkError::NotRunning),
        status => Err(LinkError::Unreadable(format!(
            "decision model answered {status}"
        ))),
    }
}

impl Client {
    fn order_model_route(
        &self,
        session: &Session,
        method: Method,
        body: Option<&[u8]>,
    ) -> Result<Option<OrderModel>, LinkError> {
        let answer = http::send(
            self.address,
            &Request {
                method,
                path: route::ORDER_MODEL,
                bearer: Some(session.bearer.as_str()),
                json: body,
                content_type: None,
                practice_only: false,
            },
            self.limits,
        )
        .map_err(link_failure)?;
        read(&answer)
    }

    /// How the engine's decision model stands; `None` when the engine's
    /// Rust order routes are off.
    ///
    /// # Errors
    ///
    /// [`LinkError`].
    pub fn order_model(&self, session: &Session) -> Result<Option<OrderModel>, LinkError> {
        self.order_model_route(session, Method::Get, None)
    }

    /// Hands the engine the connection in `body`, which holds the order
    /// key: the caller wipes it.
    ///
    /// # Errors
    ///
    /// [`LinkError`].
    pub fn hand_over_order_model(
        &self,
        session: &Session,
        body: &[u8],
    ) -> Result<Option<OrderModel>, LinkError> {
        self.order_model_route(session, Method::Put, Some(body))
    }

    /// Takes the connection back: the engine drops its key and refuses new
    /// orders until another is handed over.
    ///
    /// # Errors
    ///
    /// [`LinkError`].
    pub fn take_back_order_model(
        &self,
        session: &Session,
    ) -> Result<Option<OrderModel>, LinkError> {
        self.order_model_route(session, Method::Delete, None)
    }
}
