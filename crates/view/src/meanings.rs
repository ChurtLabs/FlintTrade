//! What the trading words on the screens mean, in one or two plain
//! sentences each. A figure, a tile or a column whose label is one of these
//! words shows its meaning when the pointer rests on it, so nobody has to
//! leave the screen to look a word up.

/// Every label that has a meaning, in alphabetical order, and the meaning.
pub const MEANINGS: &[(&str, &str)] = &[
    (
        "1-day move",
        "How far the price may move in a day about two times out of three, by the options' \
         prices.",
    ),
    ("ATM", "At the money: the strike nearest the price now."),
    (
        "ATM IV",
        "The implied volatility of the options at the strike nearest the price now.",
    ),
    (
        "ATM straddle",
        "The call and the put at the strike nearest the price, added together. It is about \
         the move the market is paying for.",
    ),
    ("Ask", "The lowest price a seller is waiting to sell at."),
    ("Basis", "The future's price less the spot price."),
    ("Bid", "The highest price a buyer is waiting to buy at."),
    (
        "Breakevens",
        "The prices at expiry where the position neither makes nor loses money.",
    ),
    (
        "Brokerage",
        "What your broker charges for a trade, before taxes and exchange fees.",
    ),
    ("Call OI", "Open interest in calls."),
    (
        "Charges",
        "Brokerage, taxes, stamp duty and exchange fees together.",
    ),
    (
        "Days to expiry",
        "Days left until the contract ends and is settled.",
    ),
    (
        "Delta",
        "How much an option's price moves when the underlying moves by one rupee.",
    ),
    (
        "Equity curve",
        "The account's value after each trade or day, drawn as a line.",
    ),
    (
        "Expectancy",
        "What one trade made on average, wins and losses together.",
    ),
    ("Expiry", "The last day the contract trades."),
    (
        "GEX",
        "Gamma exposure: how much those who sold options must buy or sell when the price moves \
         by 1%.",
    ),
    (
        "Gamma",
        "How much an option's delta changes when the underlying moves by one rupee.",
    ),
    (
        "Gamma flip",
        "The price where net gamma exposure changes sign. Moves are often calmer above it and \
         sharper below it.",
    ),
    (
        "Greeks",
        "Delta, gamma, theta and vega: how an option's price reacts to the price, to time and \
         to volatility.",
    ),
    (
        "Haircut",
        "The part of a pledged share's value the broker does not count as margin.",
    ),
    (
        "ITM",
        "In the money: the option would be worth something if it expired now.",
    ),
    (
        "IV",
        "Implied volatility: how much movement the option's price allows for, as a percentage \
         a year.",
    ),
    (
        "India VIX",
        "How much movement NIFTY options allow for over the next 30 days, as a percentage a \
         year. It rises when traders are worried.",
    ),
    (
        "Intrinsic",
        "What the option would be worth if it expired now.",
    ),
    ("LTP", "Last traded price."),
    (
        "Largest drawdown",
        "The biggest fall from a high point to the low point after it.",
    ),
    (
        "Lot",
        "The smallest quantity of a future or an option that trades. Orders are in whole lots.",
    ),
    ("Lot size", "How many units are in one lot."),
    (
        "MTF",
        "Margin trading facility: the broker lends part of the money to buy shares, and \
         charges interest each day.",
    ),
    (
        "MTM",
        "Marked to market: the profit or loss at the prices now, including what is still open.",
    ),
    (
        "Margin",
        "Money the broker sets aside while a position is open.",
    ),
    (
        "Max loss",
        "The most the position can lose at expiry, before charges.",
    ),
    (
        "Max pain",
        "The strike where option buyers as a whole would get the least at expiry.",
    ),
    (
        "Max profit",
        "The most the position can make at expiry, before charges.",
    ),
    (
        "Net GEX",
        "Gamma exposure of calls less that of puts, over every strike.",
    ),
    (
        "Net Greeks",
        "The Greeks of every leg added together, so they show how the whole position reacts.",
    ),
    ("Net qty", "Bought less sold. Below zero means sold first."),
    (
        "OI",
        "Open interest: how many contracts are still open. It rises when new positions are \
         made and falls when they are closed.",
    ),
    (
        "OTM",
        "Out of the money: the option would be worth nothing if it expired now.",
    ),
    (
        "PCR",
        "Put-call ratio: open interest in puts divided by open interest in calls.",
    ),
    (
        "PCR today",
        "How the put-call ratio moved since the first figure of the day.",
    ),
    (
        "PCR (volume)",
        "Puts traded today divided by calls traded today.",
    ),
    ("Peak gamma", "The strike where delta changes fastest."),
    (
        "Premium",
        "The price of an option: what the buyer pays and the seller gets.",
    ),
    (
        "Probability of profit",
        "The chance of ending in profit at expiry, by the volatility in the options' prices. \
         It is an estimate.",
    ),
    (
        "Profit factor",
        "All the money won divided by all the money lost. Above 1 is a profit.",
    ),
    ("Put OI", "Open interest in puts."),
    ("Realised", "Profit or loss on what has been closed."),
    (
        "Sharpe ratio",
        "Return for each unit of ups and downs. Higher is steadier.",
    ),
    (
        "Slippage",
        "The difference between the price expected and the price got.",
    ),
    (
        "Spot",
        "The price of the index or share itself, not of its future.",
    ),
    (
        "Spread",
        "The gap between the best price to buy at and the best price to sell at.",
    ),
    (
        "Stop-loss",
        "An order that closes the position when the price reaches a level you set.",
    ),
    (
        "Strike",
        "The price at which the option lets its holder buy or sell.",
    ),
    (
        "Theta",
        "How much an option's price falls in one day if nothing else changes.",
    ),
    ("Trigger price", "The price that wakes up a waiting order."),
    (
        "Unrealised",
        "Profit or loss on what is still open, at the prices now.",
    ),
    (
        "VWAP",
        "The day's average price, counting each trade by its size.",
    ),
    (
        "Vega",
        "How much an option's price changes when implied volatility moves by one percentage \
         point.",
    ),
    ("Win rate", "The share of closed trades that made money."),
];

/// What `label` means, when it is a trading word.
#[must_use]
pub fn of(label: &str) -> Option<&'static str> {
    let label = label.trim();
    MEANINGS
        .iter()
        .find(|(word, _)| word.eq_ignore_ascii_case(label))
        .map(|(_, meaning)| *meaning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::desk;

    #[test]
    fn the_labels_the_screens_use_have_their_meanings() {
        for label in [
            desk::PCR,
            desk::PCR_TODAY,
            desk::PCR_VOLUME,
            desk::MAX_PAIN,
            desk::NET_GEX,
            desk::GEX,
            desk::GAMMA_FLIP,
            desk::PEAK_GAMMA,
            desk::EXPECTED_MOVE,
            desk::CALL_OI,
            desk::PUT_OI,
            desk::POP,
            desk::NET_GREEKS,
            crate::words::glossary::OI,
            crate::words::glossary::STRIKE,
            crate::words::glossary::MTM,
            crate::words::glossary::MARGIN,
        ] {
            assert!(of(label).is_some(), "{label}");
        }
        assert_eq!(of("strike"), of("Strike"));
        assert_eq!(of("Save"), None);
    }

    #[test]
    fn each_word_is_there_once_and_its_meaning_is_short() {
        for (i, (word, meaning)) in MEANINGS.iter().enumerate() {
            assert!(meaning.ends_with('.'), "{word}");
            assert!(!meaning.contains('\u{2014}'), "{word}");
            for sentence in meaning.split_inclusive(". ") {
                assert!(sentence.split_whitespace().count() <= 25, "{word}");
            }
            assert!(
                MEANINGS[i + 1..]
                    .iter()
                    .all(|(w, _)| !w.eq_ignore_ascii_case(word)),
                "{word} twice"
            );
        }
    }
}
