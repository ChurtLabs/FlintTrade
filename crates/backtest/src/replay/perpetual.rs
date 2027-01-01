//! Crypto perpetual futures, as Delta Exchange India runs them.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::instrument::InstrumentKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::funding_payment;
use flinttrade_core::practice::crypto::liquidation_price;

use super::{Margin, PlayError, Position, Setup};

/// How the exchange runs a perpetual. Its instrument has no expiry, a lot of
/// one contract, and the contract's coins in rupees as the worth of a lot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perpetual {
    /// The margin below which the position is taken over, percent of its
    /// worth.
    pub maintenance_pct: Decimal,
    /// The seconds between two funding times, which fall on whole multiples
    /// of it since midnight UTC.
    pub funding_every: i64,
    /// What longs paid shorts at each funding time, a fraction of the
    /// position's worth; below zero shorts paid. Oldest first.
    pub funding: Vec<(IstDateTime, Decimal)>,
}

fn seconds(at: IstDateTime) -> i64 {
    at.unix_millis().div_euclid(1_000)
}

impl Perpetual {
    /// Whether `setup` trades a perpetual.
    pub(super) fn is_traded(setup: &Setup) -> bool {
        let instrument = &setup.instrument;
        instrument.id.exchange() == Exchange::Crypto
            && instrument.kind == InstrumentKind::Future
            && instrument.expiry.is_none()
    }

    pub(super) fn check(&self, setup: &Setup) -> Result<(), PlayError> {
        if setup.product != Product::Nrml {
            return Err(PlayError::Product(setup.product));
        }
        // What is at stake is the margin, so the run has to know it.
        if !matches!(setup.margin, Margin::Fraction(own) if own <= Decimal::ONE) {
            return Err(PlayError::Setting(
                "a perpetual needs the part of its worth that is the margin",
            ));
        }
        if self.maintenance_pct < Decimal::ZERO || self.funding_every <= 0 {
            return Err(PlayError::Setting("a perpetual's terms are out of range"));
        }
        if self.funding.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(PlayError::Setting("funding rates must be in order"));
        }
        Ok(())
    }

    /// What a position on `side` worth `notional` paid at the funding times
    /// after `from` up to `to`; below zero for what it received.
    pub(super) fn paid(
        &self,
        (from, to): (IstDateTime, IstDateTime),
        side: Side,
        notional: Decimal,
    ) -> Result<Decimal, PlayError> {
        let slot = |at| seconds(at).div_euclid(self.funding_every);
        let mut paid = Decimal::ZERO;
        for due in slot(from) + 1..=slot(to) {
            let due = due * self.funding_every;
            let known = self.funding.partition_point(|(at, _)| seconds(*at) <= due);
            let (_, rate) = known
                .checked_sub(1)
                .map(|last| self.funding[last])
                .filter(|(at, _)| seconds(*at) > due - self.funding_every)
                .ok_or(PlayError::NoFundingRate)?;
            paid += funding_payment(side, notional, rate).map_err(PlayError::NoCharges)?;
        }
        Ok(paid)
    }

    /// The price the exchange takes `position` over at once its candle has
    /// traded from `low` to `high`: the one at which its whole margin, `own`
    /// of what it was opened for, is gone.
    pub(super) fn taken_over(
        &self,
        position: Position,
        own: Decimal,
        (low, high): (Decimal, Decimal),
    ) -> Option<Decimal> {
        let margin = position.average.checked_mul(own)?;
        let (side, entry) = (position.side, position.average);
        let at = liquidation_price(side, entry, margin, self.maintenance_pct)?;
        match side {
            Side::Buy => (low <= at).then(|| entry - margin),
            Side::Sell => (high >= at).then(|| entry + margin),
        }
    }
}
