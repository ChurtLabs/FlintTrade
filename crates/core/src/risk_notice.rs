//! The risk notice a user accepts before their first Live order.
//!
//! The words are FlintTrade's own; no lawyer has read them. A change to any
//! of them needs a new [`DATE`], which shows the notice again to everyone.
//! The loss figure is from SEBI's study of August 2026.

/// The date of these words, which is also their version.
pub const DATE: &str = "2027-01-01";

/// One point of the notice: what it is, and the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    /// The point in one sentence.
    pub heading: &'static str,
    /// What it means.
    pub text: &'static str,
}

/// The notice, in order.
pub const POINTS: [Point; 5] = [
    Point {
        heading: "You can lose real money.",
        text: "SEBI found that 87.7% of individuals who traded F&O lost money in the year to March \
            2026. You can lose more than you put in when you sell options or trade futures.",
    },
    Point {
        heading: "This software can fail.",
        text: "Your computer, internet, broker or FlintTrade can stop while a position is open. \
            Keep your broker's own app and phone number ready.",
    },
    Point {
        heading: "Practice is not proof.",
        text: "Practice fills are estimates. Real orders can fill at worse prices or not at all.",
    },
    Point {
        heading: "Your limits are yours.",
        text: "You can change or turn off FlintTrade's limits for your own trading. Without them, \
            one mistake can cost much more.",
    },
    Point {
        heading: "An AI can be wrong.",
        text: "It stays off until you turn it on. It has its own limits, but limits can't prevent \
            every loss. If you choose a cloud AI, the questions sent to it leave your computer.",
    },
];

#[cfg(test)]
mod tests {
    use sha2::{Digest as _, Sha256};

    use super::*;

    #[test]
    fn changed_words_need_a_new_date() {
        let mut words = Sha256::new();
        for point in POINTS {
            words.update(point.heading);
            words.update(point.text);
        }
        let first = words.finalize()[..4].to_vec();
        assert_eq!(
            (DATE, first),
            ("2027-01-01", vec![21, 206, 22, 89]),
            "the words changed: give them today's date, and write both here"
        );
    }
}
