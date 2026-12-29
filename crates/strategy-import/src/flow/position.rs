//! What a workflow's position can be at one of its nodes.

use flinttrade_strategy::file::{CompareOp, Expr};

use crate::pine::value::{above, below, compare, equal, name, num};

/// The most different sizes kept apart.
const MOST: usize = 6;

/// The positions that are possible, above zero when bought.
#[derive(Debug, Clone, PartialEq)]
pub struct Possible {
    /// Every one of them, lowest first, when they are few and known.
    pub exact: Option<Vec<f64>>,
    pub short: bool,
    pub flat: bool,
    pub long: bool,
}

/// A question a node asked about the position, answered yes.
pub type Limit = (CompareOp, f64);

/// Whether a position passes a limit.
pub fn passes(position: f64, (op, limit): &Limit) -> bool {
    match op {
        CompareOp::Above => position > *limit,
        CompareOp::AtLeast => position >= *limit,
        CompareOp::Below => position < *limit,
        CompareOp::AtMost => position <= *limit,
        #[allow(clippy::float_cmp)] // both are whole numbers of units
        CompareOp::Equal => position == *limit,
        #[allow(clippy::float_cmp)]
        CompareOp::NotEqual => position != *limit,
    }
}

impl Possible {
    pub fn flat() -> Self {
        Self::of(vec![0.0])
    }

    fn of(mut exact: Vec<f64>) -> Self {
        exact.sort_by(f64::total_cmp);
        exact.dedup();
        Self {
            short: exact.iter().any(|p| *p < 0.0),
            flat: exact.contains(&0.0),
            long: exact.iter().any(|p| *p > 0.0),
            exact: (exact.len() <= MOST).then_some(exact),
        }
    }

    /// Only those that pass every limit.
    pub fn within(&self, limits: &[Limit]) -> Self {
        if let Some(exact) = &self.exact {
            let kept = exact
                .iter()
                .copied()
                .filter(|p| limits.iter().all(|limit| passes(*p, limit)));
            return Self::of(kept.collect());
        }
        let any = |tries: &[f64]| {
            let own = limits.iter().map(|(_, limit)| *limit);
            let sign = tries[0].signum();
            tries
                .iter()
                .copied()
                .chain(own.filter(|limit| *limit != 0.0 && limit.signum() == sign))
                .any(|p| limits.iter().all(|limit| passes(p, limit)))
        };
        Self {
            exact: None,
            short: self.short && any(&[-1.0, -1e12]),
            flat: self.flat && limits.iter().all(|limit| passes(0.0, limit)),
            long: self.long && any(&[1.0, 1e12]),
        }
    }

    /// These and `more`.
    pub fn and(&self, more: &Self) -> Self {
        if let (Some(a), Some(b)) = (&self.exact, &more.exact) {
            return Self::of(a.iter().chain(b).copied().collect());
        }
        Self {
            exact: None,
            short: self.short || more.short,
            flat: self.flat || more.flat,
            long: self.long || more.long,
        }
    }

    /// Each of them changed; `None` when one can't be told.
    pub fn each(&self, change: impl Fn(f64) -> f64) -> Option<Self> {
        let exact = self.exact.as_ref()?;
        Some(Self::of(exact.iter().map(|p| change(*p)).collect()))
    }

    pub const fn signs(short: bool, flat: bool, long: bool) -> Self {
        Self {
            exact: None,
            short,
            flat,
            long,
        }
    }

    pub const fn is_never(&self) -> bool {
        !(self.short || self.flat || self.long)
    }
}

/// The shortest question that tells `these` from the rest of `all`; nothing
/// when there is no rest.
pub fn question(these: &[f64], all: &[f64]) -> Option<Expr> {
    let position = || name("position");
    let rest: Vec<f64> = all.iter().copied().filter(|p| !these.contains(p)).collect();
    let (first, last) = (rest.first()?, rest.last()?);
    if rest.len() == 1 {
        return Some(compare(CompareOp::NotEqual, position(), num(*first)));
    }
    if let [only] = these {
        return Some(equal(position(), num(*only)));
    }
    if these.iter().all(|p| p < first) {
        return Some(below(position(), num(*first)));
    }
    if these.iter().all(|p| p > last) {
        return Some(above(position(), num(*last)));
    }
    Some(Expr::Any(
        these.iter().map(|p| equal(position(), num(*p))).collect(),
    ))
}

/// What the answer yes to `expr` tells about the position.
pub fn limits(expr: &Expr) -> Vec<Limit> {
    match expr {
        Expr::All(parts) => parts.iter().flat_map(limits).collect(),
        Expr::Compare { op, left, right } if **left == name("position") => match &**right {
            Expr::Number(limit) => vec![(*op, *limit)],
            Expr::Minus(limit) => match **limit {
                Expr::Number(limit) => vec![(*op, -limit)],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The plain number an expression is.
pub fn plain(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(number) => Some(*number),
        Expr::Minus(inner) => plain(inner).map(|number| -number),
        _ => None,
    }
}

/// Whether two answers can never both be yes, as `x < 30` and `x > 70`.
pub fn excludes(a: &Expr, b: &Expr) -> bool {
    let (
        Expr::Compare { op, left, right },
        Expr::Compare {
            op: other,
            left: same,
            right: limit,
        },
    ) = (a, b)
    else {
        return false;
    };
    if left != same {
        return false;
    }
    if right == limit {
        // Only below, at and above the same limit matter.
        return [-1.0, 0.0, 1.0]
            .iter()
            .all(|place| !passes(*place, &(*op, 0.0)) || !passes(*place, &(*other, 0.0)));
    }
    let (Some(first), Some(second)) = (plain(right), plain(limit)) else {
        return false;
    };
    let (low, high) = (first.min(second), first.max(second));
    let places = [low - 1.0, low, f64::midpoint(low, high), high, high + 1.0];
    places
        .iter()
        .all(|place| !passes(*place, &(*op, first)) || !passes(*place, &(*other, second)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_that_never_meet() {
        let is = |op, limit| compare(op, name("x"), num(limit));
        assert!(excludes(
            &is(CompareOp::Below, 30.0),
            &is(CompareOp::Above, 70.0)
        ));
        assert!(excludes(
            &is(CompareOp::Below, 30.0),
            &is(CompareOp::AtLeast, 30.0)
        ));
        assert!(excludes(
            &is(CompareOp::Equal, 0.0),
            &is(CompareOp::NotEqual, 0.0)
        ));
        assert!(!excludes(
            &is(CompareOp::AtMost, 30.0),
            &is(CompareOp::AtLeast, 30.0)
        ));
        assert!(!excludes(
            &is(CompareOp::Above, 30.0),
            &is(CompareOp::Below, 70.0)
        ));
        assert!(!excludes(
            &is(CompareOp::NotEqual, 30.0),
            &is(CompareOp::NotEqual, 70.0)
        ));
        let other = compare(CompareOp::Above, name("y"), num(70.0));
        assert!(!excludes(&is(CompareOp::Below, 30.0), &other));
    }

    #[test]
    fn limits_keep_only_what_passes() {
        let all = Possible::of(vec![-5.0, 0.0, 5.0, 10.0]);
        let above = all.within(&[(CompareOp::Above, 0.0)]);
        assert_eq!(above.exact, Some(vec![5.0, 10.0]));
        assert!(!above.flat && !above.short);
        assert!(all.within(&[(CompareOp::Above, 10.0)]).is_never());
        let signs = Possible::signs(true, true, true).within(&[(CompareOp::Below, -3.0)]);
        assert_eq!(signs, Possible::signs(true, false, false));
    }
}
