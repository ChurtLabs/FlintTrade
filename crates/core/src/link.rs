//! Link-bus shapes: colour channels, contexts and intents.
//!
//! Panels follow each other's instrument over one of four colour channels.
//! What a channel carries is a context shaped like FINOS FDC3 2.2's
//! `fdc3.instrument`, with FlintTrade's exchange code as an extension field,
//! since a ticker or a market identifier alone cannot name an Indian segment.
//! Panels also raise intents, such as opening a chart for an instrument.
//!
//! These are the shapes only. Nothing here dispatches a context or talks to
//! another FDC3 agent.

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::chart::drawing::Rgb;
use crate::codes::{Exchange, Side};
use crate::contract::{ContractError, Fault, fault_error, price};

contract_codes! {
    /// A colour channel panels link over. Ids follow FDC3's user channels.
    Channel, UnknownChannel {
        /// Red, the default.
        Red => "fdc3.channel.red",
        /// Green.
        Green => "fdc3.channel.green",
        /// Blue.
        Blue => "fdc3.channel.blue",
        /// Yellow.
        Yellow => "fdc3.channel.yellow",
    }
}

impl Channel {
    /// The channel a panel joins when its settings name none.
    pub const DEFAULT: Self = Self::Red;

    /// The channel's colour.
    #[must_use]
    pub const fn rgb(self) -> Rgb {
        match self {
            Self::Red => Rgb::new(0xef, 0x44, 0x44),
            Self::Green => Rgb::new(0x22, 0xc5, 0x5e),
            Self::Blue => Rgb::new(0x3b, 0x82, 0xf6),
            Self::Yellow => Rgb::new(0xea, 0xb3, 0x08),
        }
    }
}

/// The panel setting that joins no channel.
pub const NO_CHANNEL: &str = "none";

/// The channel a panel joins from its `channel` setting: the default when
/// the setting is absent, none for [`NO_CHANNEL`].
///
/// # Errors
///
/// [`Fault::UnknownChannel`] for any other value, so a typo never links a
/// panel to the wrong channel.
pub fn membership(setting: Option<&str>) -> Result<Option<Channel>, Fault> {
    match setting {
        None => Ok(Some(Channel::DEFAULT)),
        Some(NO_CHANNEL) => Ok(None),
        Some(code) => Channel::from_code(code)
            .map(Some)
            .ok_or(Fault::UnknownChannel),
    }
}

contract_codes! {
    /// An intent a panel raises. Names follow FDC3's standard intents.
    Intent, UnknownIntent {
        /// Open a chart for the instrument.
        ViewChart => "ViewChart",
        /// Open the richest view of the instrument (today a chart).
        ViewInstrument => "ViewInstrument",
        /// Open an order ticket for the instrument.
        CreateOrder => "CreateOrder",
    }
}

contract_codes! {
    /// The panel an intent opens.
    IntentTarget, UnknownIntent {
        /// The chart panel.
        Chart => "chart",
        /// The order pad.
        OrderPad => "orderpad",
    }
}

impl Intent {
    /// The panel this intent opens.
    #[must_use]
    pub const fn target(self) -> IntentTarget {
        match self {
            Self::ViewChart | Self::ViewInstrument => IntentTarget::Chart,
            Self::CreateOrder => IntentTarget::OrderPad,
        }
    }
}

/// An intent with its context and options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentRequest {
    /// The intent.
    pub intent: Intent,
    /// What it acts on.
    pub context: InstrumentContext,
    /// For [`Intent::CreateOrder`]: the side to prefill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
}

contract_codes! {
    /// The context types the link bus carries.
    ContextType, UnknownContextType {
        /// `fdc3.instrument`.
        Instrument => "fdc3.instrument",
        /// `fdc3.position`.
        Position => "fdc3.position",
    }
}

/// An instrument's ticker, as FDC3 identifies it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InstrumentId {
    /// The FlintTrade symbol.
    pub ticker: String,
}

/// The market block of an instrument context.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Market {
    /// ISO 10383 market identifier code.
    #[serde(rename = "MIC", default, skip_serializing_if = "Option::is_none")]
    pub mic: Option<String>,
    /// ISO 3166 two-letter country code.
    #[serde(
        rename = "COUNTRY_ISOALPHA2",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub country: Option<String>,
}

/// An `fdc3.instrument` context with FlintTrade's `exchange` extension.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InstrumentContext {
    /// Always [`ContextType::Instrument`].
    #[serde(rename = "type", with = "instrument_type")]
    pub context_type: ContextType,
    /// A display name chosen by the sender; FlintTrade sends the symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The ticker.
    pub id: InstrumentId,
    /// The market, when the exchange has a market identifier code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market: Option<Market>,
    /// FlintTrade's exchange code: the venue the backend understands.
    #[serde(with = "exchange_code")]
    pub exchange: Exchange,
}

mod instrument_type {
    use super::{
        ContextType, Deserialize, Deserializer, Fault, Serialize, Serializer, fault_error,
    };

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(value: &ContextType, serializer: S) -> Result<S::Ok, S::Error> {
        value.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ContextType, D::Error> {
        match ContextType::deserialize(deserializer)? {
            ContextType::Instrument => Ok(ContextType::Instrument),
            other => Err(fault_error(Fault::UnknownContextType, other.code())),
        }
    }
}

mod exchange_code {
    use super::{Deserialize, Deserializer, Exchange, Fault, Serializer, fault_error};

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(value: &Exchange, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.code())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Exchange, D::Error> {
        let code = String::deserialize(deserializer)?;
        Exchange::from_code(&code).map_err(|_| fault_error(Fault::UnknownExchange, code))
    }
}

/// The ISO 10383 market identifier code for an exchange, where one fits.
#[must_use]
pub const fn mic(exchange: Exchange) -> Option<&'static str> {
    match exchange {
        Exchange::Nse | Exchange::NseIndex | Exchange::Nfo | Exchange::Cds => Some("XNSE"),
        Exchange::Bse | Exchange::BseIndex | Exchange::Bfo => Some("XBOM"),
        Exchange::Mcx => Some("XIMC"),
        _ => None,
    }
}

/// The instrument context FlintTrade broadcasts for a symbol.
#[must_use]
pub fn instrument_context(symbol: &str, exchange: Exchange) -> InstrumentContext {
    InstrumentContext {
        context_type: ContextType::Instrument,
        name: Some(symbol.to_owned()),
        id: InstrumentId {
            ticker: symbol.to_owned(),
        },
        market: mic(exchange).map(|mic| Market {
            mic: Some(mic.to_owned()),
            country: Some("IN".to_owned()),
        }),
        exchange,
    }
}

/// The symbol and exchange a received context names.
///
/// Reads any JSON context: one that is not an instrument, has a blank
/// ticker, or lacks the `exchange` extension names no instrument, because a
/// ticker or market code alone cannot pick a segment.
///
/// # Errors
///
/// [`Fault::UnknownContextType`], [`Fault::NoInstrument`] or
/// [`Fault::UnknownExchange`].
pub fn instrument_from_context(context: &Value) -> Result<(String, Exchange), Fault> {
    let Value::Object(map) = context else {
        return Err(Fault::InvalidShape);
    };
    let kind = map.get("type").and_then(Value::as_str).unwrap_or_default();
    if ContextType::from_code(kind) != Some(ContextType::Instrument) {
        return Err(Fault::UnknownContextType);
    }
    let ticker = map
        .get("id")
        .and_then(|id| id.get("ticker"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if ticker.is_empty() {
        return Err(Fault::NoInstrument);
    }
    let exchange = map
        .get("exchange")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if exchange.trim().is_empty() || exchange != exchange.trim() {
        return Err(Fault::NoInstrument);
    }
    let exchange = Exchange::from_code(exchange).map_err(|_| Fault::UnknownExchange)?;
    Ok((ticker.to_owned(), exchange))
}

/// An `fdc3.position` context: a holding in an instrument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositionContext {
    /// Always [`ContextType::Position`].
    #[serde(rename = "type", with = "position_type")]
    pub context_type: ContextType,
    /// The instrument held.
    pub instrument: InstrumentContext,
    /// The signed quantity: positive long, negative short.
    #[serde(with = "price")]
    pub holding: Decimal,
    /// A display name chosen by the sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Identifiers chosen by the sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Map<String, Value>>,
}

mod position_type {
    use super::{
        ContextType, Deserialize, Deserializer, Fault, Serialize, Serializer, fault_error,
    };

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(value: &ContextType, serializer: S) -> Result<S::Ok, S::Error> {
        value.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ContextType, D::Error> {
        match ContextType::deserialize(deserializer)? {
            ContextType::Position => Ok(ContextType::Position),
            other => Err(fault_error(Fault::UnknownContextType, other.code())),
        }
    }
}

/// Any context the link bus carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Context {
    /// `fdc3.instrument`.
    Instrument(InstrumentContext),
    /// `fdc3.position`.
    Position(PositionContext),
}

impl<'de> Deserialize<'de> for Context {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match ContextType::from_code(kind) {
            Some(ContextType::Instrument) => serde_json::from_value(value)
                .map(Self::Instrument)
                .map_err(serde::de::Error::custom),
            Some(ContextType::Position) => serde_json::from_value(value)
                .map(Self::Position)
                .map_err(serde::de::Error::custom),
            None => Err(fault_error(Fault::UnknownContextType, kind)),
        }
    }
}

impl Context {
    /// The context type.
    #[must_use]
    pub const fn context_type(&self) -> ContextType {
        match self {
            Self::Instrument(_) => ContextType::Instrument,
            Self::Position(_) => ContextType::Position,
        }
    }

    /// The instrument it names.
    #[must_use]
    pub const fn instrument(&self) -> &InstrumentContext {
        match self {
            Self::Instrument(instrument) => instrument,
            Self::Position(position) => &position.instrument,
        }
    }
}

impl InstrumentContext {
    /// Checks the ticker is not blank.
    ///
    /// # Errors
    ///
    /// [`Fault::NoInstrument`].
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.id.ticker.trim().is_empty() {
            return Err(ContractError::new(Fault::NoInstrument, "id.ticker"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{parse, to_json};

    #[test]
    fn channels_and_intents_round_trip() {
        for &channel in Channel::ALL {
            assert_eq!(Channel::from_code(channel.code()), Some(channel));
        }
        for &intent in Intent::ALL {
            assert_eq!(Intent::from_code(intent.code()), Some(intent));
        }
        assert_eq!(membership(None), Ok(Some(Channel::Red)));
        assert_eq!(membership(Some("none")), Ok(None));
        assert_eq!(
            membership(Some("fdc3.channel.blue")),
            Ok(Some(Channel::Blue))
        );
        assert_eq!(
            membership(Some("fdc3.channel.purple")),
            Err(Fault::UnknownChannel)
        );
    }

    #[test]
    fn an_instrument_context_round_trips() {
        let context = instrument_context("NIFTY", Exchange::NseIndex);
        let text = to_json(&context);
        assert_eq!(
            text,
            r#"{"type":"fdc3.instrument","name":"NIFTY","id":{"ticker":"NIFTY"},"market":{"MIC":"XNSE","COUNTRY_ISOALPHA2":"IN"},"exchange":"NSE_INDEX"}"#
        );
        assert_eq!(parse::<InstrumentContext>(&text).unwrap(), context);
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            instrument_from_context(&value),
            Ok(("NIFTY".to_owned(), Exchange::NseIndex))
        );
    }

    #[test]
    fn contexts_fail_closed() {
        let err = parse::<Context>(r#"{"type":"fdc3.contact","id":{}}"#).unwrap_err();
        assert_eq!(err.fault, Fault::UnknownContextType);
        let err = parse::<InstrumentContext>(
            r#"{"type":"fdc3.instrument","id":{"ticker":"X"},"exchange":"LSE"}"#,
        )
        .unwrap_err();
        assert_eq!(err.fault, Fault::UnknownExchange);
        let no_exchange: Value =
            serde_json::from_str(r#"{"type":"fdc3.instrument","id":{"ticker":"X"}}"#).unwrap();
        assert_eq!(
            instrument_from_context(&no_exchange),
            Err(Fault::NoInstrument)
        );
    }

    #[test]
    fn a_position_round_trips() {
        let text = r#"{"type":"fdc3.position","instrument":{"type":"fdc3.instrument","name":"NIFTY","id":{"ticker":"NIFTY"},"market":{"MIC":"XNSE","COUNTRY_ISOALPHA2":"IN"},"exchange":"NFO"},"holding":-75}"#;
        let context: Context = parse(text).unwrap();
        assert_eq!(context.context_type(), ContextType::Position);
        assert_eq!(to_json(&context), text);
    }
}
