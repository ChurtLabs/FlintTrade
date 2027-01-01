//! Sends one request to an AI provider.
//!
//! Each is sent once. No redirect is followed, so a key goes only to the
//! address it was kept for, and `https` checks the certificate with no way
//! to skip it. What a provider writes in a refusal is never shown or kept:
//! only the fault it stands for.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use flinttrade_providers::answer::Fault;
use flinttrade_providers::ask::Request;
use reqwest::header::{CONTENT_TYPE, HeaderValue};

/// The most bytes read of an answer: a list of some hundred models fits.
const ANSWER_LIMIT: usize = 8 << 20;

/// The connections: one for the user's own servers, one for companies.
pub struct Sender {
    own: reqwest::Client,
    cloud: reqwest::Client,
}

fn fault(error: &reqwest::Error) -> Fault {
    if error.is_timeout() {
        Fault::TooSlow
    } else {
        Fault::NotReached
    }
}

impl Sender {
    /// # Errors
    ///
    /// When secure connections can't be set up on this computer.
    pub fn new() -> reqwest::Result<Self> {
        let plain = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
        };
        Ok(Self {
            own: plain()
                .no_proxy()
                // `localhost` is this computer and never looked up.
                .resolve("localhost", SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                .build()?,
            cloud: plain().build()?,
        })
    }

    /// The status and the answer.
    pub async fn send(
        &self,
        own: bool,
        request: Request,
        limit: Duration,
    ) -> Result<(u16, Vec<u8>), Fault> {
        let client = if own { &self.own } else { &self.cloud };
        let mut call = match request.body {
            Some(body) => client
                .post(&request.url)
                .header(CONTENT_TYPE, "application/json")
                .body(body),
            None => client.get(&request.url),
        }
        .timeout(limit);
        for (name, value) in &request.headers {
            let mut value = HeaderValue::from_str(value).map_err(|_| Fault::KeyRefused)?;
            value.set_sensitive(true);
            call = call.header(*name, value);
        }
        let mut response = call.send().await.map_err(|error| fault(&error))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| fault(&error))? {
            if body.len() + chunk.len() > ANSWER_LIMIT {
                return Err(Fault::Unreadable);
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, body))
    }
}
