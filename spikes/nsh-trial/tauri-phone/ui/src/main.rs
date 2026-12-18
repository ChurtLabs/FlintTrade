//! The phone's positions screen in Dioxus 0.7, for the NSH trial. It reads
//! the engine gateway's stream in the web view and shows each open position
//! with its LTP and P&L. Prices and P&L arrive as exact decimal strings and
//! are parsed into `Decimal` for en-IN text; nothing here is a float, and
//! nothing here can place an order.

use dioxus::prelude::*;
use flinttrade_view::en_in;
use rust_decimal::Decimal;
use serde::Deserialize;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{MessageEvent, WebSocket};

/// The gateway's address. On the Android emulator the computer is 10.0.2.2;
/// a real phone would use the engine's address on the home network.
fn gateway() -> &'static str {
    let android = web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .is_some_and(|agent| agent.contains("Android"));
    if android {
        "ws://10.0.2.2:7311/positions"
    } else {
        "ws://127.0.0.1:7311/positions"
    }
}

const CSS: &str = r"
body { margin: 0; background: #060809; color: #f2f5f7; font: 15px system-ui, sans-serif; }
main { padding: 48px 16px 16px; display: grid; gap: 12px; }
header { display: flex; align-items: center; }
h1 { flex: 1; margin: 0; font-size: 22px; }
.muted { color: #989ea0; font-size: 12px; }
.panel { background: #111416; border-radius: 12px; padding: 0 12px; }
.row { padding: 10px 0; border-bottom: 1px solid #383838; display: grid; gap: 2px; }
.line { display: flex; } .line > :first-child { flex: 1; }
.up { color: #a6da74; } .down { color: #fe5659; } .flat { color: #989ea0; }
.pnl { font-weight: 600; font-variant-numeric: tabular-nums; }
.total { display: flex; padding: 12px 0; font-weight: 700; } .total > :first-child { flex: 1; }
";

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct Position {
    symbol: String,
    qty: i64,
    avg: Decimal,
    ltp: Decimal,
    pnl: Decimal,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct Book {
    positions: Vec<Position>,
    total: Decimal,
}

/// `+₹1,234.50` and its colour class, as the desk writes P&L.
fn rupees(value: Decimal) -> (String, &'static str) {
    let text = en_in::number(value.abs(), 2);
    if value.is_zero() {
        (format!("₹{text}"), "flat")
    } else if value.is_sign_negative() {
        (format!("-₹{text}"), "down")
    } else {
        (format!("+₹{text}"), "up")
    }
}

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let mut book = use_signal(Book::default);
    let mut status = use_signal(|| "Connecting…".to_owned());
    use_hook(move || {
        let Ok(socket) = WebSocket::new(gateway()) else {
            status.set("Cannot reach the engine".into());
            return;
        };
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            let Some(text) = e.data().as_string() else {
                return;
            };
            if let Ok(next) = serde_json::from_str::<Book>(&text) {
                book.set(next);
            }
        });
        socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        on_message.forget();
        let on_open = Closure::<dyn FnMut()>::new(move || status.set("Live".into()));
        socket.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        on_open.forget();
        let on_close = Closure::<dyn FnMut()>::new(move || status.set("Disconnected".into()));
        socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        on_close.forget();
    });
    let (total, total_class) = rupees(book.read().total);
    rsx! {
        style { {CSS} }
        main {
            header { h1 { "Positions" } span { class: "muted", "{status}" } }
            section { class: "panel",
                for p in book.read().positions.iter() {
                    div { class: "row", key: "{p.symbol}",
                        div { class: "line",
                            span { "{p.symbol}" }
                            span { class: "pnl {rupees(p.pnl).1}", "{rupees(p.pnl).0}" }
                        }
                        div { class: "line muted",
                            span { "Qty {en_in::quantity(p.qty)} · Avg {en_in::number(p.avg, 2)}" }
                            span { "LTP {en_in::number(p.ltp, 2)}" }
                        }
                    }
                }
                div { class: "total", span { "Total" } span { class: "{total_class}", "{total}" } }
            }
            p { class: "muted", "Read only. This screen cannot place orders." }
        }
    }
}
