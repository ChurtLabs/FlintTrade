//! Reading a broker account, the same way for every broker.

use std::future::Future;
use std::pin::Pin;

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::brokers::BrokerErrorKind;

use crate::signin::BrokerSession;

/// A broker call on its way, boxed so brokers can stand side by side behind
/// one trait object.
pub type Call<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

/// Why an account could not be read. A failed read is never an empty list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// The session has ended or was refused: sign in again.
    SignInNeeded,
    /// Too many requests: wait and try again.
    TooFast,
    /// The broker has switched this read off for a while, such as Upstox's
    /// funds from midnight to 5:30 in the morning.
    Maintenance,
    /// The broker refused for another reason.
    Broker(BrokerErrorKind),
    /// No answer came.
    NoAnswer,
    /// An answer came that could not be read.
    Unreadable,
}

impl ReadError {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::SignInNeeded => "sign_in_needed",
            Self::TooFast => "too_fast",
            Self::Maintenance => "maintenance",
            Self::Broker(kind) => kind.code(),
            Self::NoAnswer => "no_answer",
            Self::Unreadable => "unreadable",
        }
    }
}

impl std::fmt::Display for ReadError {
    // A diagnostic for logs, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ReadError {}

/// What FlintTrade reads of an account. Nothing here can change one.
pub trait AccountReads: Send + Sync {
    /// The money for trading.
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError>;
    /// The holdings, pledged ones included.
    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError>;
    /// The positions, MTF ones included.
    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError>;
    /// The day's orders.
    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError>;
    /// The day's fills.
    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError>;
}
