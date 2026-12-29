//! Live requests on the official Upstox SDK's client.

use upstox_client::apis::configuration::Configuration;

use crate::secret::AccessToken;
use crate::transport::{Method, Request, Response, Transport, TransportError, encode_query};

/// Sends requests with the SDK's [`Configuration`]: its HTTP client, its
/// host choice (the HFT host for orders on the default host, the sandbox's
/// own paths only in sandbox mode) and its SDK and user-agent headers. The
/// token is the session's, not the configuration's.
#[derive(Debug, Clone)]
pub struct SdkTransport {
    configuration: Configuration,
}

impl SdkTransport {
    /// A transport over `configuration`. Its own tokens are never sent.
    #[must_use]
    pub const fn new(configuration: Configuration) -> Self {
        Self { configuration }
    }

    /// Posts an already encoded `form` to `path` with no token, as signing
    /// in needs.
    ///
    /// # Errors
    ///
    /// [`TransportError`] when there is no answer.
    pub async fn send_form(
        &self,
        path: &'static str,
        form: String,
    ) -> Result<Response, TransportError> {
        let url = self.url(path)?;
        let builder = self
            .headers(self.configuration.client.post(url))
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(form);
        answer(builder).await
    }

    fn url(&self, path: &'static str) -> Result<String, TransportError> {
        let base = upstox_client::upstox::base_path::<()>(&self.configuration, path)
            .map_err(|_| TransportError::Refused)?;
        Ok(format!("{base}{path}"))
    }

    fn headers(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let builder = upstox_client::upstox::sdk_headers(builder)
            .header(reqwest::header::ACCEPT, "application/json");
        match &self.configuration.user_agent {
            Some(agent) => builder.header(reqwest::header::USER_AGENT, agent),
            None => builder,
        }
    }
}

async fn answer(builder: reqwest::RequestBuilder) -> Result<Response, TransportError> {
    let answer = builder.send().await.map_err(|_| TransportError::Failed)?;
    let status = answer.status();
    let body = answer.text().await.map_err(|_| TransportError::Failed)?;
    Ok(Response {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().to_owned(),
        body,
    })
}

const fn method(method: Method) -> reqwest::Method {
    match method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
        Method::Put => reqwest::Method::PUT,
        Method::Delete => reqwest::Method::DELETE,
    }
}

impl Transport for SdkTransport {
    async fn send(
        &self,
        token: &AccessToken,
        request: &Request,
    ) -> Result<Response, TransportError> {
        let mut url = self.url(request.path)?;
        if !request.query.is_empty() {
            url.push('?');
            url.push_str(&encode_query(&request.query));
        }
        let mut builder = self
            .headers(
                self.configuration
                    .client
                    .request(method(request.method), url),
            )
            .bearer_auth(token.expose_secret());
        if let Some(body) = &request.body {
            builder = builder
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.clone());
        }
        answer(builder).await
    }
}
