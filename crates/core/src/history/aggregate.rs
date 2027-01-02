//! Grouping bars into a larger interval.

use std::collections::BTreeMap;

use time::Time;

use crate::data::time::{BarInterval, bar_open};
use crate::ist::IstDateTime;

/// Groups bars by the open of the `interval` bar each falls in: `(open,
/// positions)` by open, positions ordered by their bar's own time (equal
/// times in input order).
#[must_use]
pub fn group_bars(
    times: &[IstDateTime],
    interval: BarInterval,
    session_open: Time,
) -> Vec<(IstDateTime, Vec<usize>)> {
    let mut groups: BTreeMap<IstDateTime, Vec<usize>> = BTreeMap::new();
    for (index, at) in times.iter().enumerate() {
        groups
            .entry(bar_open(*at, interval, session_open))
            .or_default()
            .push(index);
    }
    groups
        .into_iter()
        .map(|(open, mut members)| {
            members.sort_by_key(|index| times[*index]);
            (open, members)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    #[test]
    fn minutes_group_from_the_session_open() {
        let at = |t: Time| IstDateTime::new(date!(2026 - 01 - 05), t);
        let times = [
            at(time!(09:31)),
            at(time!(09:15)),
            at(time!(09:29)),
            at(time!(09:30)),
        ];
        let quarter = BarInterval::from_seconds(900).unwrap();
        assert_eq!(
            group_bars(&times, quarter, time!(09:15)),
            [
                (at(time!(09:15)), vec![1, 2]),
                (at(time!(09:30)), vec![3, 0]),
            ]
        );
    }
}
