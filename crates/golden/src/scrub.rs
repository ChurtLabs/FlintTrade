//! Keeps secrets out of cassettes and lets a replay use fresh tokens.
//!
//! While recording, request fields that hold a secret (a password, a PIN, an
//! API key) become `${secret:<name>}`, and response fields that hand out a
//! token or cookie become `${bind:<name>}`. Every later appearance of a bound
//! value is replaced by its placeholder too. On replay, secrets come from the
//! environment and binds are learned from the live responses.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::cassette::{Body, Request, Response};

static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\$\{(secret|bind|redacted):([^}]+)\}").expect("valid placeholder regex")
});

/// Values shorter than this are only replaced where they stand alone, never
/// inside a longer string, so short values like `1` are left as they are.
const MIN_EMBEDDED_LEN: usize = 8;

/// Request fields whose value is a secret the user typed.
pub fn is_secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    const EXACT: &[&str] = &[
        "password",
        "passcode",
        "pin",
        "totp",
        "otp",
        "secret",
        "api_key",
        "apikey",
        "api_secret",
        "client_secret",
        "mpin",
        "private_key",
    ];
    const SUFFIXES: &[&str] = &["_password", "_pin", "_secret", "_token", "_otp", "_totp"];
    EXACT.contains(&key.as_str()) || SUFFIXES.iter().any(|suffix| key.ends_with(suffix))
}

/// Response fields whose value is a token the client sends back later.
pub fn is_token_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "token"
            | "access_token"
            | "refresh_token"
            | "csrf_token"
            | "session_token"
            | "id_token"
            | "jwt"
    ) || key.ends_with("_token")
}

/// Response fields that hand out a secret the client never sends back as
/// is: recovery codes, authenticator seeds.
fn is_response_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    is_secret_key(&lower)
        || matches!(
            lower.as_str(),
            "backup_codes"
                | "recovery_codes"
                | "totp_uri"
                | "provisioning_uri"
                | "otpauth_uri"
                | "master_password"
        )
}

fn redacted(name: &str) -> String {
    format!("${{redacted:{name}}}")
}

/// Cookies whose name suggests they carry a session or credential.
fn is_credential_cookie(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["session", "sid", "auth", "token", "csrf", "jwt", "remember"]
        .iter()
        .any(|part| name.contains(part))
}

/// Request headers that carry credentials.
const CREDENTIAL_HEADERS: &[&str] = &["authorization", "x-api-key", "x-csrf-token"];

fn secret(name: &str) -> String {
    format!("${{secret:{name}}}")
}

fn bind(name: &str) -> String {
    format!("${{bind:{name}}}")
}

/// True when the whole string is one placeholder.
pub fn whole_placeholder(text: &str) -> Option<(&str, &str)> {
    let captures = PLACEHOLDER.captures(text)?;
    let whole = captures.get(0)?;
    (whole.start() == 0 && whole.end() == text.len()).then(|| {
        let kind = captures.get(1).map_or("", |m| m.as_str());
        let name = captures.get(2).map_or("", |m| m.as_str());
        (kind, name)
    })
}

/// The recording side: finds secrets and tokens and swaps them out.
#[derive(Debug, Default)]
pub struct Scrubber {
    /// Bound value to placeholder, longest first when substituting.
    bound: Vec<(String, String)>,
    names: HashMap<String, String>,
}

impl Scrubber {
    /// Registers `value` under `name` and returns its placeholder.
    fn bind_value(&mut self, name: &str, value: &str) -> String {
        if let Some((_, placeholder)) = self.bound.iter().find(|(known, _)| known == value) {
            return placeholder.clone();
        }
        let mut unique = name.to_owned();
        let mut counter = 2;
        while self.names.contains_key(&unique) {
            unique = format!("{name}.{counter}");
            counter += 1;
        }
        let placeholder = bind(&unique);
        self.names.insert(unique, value.to_owned());
        self.bound.push((value.to_owned(), placeholder.clone()));
        self.bound
            .sort_by_key(|(known, _)| std::cmp::Reverse(known.len()));
        placeholder
    }

    /// Replaces every known bound value in `text`.
    pub fn substitute(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (value, placeholder) in &self.bound {
            if out == *value {
                return placeholder.clone();
            }
            if value.len() >= MIN_EMBEDDED_LEN && out.contains(value.as_str()) {
                out = out.replace(value.as_str(), placeholder);
            }
        }
        out
    }

    fn substitute_json(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.substitute(text),
            Value::Array(items) => items.iter_mut().for_each(|item| self.substitute_json(item)),
            Value::Object(map) => map.values_mut().for_each(|item| self.substitute_json(item)),
            _ => {}
        }
    }

    fn substitute_body(&self, body: &mut Body) {
        match body {
            Body::Json(value) => self.substitute_json(value),
            Body::Text(text) => *text = self.substitute(text),
            _ => {}
        }
    }

    /// Scrubs a request in place.
    pub fn scrub_request(&mut self, request: &mut Request) {
        request.path = scrub_query(&self.substitute(&request.path));
        if let Body::Json(value) = &mut request.body {
            scrub_secrets(value);
        }
        if let Body::Text(text) = &mut request.body {
            let form = request
                .headers
                .get("content-type")
                .is_some_and(|value| value.contains("x-www-form-urlencoded"));
            if form {
                *text = scrub_pairs(text);
            }
        }
        self.substitute_body(&mut request.body);
        self.scrub_request_headers(&mut request.headers);
    }

    /// Scrubs the headers a client sends: on requests and WebSocket upgrades.
    pub fn scrub_request_headers(&mut self, headers: &mut BTreeMap<String, String>) {
        for (name, value) in headers.iter_mut() {
            if name == "cookie" {
                *value = self.scrub_cookie_header(value);
            } else if CREDENTIAL_HEADERS.contains(&name.as_str()) {
                let substituted = self.substitute(value);
                *value = if substituted == *value {
                    secret(&format!("header.{name}"))
                } else {
                    substituted
                };
            } else {
                *value = self.substitute(value);
            }
        }
    }

    fn scrub_cookie_header(&self, header: &str) -> String {
        header
            .split(';')
            .map(str::trim)
            .filter(|pair| !pair.is_empty())
            .map(|pair| match pair.split_once('=') {
                Some((name, value)) => {
                    let substituted = self.substitute(value);
                    if substituted == value && is_credential_cookie(name) {
                        format!("{name}={}", secret(&format!("cookie.{name}")))
                    } else {
                        format!("{name}={substituted}")
                    }
                }
                None => pair.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Scrubs a response in place, binding any tokens it hands out.
    pub fn scrub_response(&mut self, response: &mut Response) {
        self.substitute_body(&mut response.body);
        if let Body::Json(value) = &mut response.body {
            self.bind_tokens(value);
        }
        if let Some(cookies) = response.headers.get_mut("set-cookie") {
            let scrubbed: Vec<String> = cookies
                .iter()
                .map(|cookie| {
                    let (pair, attributes) = cookie.split_once(';').unwrap_or((cookie, ""));
                    match pair.split_once('=') {
                        Some((name, value))
                            if !value.is_empty() && whole_placeholder(value).is_none() =>
                        {
                            let name = name.trim().to_owned();
                            let placeholder = self.bind_value(&format!("cookie.{name}"), value);
                            if attributes.is_empty() {
                                format!("{name}={placeholder}")
                            } else {
                                format!("{name}={placeholder};{attributes}")
                            }
                        }
                        _ => cookie.clone(),
                    }
                })
                .collect();
            *cookies = scrubbed;
        }
        for (name, values) in &mut response.headers {
            if name != "set-cookie" {
                values
                    .iter_mut()
                    .for_each(|value| *value = self.substitute(value));
            }
        }
    }

    fn bind_tokens(&mut self, value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, item) in map.iter_mut() {
                    match item {
                        Value::String(text)
                            if is_token_key(key)
                                && !text.is_empty()
                                && whole_placeholder(text).is_none() =>
                        {
                            *text = self.bind_value(key, text);
                        }
                        Value::String(text) if text.starts_with("otpauth://") => {
                            *item = Value::String(redacted(key));
                        }
                        _ if is_response_secret_key(key)
                            && (item.is_string() || item.is_array()) =>
                        {
                            *item = Value::String(redacted(key));
                        }
                        _ => self.bind_tokens(item),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.bind_tokens(item)),
            _ => {}
        }
    }

    /// Scrubs a WebSocket message sent by the client.
    pub fn scrub_client_frame(&self, body: &mut Body) {
        if let Body::Json(value) = body {
            scrub_secrets(value);
        }
        self.substitute_body(body);
    }

    /// Scrubs a WebSocket message sent by the server.
    pub fn scrub_server_frame(&self, body: &mut Body) {
        self.substitute_body(body);
    }

    /// Scrubs a WebSocket upgrade path.
    pub fn scrub_path(&self, path: &str) -> String {
        scrub_query(&self.substitute(path))
    }
}

/// Replaces secret fields anywhere in a JSON request body.
fn scrub_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if is_secret_key(key)
                    && (matches!(item, Value::String(text) if !text.is_empty()) || item.is_number())
                {
                    if !matches!(item, Value::String(text) if whole_placeholder(text).is_some()) {
                        *item = Value::String(secret(key));
                    }
                } else {
                    scrub_secrets(item);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(scrub_secrets),
        _ => {}
    }
}

fn scrub_query(path: &str) -> String {
    match path.split_once('?') {
        Some((base, query)) => format!("{base}?{}", scrub_pairs(query)),
        None => path.to_owned(),
    }
}

fn scrub_pairs(pairs: &str) -> String {
    pairs
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, value))
                if is_secret_key(key)
                    && !value.is_empty()
                    && whole_placeholder(value).is_none() =>
            {
                format!("{key}={}", secret(key))
            }
            _ => pair.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// A placeholder the replay could not fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing(pub String);

/// The replay side: holds secrets and learned binds.
#[derive(Debug, Default, Clone)]
pub struct Env {
    values: HashMap<String, String>,
}

impl Env {
    /// Creates an environment holding the given secrets, by name.
    pub fn with_secrets(secrets: impl IntoIterator<Item = (String, String)>) -> Self {
        let values = secrets
            .into_iter()
            .map(|(name, value)| (format!("secret:{name}"), value))
            .collect();
        Self { values }
    }

    /// Looks a secret up in `FLINT_GOLDEN_SECRET_<NAME>` when it was not
    /// given on the command line.
    fn lookup(&self, kind: &str, name: &str) -> Option<String> {
        if let Some(value) = self.values.get(&format!("{kind}:{name}")) {
            return Some(value.clone());
        }
        if kind == "secret" {
            let variable: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect();
            return std::env::var(format!("FLINT_GOLDEN_SECRET_{variable}")).ok();
        }
        None
    }

    /// Fills every placeholder in `text`.
    pub fn render(&self, text: &str) -> Result<String, Missing> {
        let mut missing = None;
        let rendered = PLACEHOLDER.replace_all(text, |captures: &regex::Captures<'_>| {
            let kind = &captures[1];
            let name = &captures[2];
            self.lookup(kind, name).unwrap_or_else(|| {
                missing.get_or_insert_with(|| format!("{kind}:{name}"));
                String::new()
            })
        });
        match missing {
            Some(name) => Err(Missing(name)),
            None => Ok(rendered.into_owned()),
        }
    }

    /// Fills every placeholder in a JSON value.
    pub fn render_json(&self, value: &Value) -> Result<Value, Missing> {
        Ok(match value {
            Value::String(text) => Value::String(self.render(text)?),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.render_json(item))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| Ok((key.clone(), self.render_json(item)?)))
                    .collect::<Result<_, Missing>>()?,
            ),
            other => other.clone(),
        })
    }

    /// Fills every placeholder in a body.
    pub fn render_body(&self, body: &Body) -> Result<Body, Missing> {
        Ok(match body {
            Body::Json(value) => Body::Json(self.render_json(value)?),
            Body::Text(text) => Body::Text(self.render(text)?),
            other => other.clone(),
        })
    }

    /// Learns bound values from a live response, wherever the recording
    /// holds a bind placeholder.
    pub fn learn(&mut self, recorded: &Response, actual_body: &Body, actual_cookies: &[String]) {
        if let (Body::Json(recorded), Body::Json(actual)) = (&recorded.body, actual_body) {
            self.learn_json(recorded, actual);
        }
        for cookie in recorded.headers.get("set-cookie").into_iter().flatten() {
            let pair = cookie.split(';').next().unwrap_or_default();
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let Some(("bind", bind_name)) = whole_placeholder(value) else {
                continue;
            };
            let live = actual_cookies.iter().find_map(|live| {
                let pair = live.split(';').next()?;
                let (live_name, live_value) = pair.split_once('=')?;
                (live_name.trim() == name.trim()).then(|| live_value.to_owned())
            });
            if let Some(live) = live {
                self.values.insert(format!("bind:{bind_name}"), live);
            }
        }
    }

    fn learn_json(&mut self, recorded: &Value, actual: &Value) {
        match (recorded, actual) {
            (Value::String(placeholder), Value::String(live)) => {
                if let Some(("bind", name)) = whole_placeholder(placeholder) {
                    self.values.insert(format!("bind:{name}"), live.clone());
                }
            }
            (Value::Object(recorded), Value::Object(actual)) => {
                for (key, item) in recorded {
                    if let Some(live) = actual.get(key) {
                        self.learn_json(item, live);
                    }
                }
            }
            (Value::Array(recorded), Value::Array(actual)) => {
                for (item, live) in recorded.iter().zip(actual) {
                    self.learn_json(item, live);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(path: &str, body: Value) -> Request {
        Request {
            method: "POST".into(),
            path: path.into(),
            headers: BTreeMap::new(),
            body: Body::Json(body),
        }
    }

    #[test]
    fn secrets_in_requests_become_placeholders() {
        let mut scrubber = Scrubber::default();
        let mut req = request(
            "/api/auth/login?pin=1234&next=/",
            json!({"username": "demo", "password": "hunter2", "pin": "", "nested": {"api_key": "abc"}}),
        );
        req.headers
            .insert("authorization".into(), "Bearer raw".into());
        scrubber.scrub_request(&mut req);
        assert_eq!(req.path, "/api/auth/login?pin=${secret:pin}&next=/");
        assert_eq!(
            req.body,
            Body::Json(json!({
                "username": "demo",
                "password": "${secret:password}",
                "pin": "",
                "nested": {"api_key": "${secret:api_key}"}
            }))
        );
        assert_eq!(
            req.headers["authorization"],
            "${secret:header.authorization}"
        );
    }

    #[test]
    fn tokens_from_responses_are_bound_and_reused() {
        let mut scrubber = Scrubber::default();
        let mut response = Response {
            status: 200,
            headers: BTreeMap::from([(
                "set-cookie".to_owned(),
                vec!["session=abcdef0123456789; Path=/; HttpOnly".to_owned()],
            )]),
            body: Body::Json(json!({
                "token": "tok-0123456789",
                "backup_codes": ["AAAA1111", "BBBB2222"],
                "totp_uri": "otpauth://totp/x?secret=ABC",
            })),
        };
        scrubber.scrub_response(&mut response);
        assert_eq!(
            response.body,
            Body::Json(json!({
                "token": "${bind:token}",
                "backup_codes": "${redacted:backup_codes}",
                "totp_uri": "${redacted:totp_uri}",
            }))
        );
        assert_eq!(
            response.headers["set-cookie"],
            vec!["session=${bind:cookie.session}; Path=/; HttpOnly"]
        );

        let mut next = request("/api/x", json!({"echo": "tok-0123456789"}));
        next.headers
            .insert("authorization".into(), "Bearer tok-0123456789".into());
        next.headers.insert(
            "cookie".into(),
            "session=abcdef0123456789; theme=dark; sid=raw".into(),
        );
        scrubber.scrub_request(&mut next);
        assert_eq!(next.headers["authorization"], "Bearer ${bind:token}");
        assert_eq!(
            next.headers["cookie"],
            "session=${bind:cookie.session}; theme=dark; sid=${secret:cookie.sid}"
        );
        assert_eq!(next.body, Body::Json(json!({"echo": "${bind:token}"})));
    }

    #[test]
    fn replay_learns_binds_and_renders_requests() {
        let recorded = Response {
            status: 200,
            headers: BTreeMap::from([(
                "set-cookie".to_owned(),
                vec!["session=${bind:cookie.session}; Path=/".to_owned()],
            )]),
            body: Body::Json(json!({"data": {"token": "${bind:token}"}})),
        };
        let mut env = Env::with_secrets([("password".to_owned(), "pw".to_owned())]);
        env.learn(
            &recorded,
            &Body::Json(json!({"data": {"token": "live"}})),
            &["session=cookie-live; Path=/".to_owned()],
        );
        assert_eq!(
            env.render("Bearer ${bind:token}; ${bind:cookie.session} ${secret:password}"),
            Ok("Bearer live; cookie-live pw".to_owned())
        );
        assert_eq!(
            env.render("${secret:nope}"),
            Err(Missing("secret:nope".to_owned()))
        );
    }
}
