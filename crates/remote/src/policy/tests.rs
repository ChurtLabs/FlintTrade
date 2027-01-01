use super::*;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::HeaderValue;

/// A token shaped like the engine's session JWT, with `claims` and a
/// signature nobody checks here.
fn token(claims: &str) -> String {
    format!(
        "{}.{}.c2lnbmF0dXJl",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(claims)
    )
}

fn practice() -> String {
    token(r#"{"sub":"op","mode":"practice","jti":"1"}"#)
}

fn live() -> String {
    token(r#"{"sub":"op","mode":"live","live_mode_unlocked":true,"jti":"2"}"#)
}

struct Req {
    method: Method,
    path: String,
    query: Option<String>,
    headers: HeaderMap,
    body: Vec<u8>,
    upgrade: bool,
}

fn req(method: &str, path: &str) -> Req {
    Req {
        method: method.parse().expect("method"),
        path: path.to_owned(),
        query: None,
        headers: HeaderMap::new(),
        body: Vec::new(),
        upgrade: false,
    }
}

impl Req {
    fn bearer(mut self, token: &str) -> Self {
        self.headers.append(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
        );
        self
    }
    fn header(mut self, name: &'static str, value: &str) -> Self {
        self.headers
            .append(name, HeaderValue::from_str(value).expect("header"));
        self
    }
    fn body(mut self, body: &str) -> Self {
        self.body = body.as_bytes().to_vec();
        self
    }
    fn query(mut self, query: &str) -> Self {
        self.query = Some(query.to_owned());
        self
    }
    fn upgrade(mut self) -> Self {
        self.upgrade = true;
        self
    }
    fn judge(&self) -> Result<(), Refusal> {
        judge(&Asked {
            method: &self.method,
            path: &self.path,
            query: self.query.as_deref(),
            headers: &self.headers,
            body: &self.body,
            upgrade: self.upgrade,
        })
    }
}

const ORDER: &str = r#"{"symbol":"NIFTY25DEC24000CE","exchange":"NFO","action":"BUY","quantity":75,"pricetype":"LIMIT","price":"101.5","product":"MIS"}"#;

#[test]
fn paths_are_read_the_way_the_engine_routes_them() {
    assert_eq!(
        canonical_path("/api/v1/orders/place"),
        Ok("/api/v1/orders/place".into())
    );
    assert_eq!(
        canonical_path("/ft-api/api/v1/orders/place/"),
        Ok("/api/v1/orders/place".into())
    );
    assert_eq!(canonical_path("/ft-api"), Ok("/".into()));
    assert_eq!(canonical_path("/"), Ok("/".into()));
    assert_eq!(
        canonical_path("/api/v1/chart/NSE:M%26M"),
        Ok("/api/v1/chart/NSE:M&M".into())
    );
    for bad in [
        "api/v1/orders/place",
        "/api/v1/orders%2Fplace",
        "/api/v1/orders%2fplace",
        "/api/v1/x/%2E%2E/safety/kill-switch",
        "/api/v1/../v1/config/llm",
        "/api/v1/./orders/place",
        "/api//v1/orders/place",
        "/api/v1/orders/place%00",
        "/api/v1/orders%5Cplace",
        "/api/v1/orders/pl%ZZace",
        "/api/v1/orders/place%",
        "/api/v1/%25",
        "/api/v1/%ff",
        "/api/v1/a\\b",
    ] {
        assert_eq!(canonical_path(bad), Err(PATH), "{bad}");
    }
}

#[test]
fn reads_work_with_a_session() {
    for path in [
        "/api/v1/sandbox/positions",
        "/v1/sandbox/orders",
        "/api/v1/native/accounts",
        "/api/v1/prices/stream",
        "/api/v1/safety/config",
    ] {
        assert_eq!(
            req("GET", path).bearer(&practice()).judge(),
            Ok(()),
            "{path}"
        );
        assert_eq!(req("HEAD", path).bearer(&live()).judge(), Ok(()), "{path}");
    }
}

#[test]
fn pairing_alone_opens_nothing() {
    for (method, path) in [
        ("GET", "/api/v1/sandbox/positions"),
        ("GET", "/healthz"),
        ("GET", "/readyz"),
        ("GET", "/settings"),
        ("GET", "/v1/changelog"),
        ("GET", "/api/v1/instrument-lots"),
        ("POST", "/api/v1/orders/place"),
        ("POST", "/api/v1/safety/kill-switch"),
        ("POST", "/v1/webhook/tradingview"),
        ("POST", "/v1/errors"),
    ] {
        assert_eq!(req(method, path).judge(), Err(SIGN_IN), "{method} {path}");
    }
    // Only sign-in, its state, the ping and the web client's own files.
    assert_eq!(req("POST", "/v1/auth/login").body("{}").judge(), Ok(()));
    assert_eq!(req("GET", "/v1/auth/status").judge(), Ok(()));
    assert_eq!(req("HEAD", "/api/v1/ping").judge(), Ok(()));
    assert_eq!(req("GET", "/").judge(), Ok(()));
    assert_eq!(req("GET", "/assets/index-abc.js").judge(), Ok(()));
    assert_eq!(req("GET", "/favicon.ico").judge(), Ok(()));
    assert_eq!(req("GET", "/index.html").judge(), Ok(()));
    assert_eq!(req("GET", "/API/v1/orders").judge(), Err(SIGN_IN));
}

#[test]
fn api_keys_and_conflicting_sessions_are_refused() {
    assert_eq!(
        req("GET", "/api/v1/sandbox/positions")
            .header("x-api-key", "k")
            .judge(),
        Err(API_KEY)
    );
    assert_eq!(
        req("GET", "/api/v1/sandbox/positions")
            .bearer(&practice())
            .header("x-flinttrade-token", &live())
            .judge(),
        Err(SESSION_CONFLICT)
    );
    // The same token in two carriers is one session.
    assert_eq!(
        req("GET", "/api/v1/sandbox/positions")
            .bearer(&practice())
            .header(
                "cookie",
                &format!("theme=dark; flinttrade_session={}", practice())
            )
            .judge(),
        Ok(())
    );
}

#[test]
fn live_orders_are_refused_whatever_the_request_says() {
    for path in [
        "/api/v1/orders/place",
        "/api/v1/orders/modify",
        "/api/v1/orders/cancel",
        "/api/v1/orders/cancel-all",
        "/ft-api/api/v1/orders/place",
    ] {
        // A Live session.
        assert_eq!(
            req("POST", path).bearer(&live()).body(ORDER).judge(),
            Err(LIVE),
            "{path}"
        );
        // A Live session claiming Practice in the header, the body or the query.
        assert_eq!(
            req("POST", path)
                .bearer(&live())
                .header("x-flinttrade-mode", "practice")
                .body(r#"{"mode":"practice"}"#)
                .query("mode=practice")
                .judge(),
            Err(LIVE),
            "{path}"
        );
        // A Practice session asking for Live anywhere.
        assert_eq!(
            req("POST", path)
                .bearer(&practice())
                .header("x-flinttrade-mode", "live")
                .judge(),
            Err(LIVE)
        );
        assert_eq!(
            req("POST", path)
                .bearer(&practice())
                .body(r#"{"mode":"live"}"#)
                .judge(),
            Err(LIVE)
        );
        assert_eq!(
            req("POST", path)
                .bearer(&practice())
                .query("x=1&MODE=live")
                .judge(),
            Err(LIVE)
        );
        // A Practice claim with the Live unlock is not Practice.
        let mixed = token(r#"{"mode":"practice","live_mode_unlocked":true}"#);
        assert_eq!(
            req("POST", path).bearer(&mixed).body(ORDER).judge(),
            Err(LIVE)
        );
        // An unreadable mode sends nothing.
        for claims in [
            r#"{"mode":"PRACTICE"}"#,
            r#"{"mode":1}"#,
            r#"{"sub":"op"}"#,
            "[]",
        ] {
            assert_eq!(
                req("POST", path).bearer(&token(claims)).judge(),
                Err(LIVE),
                "{claims}"
            );
        }
        assert_eq!(req("POST", path).bearer("not-a-token").judge(), Err(LIVE));
        assert_eq!(
            req("POST", path)
                .bearer(&practice())
                .body("symbol=X")
                .judge(),
            Err(LIVE)
        );
    }
}

#[test]
fn every_live_route_is_refused() {
    for (method, path) in [
        ("POST", "/api/v1/orders/upstox/place"),
        ("POST", "/api/v1/orders/upstox/modify"),
        ("POST", "/api/v1/orders/upstox/cancel"),
        ("POST", "/api/v1/orders/bracket"),
        ("DELETE", "/api/v1/orders/bracket/b1"),
        ("POST", "/api/v1/orders/options-strategy"),
        ("POST", "/api/v1/orders/basket"),
        ("POST", "/api/v1/orders/split"),
        ("POST", "/api/v1/orders/gtt-place"),
        ("POST", "/api/v1/orders/multi"),
        ("PUT", "/api/v1/orders/super/1"),
        ("POST", "/api/v1/positions/exit-all"),
        ("POST", "/v1/auth/live"),
        ("DELETE", "/api/v1/safety/kill-switch"),
        ("POST", "/api/v1/safety/config"),
        ("DELETE", "/api/v1/safety/l4"),
        ("POST", "/api/v1/strategies/s1/start"),
        ("POST", "/api/v1/ditto/mirror/start"),
        ("POST", "/api/v1/ditto/kill-all"),
        ("POST", "/api/v1/reconciliation/outcomes/a1/resolve"),
        ("POST", "/api/v1/native/accounts"),
        ("POST", "/v1/auth/pin/set"),
        ("PUT", "/api/v1/orders/place"),
        ("POST", "/API/V1/ORDERS/PLACE"),
    ] {
        // Even with a Practice session: these routes are Live, or can be.
        assert_eq!(
            req(method, path).bearer(&practice()).body(ORDER).judge(),
            Err(LIVE),
            "{method} {path}"
        );
    }
}

#[test]
fn practice_writes_work() {
    for path in [
        "/api/v1/orders/place",
        "/api/v1/orders/modify",
        "/api/v1/orders/cancel",
        "/api/v1/orders/cancel-all",
    ] {
        assert_eq!(
            req("POST", path).bearer(&practice()).body(ORDER).judge(),
            Ok(()),
            "{path}"
        );
        assert_eq!(
            req("POST", path)
                .header("x-flinttrade-token", &practice())
                .header("x-flinttrade-mode", " Practice ")
                .body(r#"{"mode":"practice"}"#)
                .judge(),
            Ok(()),
            "{path}"
        );
    }
    assert_eq!(
        req("POST", "/v1/sandbox/orders/cancel-all")
            .bearer(&practice())
            .judge(),
        Ok(())
    );
    assert_eq!(
        req("PATCH", "/v1/sandbox/order/o1")
            .bearer(&practice())
            .body(r#"{"price":"10"}"#)
            .judge(),
        Ok(())
    );
    assert_eq!(
        req("DELETE", "/v1/sandbox/order/o1")
            .bearer(&live())
            .judge(),
        Err(LIVE)
    );
    assert_eq!(
        req("POST", "/v1/auth/pin")
            .bearer(&practice())
            .body(r#"{"pin":"x"}"#)
            .judge(),
        Ok(())
    );
    assert_eq!(
        req("POST", "/v1/auth/pin")
            .bearer(&live())
            .body(r#"{"pin":"x"}"#)
            .judge(),
        Err(LIVE)
    );
}

#[test]
fn the_kill_switch_stops_everything_from_remote_but_never_resets() {
    for session in [practice(), live()] {
        assert_eq!(
            req("POST", "/api/v1/safety/kill-switch")
                .bearer(&session)
                .body(r#"{"reason":"phone"}"#)
                .judge(),
            Ok(())
        );
        assert_eq!(
            req("DELETE", "/api/v1/safety/kill-switch")
                .bearer(&session)
                .judge(),
            Err(LIVE)
        );
    }
}

#[test]
fn the_mode_switch_goes_only_to_practice() {
    assert_eq!(
        req("POST", "/v1/auth/live")
            .bearer(&practice())
            .body(r#"{"pin":"1"}"#)
            .judge(),
        Err(LIVE)
    );
    assert_eq!(
        req("POST", "/v1/auth/mode")
            .bearer(&live())
            .body(r#"{"mode":"practice"}"#)
            .judge(),
        Ok(())
    );
    for body in [r#"{"mode":"live"}"#, r#"{"mode":"Practice "}"#, "", "[]"] {
        assert_eq!(
            req("POST", "/v1/auth/mode")
                .bearer(&practice())
                .body(body)
                .judge(),
            Err(LIVE),
            "{body}"
        );
    }
    assert_eq!(
        req("POST", "/v1/auth/logout").bearer(&live()).judge(),
        Ok(())
    );
}

#[test]
fn local_only_families_are_refused_for_every_method() {
    for path in [
        "/v1/config/llm",
        "/v1/config/telegram",
        "/api/v1/backtest/runs",
        "/api/v1/backtest/adoptions",
        "/v1/model-runs/x",
        "/api/v1/protection/grants",
        "/api/v1/execution-sessions",
        "/api/v1/practice/exit-feed",
        "/v1/ai/local-runtime/status",
        "/v1/ai/models/connect",
        "/v1/ai/memory",
        "/v1/ai/documents/search",
        "/v1/services/connections",
        "/v1/backups/restore",
        "/v1/reports/send",
        "/v1/updates/install",
        "/v1/erase/start",
        "/v1/address/look",
        "/v1/charges/rate",
        "/v1/knowledge/x",
        "/api/v1/decision-model/studio",
        "/v1/learning/permissions/preview",
        "/admin/ip-whitelist",
        "/v1/admin/x",
        "/api/v1/security/events",
        "/api/v1/native/oauth/callback",
        "/api/v1/native/postbacks/upstox",
        "/v1/auth/setup/vault",
        "/v1/auth/setup",
        "/api/v1/native/accounts/upstox/main/host-feed-session",
        "/api/v1/remote/devices",
        "/V1/Config/LLM",
        "/ft-api/v1/config/llm",
    ] {
        for method in ["GET", "POST", "DELETE"] {
            assert_eq!(
                req(method, path).bearer(&practice()).judge(),
                Err(LOCAL_ONLY),
                "{method} {path}"
            );
        }
    }
}

#[test]
fn other_writes_methods_and_upgrades_are_refused() {
    for (method, path) in [
        ("POST", "/v1/scan-alerts"),
        ("POST", "/v1/auth/totp/enable"),
        ("POST", "/v1/auth/reset-password"),
        ("POST", "/v1/webhook/tradingview"),
        ("POST", "/api/v1/cron/jobs/x/resume"),
        ("PUT", "/api/v1/chart"),
    ] {
        assert_eq!(
            req(method, path).bearer(&practice()).judge(),
            Err(WRITE),
            "{method} {path}"
        );
    }
    for method in ["OPTIONS", "TRACE", "CONNECT", "PROPFIND"] {
        assert_eq!(
            req(method, "/api/v1/sandbox/orders")
                .bearer(&practice())
                .judge(),
            Err(METHOD)
        );
    }
    assert_eq!(
        req("GET", "/ws").bearer(&practice()).upgrade().judge(),
        Err(UPGRADE)
    );
}
