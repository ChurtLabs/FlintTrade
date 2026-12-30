//! The day's loss at which a broker closes positions by itself.
//!
//! FlintTrade's own daily loss limit works only while FlintTrade runs. A
//! broker that has one of its own can go on when the computer has stopped.
//! It lasts for the day it was set on, and there is one for an account: one
//! set here takes the place of one the person set in the broker's app, so
//! read what is there first.

use flinttrade_core::brokers::Broker as BrokerId;
use rust_decimal::Decimal;

use crate::account::{Call, ReadError};
use crate::signin::BrokerSession;

/// What a broker has set for today, as amounts above zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LossExit {
    /// The loss that closes the positions.
    pub loss: Option<Decimal>,
    /// The profit that does.
    pub profit: Option<Decimal>,
}

/// Whether FlintTrade can set one at `broker`.
#[must_use]
pub const fn takes(broker: BrokerId) -> bool {
    matches!(broker, BrokerId::Dhan)
}

/// Sets, reads and ends the broker's own daily loss exit. Every call here can
/// be made again safely, as each says what is to be and adds nothing.
pub trait LossExits: Send + Sync {
    /// The one that is on; `None` when none is.
    fn loss_exit<'a>(
        &'a self,
        _session: &'a BrokerSession,
    ) -> Call<'a, Option<LossExit>, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }

    /// Sets it to `loss`, an amount above zero, for the rest of the day.
    fn set_loss_exit<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _loss: Decimal,
    ) -> Call<'a, (), ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }

    /// Ends the one that is on, whoever set it.
    fn end_loss_exit<'a>(&'a self, _session: &'a BrokerSession) -> Call<'a, (), ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}
