//! Values with the time they became known.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;

use super::PlayError;

/// A series such as open interest, delivery or quarterly profit, where each
/// value says what time it describes and when it became known. A correction
/// is another value for the same time, known later; both are kept, so a
/// replay reads the one that was out at that moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KnownSeries(Vec<Known>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Known {
    about: IstDateTime,
    known_at: IstDateTime,
    value: Decimal,
}

impl KnownSeries {
    /// An empty series.
    #[must_use]
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Adds a value that describes `about` and became known at `known_at`.
    ///
    /// # Errors
    ///
    /// [`PlayError::FactTooEarly`] when it is known before the time it
    /// describes.
    pub fn add(
        &mut self,
        about: IstDateTime,
        known_at: IstDateTime,
        value: Decimal,
    ) -> Result<(), PlayError> {
        if known_at < about {
            return Err(PlayError::FactTooEarly);
        }
        self.0.push(Known {
            about,
            known_at,
            value,
        });
        Ok(())
    }

    /// The value for the latest time described, in the version known at
    /// `now`. Of two versions known at the same moment, the last added wins.
    #[must_use]
    pub fn as_of(&self, now: IstDateTime) -> Option<Decimal> {
        self.0
            .iter()
            .filter(|known| known.known_at <= now)
            .max_by_key(|known| (known.about, known.known_at))
            .map(|known| known.value)
    }
}
