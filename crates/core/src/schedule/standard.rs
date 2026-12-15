//! Five-field cron expressions, as the strategy cron scheduler takes them.
//!
//! `minute hour day month day_of_week`, with standard cron's weekdays:
//! 0 and 7 are Sunday, 1 is Monday. APScheduler counts Monday as 0, so
//! numeric weekday terms are expanded and translated; named weekdays mean the
//! same in both and pass through. The other four fields pass through as
//! written and [`super::CronTrigger::new`] checks them.

use super::cron::{CronError, CronField};
use super::pytext::{parse_int, repr_str};
use crate::brokers::reads::pyvalue::is_py_space;

/// The APScheduler fields for a five-field expression: minute, hour, day,
/// month and the translated day of week.
///
/// # Errors
///
/// The scheduler's text when the expression does not split into five
/// fields, or [`translate_weekdays`]'s.
pub fn parse_standard(expr: &str) -> Result<Vec<(CronField, String)>, CronError> {
    let parts: Vec<&str> = expr.split(is_py_space).filter(|p| !p.is_empty()).collect();
    let [minute, hour, day, month, weekday] = parts.as_slice() else {
        return Err(CronError::new(format!(
            "Invalid cron expression {}: expected 5 fields (minute hour dom month dow), got {}",
            repr_str(expr),
            parts.len()
        )));
    };
    Ok(vec![
        (CronField::Minute, (*minute).to_owned()),
        (CronField::Hour, (*hour).to_owned()),
        (CronField::Day, (*day).to_owned()),
        (CronField::Month, (*month).to_owned()),
        (CronField::DayOfWeek, translate_weekdays(weekday)?),
    ])
}

/// Standard cron's day-of-week field in APScheduler's numbering.
///
/// A term with a letter in it passes through. A numeric term (`n`, `a-b`,
/// `*/s`, `n/s`, `a-b/s`) is expanded to its days (0–7, both 0 and 7
/// Sunday), each moved to Monday-zero, duplicates dropped; a run of two or
/// more consecutive days without a step is written as a range.
///
/// # Errors
///
/// The scheduler's text for a step that is not a positive whole number, a
/// term that is not a number or range, a descending range, or a day outside
/// 0–7.
pub fn translate_weekdays(expression: &str) -> Result<String, CronError> {
    if expression == "*" {
        return Ok(expression.to_owned());
    }
    let mut terms = Vec::new();
    for term in expression.split(',') {
        if term.chars().any(char::is_alphabetic) {
            terms.push(term.to_owned());
            continue;
        }
        let (base, raw_step) = match term.split_once('/') {
            Some((base, step)) => (base, Some(step)),
            None => (term, None),
        };
        let step = match raw_step {
            Some(raw) => parse_int(raw).ok_or_else(|| {
                CronError::new(format!("Invalid cron weekday step {}", repr_str(raw)))
            })?,
            None => 1,
        };
        if step <= 0 {
            return Err(CronError::new("Cron weekday step must be positive"));
        }
        let numeric = |text: &str| {
            parse_int(text).ok_or_else(|| {
                CronError::new(format!(
                    "Invalid numeric cron weekday term {}",
                    repr_str(term)
                ))
            })
        };
        let (start, end) = if base == "*" {
            (0, 6)
        } else if let Some((raw_start, raw_end)) = base.split_once('-') {
            let (start, end) = (numeric(raw_start)?, numeric(raw_end)?);
            if start > end {
                return Err(CronError::new(format!(
                    "Invalid descending cron weekday range {}",
                    repr_str(base)
                )));
            }
            (start, end)
        } else {
            let start = numeric(base)?;
            (start, if raw_step.is_some() { 7 } else { start })
        };
        let days = expand(start, end, step).ok_or_else(|| {
            CronError::new(format!(
                "Cron weekday values must be between 0 and 7: {}",
                repr_str(term)
            ))
        })?;
        let mut translated: Vec<i128> = Vec::new();
        for day in days {
            let day = if day == 0 || day == 7 { 6 } else { day - 1 };
            if !translated.contains(&day) {
                translated.push(day);
            }
        }
        let consecutive = translated.windows(2).all(|pair| pair[1] == pair[0] + 1);
        if translated.len() > 1 && raw_step.is_none() && consecutive {
            terms.push(format!(
                "{}-{}",
                translated[0],
                translated[translated.len() - 1]
            ));
        } else {
            let listed: Vec<String> = translated.iter().map(i128::to_string).collect();
            terms.push(listed.join(","));
        }
    }
    Ok(terms.join(","))
}

/// `list(range(start, end + 1, step))` when every day in it is 0–7 and it
/// is not empty.
fn expand(start: i128, end: i128, step: i128) -> Option<Vec<i128>> {
    if start > end || start < 0 {
        return None;
    }
    let last = start.saturating_add((end - start) / step * step);
    if last > 7 {
        return None;
    }
    let mut days = Vec::new();
    let mut day = start;
    while day <= end {
        days.push(day);
        day = day.saturating_add(step);
    }
    Some(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sunday_zero_becomes_six() {
        assert_eq!(translate_weekdays("0").as_deref(), Ok("6"));
        assert_eq!(translate_weekdays("1-5").as_deref(), Ok("0-4"));
        assert_eq!(translate_weekdays("0-6").as_deref(), Ok("6,0,1,2,3,4,5"));
        assert_eq!(translate_weekdays("mon-fri").as_deref(), Ok("mon-fri"));
    }
}
