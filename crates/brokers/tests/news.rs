//! Word from a broker that an order changed, against stand-ins on loopback.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::kotakneo::KotakNeoAccount;
use flinttrade_brokers::news::{Bell, OrderNews};
use flinttrade_brokers::upstox::{self, UpstoxAccount};
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_brokers::{AccessToken, BrokerSession, ReadError};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use support::{run, stand_in};
use time::macros::datetime;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

fn session(token: &str) -> BrokerSession {
    BrokerSession {
        user_id: "AB1234".to_owned(),
        token: AccessToken::new(token.to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 03:30 +5:30),
    }
}

/// A bell, and how often it rang.
fn bell() -> (Bell, Arc<AtomicU32>) {
    let rang = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&rang);
    let bell = Bell::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    (bell, rang)
}

async fn heard(rang: &AtomicU32, times: u32) {
    let wait = async {
        while rang.load(Ordering::SeqCst) < times {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = timeout(Duration::from_secs(10), wait).await;
    assert!(waited.is_ok(), "rang {} times", rang.load(Ordering::SeqCst));
}

async fn port() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let at = format!("ws://{}", listener.local_addr().expect("address"));
    (listener, at)
}

/// The next connection, and what it asked for: the path, and the token when
/// that is in a header.
async fn connected(listener: &TcpListener) -> (WebSocketStream<TcpStream>, String) {
    let coming = timeout(Duration::from_secs(10), listener.accept()).await;
    let (stream, _) = coming.expect("a connection").expect("accept");
    let mut asked = String::new();
    let look = |request: &Request, answer: Response| -> Result<Response, ErrorResponse> {
        asked = request.uri().to_string();
        if let Some(token) = request.headers().get("authorization") {
            asked = format!("{asked} {}", token.to_str().expect("text"));
        }
        Ok(answer)
    };
    let socket = tokio_tungstenite::accept_hdr_async(stream, look)
        .await
        .expect("handshake");
    (socket, asked)
}

async fn say(socket: &mut WebSocketStream<TcpStream>, text: &str) {
    socket.send(Message::text(text)).await.expect("said");
}

/// Waits until the other side has hung up.
async fn hung_up(mut socket: WebSocketStream<TcpStream>) {
    let wait = async { while let Some(Ok(_)) = socket.next().await {} };
    timeout(Duration::from_secs(10), wait)
        .await
        .expect("hung up");
}

fn upstox_at(base: &str) -> UpstoxAccount {
    let mut configuration = upstox::live_configuration(Duration::from_secs(5)).expect("client");
    configuration.base_path = base.to_owned();
    UpstoxAccount::new(configuration)
}

#[test]
fn upstox_rings_when_connected_and_with_every_order_and_hangs_up_when_dropped() {
    run(async {
        let (listener, at) = port().await;
        let page = json!({"status": "success", "data": {"authorized_redirect_uri": at}});
        let upstox = stand_in(&[(200, &page.to_string())]);
        let (bell, rang) = bell();
        let base = upstox.base.clone();
        let listening = tokio::spawn(async move {
            let account = upstox_at(&base);
            account.listen(&session("tok-one"), bell).await
        });
        let (mut socket, _) = connected(&listener).await;
        heard(&rang, 1).await;
        say(
            &mut socket,
            r#"{"update_type":"order","status":"complete"}"#,
        )
        .await;
        heard(&rang, 2).await;
        say(&mut socket, r#"{"update_type":"gtt_order"}"#).await;
        heard(&rang, 3).await;

        let asked = &upstox.sent()[0];
        assert!(
            asked.contains(
                "/v2/feed/portfolio-stream-feed/authorize?update_types=order%2Cgtt_order"
            ),
            "{asked}"
        );
        assert!(asked.contains("Bearer tok-one"), "{asked}");

        listening.abort();
        hung_up(socket).await;
    });
}

#[test]
fn upstox_says_when_the_connection_is_lost_and_when_it_refuses_the_session() {
    run(async {
        let (listener, at) = port().await;
        let page = json!({"status": "success", "data": {"authorized_redirect_uri": at}});
        let upstox = stand_in(&[(200, &page.to_string()), (401, "{}"), (503, "{}")]);
        let account = upstox_at(&upstox.base);
        let session = session("tok-one");
        let (bell, _) = bell();
        let lost = async {
            let (socket, _) = connected(&listener).await;
            drop(socket);
        };
        let (answer, ()) = tokio::join!(account.listen(&session, bell.clone()), lost);
        assert_eq!(answer, Err(ReadError::NoAnswer));
        let refused = account.listen(&session, bell.clone()).await;
        assert_eq!(refused, Err(ReadError::SignInNeeded));
        let away = account.listen(&session, bell).await;
        assert_eq!(away, Err(ReadError::NoAnswer));
    });
}

#[test]
fn zerodha_rings_with_an_order_and_not_with_anything_else() {
    run(async {
        let (listener, at) = port().await;
        let (bell, rang) = bell();
        let listening = tokio::spawn(async move {
            let account = ZerodhaAccount::new(&at.replacen("ws", "http", 1));
            account.listen(&session("key:tok-one"), bell).await
        });
        let (mut socket, asked) = connected(&listener).await;
        assert_eq!(asked, "/?api_key=key&access_token=tok-one");
        heard(&rang, 1).await;
        socket
            .send(Message::binary(vec![0_u8]))
            .await
            .expect("heartbeat");
        say(&mut socket, r#"{"type":"message","data":"hello"}"#).await;
        // One the SDK cannot read is still about an order.
        say(&mut socket, r#"{"type":"order","data":{"order_id":7}}"#).await;
        heard(&rang, 2).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(rang.load(Ordering::SeqCst), 2);

        listening.abort();
        hung_up(socket).await;
    });
}

/// Listens at `account` with `token`: the hello must be `hello`, and only
/// `order` of the two messages rings. Then the connection is dropped by the
/// broker.
async fn rings_with_orders(
    listener: TcpListener,
    account: impl OrderNews + 'static,
    token: &str,
    hello: &str,
    (order, other): (&str, &str),
) -> String {
    let (bell, rang) = bell();
    let session = session(token);
    let listening = tokio::spawn(async move { account.listen(&session, bell).await });
    let (mut socket, asked) = connected(&listener).await;
    let said = socket.next().await.expect("a hello").expect("a hello");
    let said = said.into_text().expect("text");
    match serde_json::from_str::<Value>(hello) {
        Ok(hello) => assert_eq!(serde_json::from_str::<Value>(&said).expect("JSON"), hello),
        Err(_) => assert_eq!(said.as_str(), hello),
    }
    heard(&rang, 1).await;
    say(&mut socket, other).await;
    say(&mut socket, order).await;
    heard(&rang, 2).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(rang.load(Ordering::SeqCst), 2);
    drop(socket);
    let answer = timeout(Duration::from_secs(10), listening).await;
    assert_eq!(
        answer.expect("ended").expect("ran"),
        Err(ReadError::NoAnswer)
    );
    asked
}

#[test]
fn dhan_is_told_whose_orders_and_rings_with_each() {
    run(async {
        let (listener, at) = port().await;
        let account = DhanAccount::new(&at.replacen("ws", "http", 1)).expect("client");
        let hello = json!({
            "LoginReq": {"MsgCode": 42, "ClientId": "AB1234", "Token": "tok-one"},
            "UserType": "SELF",
        });
        let order = r#"{"Data":{"OrderNo":"1","Status":"TRADED"},"Type":"order_alert"}"#;
        rings_with_orders(
            listener,
            account,
            "tok-one",
            &hello.to_string(),
            (order, r#"{"Type":"heartbeat"}"#),
        )
        .await;
    });
}

#[test]
fn indmoney_rings_with_an_order_written_as_a_text_within_the_text() {
    run(async {
        let (listener, at) = port().await;
        let base = at.replacen("ws", "http", 1);
        let account = IndMoneyAccount::new(&base, &base).expect("client");
        let hello = json!({"action": "subscribe", "mode": "order_update"});
        let order = json!({"mode": "order_update", "data": {"order_status": "S"}});
        let order = Value::String(order.to_string()).to_string();
        let asked = rings_with_orders(
            listener,
            account,
            "tok-one",
            &hello.to_string(),
            (&order, r#"{"mode":"heartbeat"}"#),
        )
        .await;
        assert_eq!(asked, "/api/v1/ws/trades tok-one");
    });
}

#[test]
fn kotak_neo_rings_with_orders_and_not_with_positions() {
    run(async {
        let (listener, at) = port().await;
        let base = at.replacen("ws", "http", 1);
        let account = KotakNeoAccount::new(&base).expect("client");
        let asked = rings_with_orders(
            listener,
            account,
            &format!("{base} my-sid my-key my-token"),
            "{type:cn,Authorization:my-token,Sid:my-sid,src:WEB}",
            (
                r#"{"type":"order","data":{"nOrdNo":"1","ordSt":"complete"}}"#,
                r#"{"type":"position","data":{}}"#,
            ),
        )
        .await;
        assert_eq!(asked, "/realtime");
    });
}

#[test]
fn a_refused_session_is_told_from_a_broker_that_is_away() {
    run(async {
        let refusing = stand_in(&[(401, ""), (502, "")]);
        let account = DhanAccount::new(&refusing.base).expect("client");
        let (session, (bell, rang)) = (session("tok-one"), bell());
        let refused = account.listen(&session, bell.clone()).await;
        assert_eq!(refused, Err(ReadError::SignInNeeded));
        let away = account.listen(&session, bell).await;
        assert_eq!(away, Err(ReadError::NoAnswer));
        assert_eq!(rang.load(Ordering::SeqCst), 0);
    });
}
