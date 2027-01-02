//! The bodies the host answers with.

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::BodyExt as _;
use http_body_util::combinators::BoxBody;
use hyper::body::Incoming;

/// The body type the host answers with.
pub type Body = BoxBody<Bytes, hyper::Error>;

/// A whole body.
pub fn full(bytes: Bytes) -> Body {
    http_body_util::Full::new(bytes)
        .map_err(|never| match never {})
        .boxed()
}

/// A JSON error.
pub fn json_error(status: StatusCode, message: &str) -> Response<Body> {
    json(
        status,
        format!("{{\"message\":\"{message}\",\"status\":\"error\"}}\n"),
    )
}

/// The answer to a request no part of the host serves. The desk reads 503 as
/// "not open" and goes on with the rest.
pub(crate) fn not_served(request: &Request<Incoming>) -> Response<Body> {
    if request.method() == Method::GET && request.uri().path() == "/healthz" {
        return json(StatusCode::OK, "{\"status\":\"ok\"}\n".to_owned());
    }
    json_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "This part of FlintTrade is not in this version yet",
    )
}

fn json(status: StatusCode, body: String) -> Response<Body> {
    let mut response = Response::new(full(Bytes::from(body)));
    *response.status_mut() = status;
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    response
}
