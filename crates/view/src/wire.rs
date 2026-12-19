//! The gateway's message types between the engine and a client.
//!
//! The desk calls the engine directly; the web client and the phone app
//! reach it through the gateway with these messages as JSON. Both sides
//! share this module, so a change to a message is a change for both. Prices
//! travel as decimal text, never floats; times are Unix milliseconds, shown
//! in IST by [`crate::en_in`].

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Mode, OrderType, Product, Side};
use flinttrade_core::orders::status::OrderStatus;
use serde::{Deserialize, Serialize};

/// The message format's version. A client checks it in [`ServerMessage::Hello`].
pub const VERSION: u32 = 1;

/// From a client to the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientMessage {
    /// Start sending prices for these symbols.
    Subscribe {
        /// Symbols as the exchange writes them.
        symbols: Vec<String>,
    },
    /// Stop sending prices for these symbols.
    Unsubscribe {
        /// Symbols as the exchange writes them.
        symbols: Vec<String>,
    },
    /// Place an order. The engine runs it through the safety checks for the
    /// current mode; Live orders stay locked until the order path passes.
    Place {
        /// The client's own id, echoed back on every update.
        client_id: String,
        /// The symbol as the exchange writes it.
        symbol: String,
        /// Buy or sell.
        side: Side,
        /// Lots on the order.
        lots: u32,
        /// How the order is priced.
        order_type: OrderType,
        /// The limit price, for LIMIT and SL.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        price: Option<Decimal>,
        /// The trigger price, for SL and SL-M.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger_price: Option<Decimal>,
        /// The product.
        product: Product,
    },
    /// Cancel a working order.
    Cancel {
        /// The engine's order id.
        order_id: String,
    },
}

/// From the engine to a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerMessage {
    /// The first message on a connection.
    Hello {
        /// [`VERSION`] of the engine.
        version: u32,
        /// The current mode.
        mode: Mode,
        /// Whether Live orders are open.
        live_open: bool,
    },
    /// The mode or the Live lock changed.
    Mode {
        /// The current mode.
        mode: Mode,
        /// Whether Live orders are open.
        live_open: bool,
    },
    /// A price update.
    Tick {
        /// The symbol as the exchange writes it.
        symbol: String,
        /// The last traded price.
        ltp: Decimal,
        /// The previous close, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        close: Option<Decimal>,
        /// Volume traded today, in units.
        volume: u64,
        /// Exchange time, Unix milliseconds.
        at: i64,
    },
    /// An order changed.
    Order {
        /// The engine's order id.
        order_id: String,
        /// The client's id from [`ClientMessage::Place`], when it placed it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        /// Where it stands.
        status: OrderStatus,
        /// Lots filled so far.
        filled_lots: u32,
        /// The average fill price, once anything filled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        average_price: Option<Decimal>,
        /// Whether it filled in the simulator rather than at a broker.
        simulated: bool,
    },
    /// A request was refused. `code` is stable; the client words it.
    Refused {
        /// The client's id, when the refusal is for an order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        /// The stable refusal code.
        code: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn messages_keep_their_json_shape() {
        let place = ClientMessage::Place {
            client_id: "c1".to_owned(),
            symbol: "NIFTY26DEC24000CE".to_owned(),
            side: Side::Buy,
            lots: 2,
            order_type: OrderType::Limit,
            price: Some(Decimal::from_str("123.45").expect("decimal")),
            trigger_price: None,
            product: Product::Nrml,
        };
        let text = serde_json::to_string(&place).expect("json");
        assert_eq!(
            text,
            r#"{"type":"place","client_id":"c1","symbol":"NIFTY26DEC24000CE","side":"BUY","lots":2,"order_type":"LIMIT","price":"123.45","product":"NRML"}"#
        );
        assert_eq!(
            serde_json::from_str::<ClientMessage>(&text).expect("parse"),
            place
        );

        let hello = ServerMessage::Hello {
            version: VERSION,
            mode: Mode::Practice,
            live_open: false,
        };
        assert_eq!(
            serde_json::to_string(&hello).expect("json"),
            r#"{"type":"hello","version":1,"mode":"practice","live_open":false}"#
        );
        // The old example mode's code is refused, not read as a mode.
        assert!(
            serde_json::from_str::<ServerMessage>(
                r#"{"type":"hello","version":1,"mode":"explore","live_open":false}"#
            )
            .is_err()
        );

        let order = ServerMessage::Order {
            order_id: "o1".to_owned(),
            client_id: None,
            status: OrderStatus::Complete,
            filled_lots: 2,
            average_price: Some(Decimal::from_str("123.40").expect("decimal")),
            simulated: true,
        };
        let text = serde_json::to_string(&order).expect("json");
        assert_eq!(
            serde_json::from_str::<ServerMessage>(&text).expect("parse"),
            order
        );
    }

    #[test]
    fn unknown_fields_and_codes_are_refused() {
        assert!(
            serde_json::from_str::<ClientMessage>(r#"{"type":"cancel","order_id":"o1","extra":1}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<ServerMessage>(
                r#"{"type":"mode","mode":"paper","live_open":false}"#
            )
            .is_err()
        );
    }
}
