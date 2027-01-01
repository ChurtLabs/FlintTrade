//! A test of a strategy that chooses options. Its rules see the prices of
//! the index or share, and each of its entries trades the option of that
//! moment, at the option's own prices.
//!
//! Which options there were is known only as the rules ask for them, so their
//! candles are fetched while the test runs.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::FillTime;
use flinttrade_strategy::legs::{Legs, OptionContract};
use flinttrade_strategy::orders::{Candle, OptionAsk, OrderState, OrderUpdate};
use flinttrade_strategy::plain::{OnPaper, PlainRules};
use flinttrade_strategy::{Runner, StrategyFile, candles_of};
use serde_json::{Value, json};
use time::Date;
use tokio::runtime::Handle;

use super::ask::Ask;
use super::{CandleSize, Prices, Shared, State, Test, candle, result};
use crate::history::Chains;

/// The refusal of an entry whose strike is not listed.
const NO_STRIKE: &str = "no_such_option";

/// The options of a test, as far as it has asked for them.
pub struct Options<'a> {
    shared: &'a Shared,
    ask: &'a Ask,
    chains: Chains,
    runtime: Handle,
    /// By their expiry.
    listed: HashMap<Date, Vec<OptionContract>>,
    /// By their name.
    candles: HashMap<String, Vec<Candle>>,
    /// Why the prices of one can't be had.
    failed: Option<&'static str>,
}

impl<'a> Options<'a> {
    pub fn new(shared: &'a Shared, ask: &'a Ask, chains: Chains, runtime: Handle) -> Self {
        Self {
            shared,
            ask,
            chains,
            runtime,
            listed: HashMap::new(),
            candles: HashMap::new(),
            failed: None,
        }
    }

    /// The option `asked` for on `day`, with its candles from then on.
    fn choose(&mut self, asked: &OptionAsk, day: Date) -> Result<OptionContract, String> {
        let found = self.find(asked, day).unwrap_or_else(|code| {
            self.failed = Some(code);
            None
        });
        found.ok_or_else(|| NO_STRIKE.to_owned())
    }

    fn find(
        &mut self,
        asked: &OptionAsk,
        day: Date,
    ) -> Result<Option<OptionContract>, &'static str> {
        let Some(expiry) = asked.expiry.on(day, &self.chains.expiries) else {
            return Ok(None);
        };
        let history = &self.shared.history;
        if !self.listed.contains_key(&expiry) {
            let listed = self.runtime.block_on(history.options(&self.chains, expiry));
            self.listed.insert(expiry, listed?);
        }
        let listed = self.listed[&expiry].iter();
        let listed: Vec<_> = listed.filter(|one| one.right == asked.right).collect();
        let strikes: Vec<_> = listed.iter().map(|one| one.strike).collect();
        let strike = asked.strike(&strikes);
        let Some(option) = listed.into_iter().find(|one| Some(one.strike) == strike) else {
            return Ok(None);
        };
        if !self.candles.contains_key(&option.name) {
            let length = self.ask.length();
            let days = (day, self.ask.to);
            let read = history.option_candles(&self.chains, option, length, days);
            let read: Vec<_> = self.runtime.block_on(read)?;
            let read: Vec<_> = read.iter().map(|one| candle(one, length)).collect();
            let read = match self.ask.candle {
                CandleSize::Day => read,
                size => candles_of(size, flinttrade_core::codes::Exchange::Nfo, &read),
            };
            self.candles.insert(option.name.clone(), read);
        }
        Ok(Some(option.clone()))
    }

    /// The candle of `option` that opened at `at`.
    fn candle(&self, option: &OptionContract, at: IstDateTime) -> Option<Candle> {
        let candles = self.candles.get(&option.name)?;
        let found = candles.binary_search_by_key(&at, |candle| candle.open_time);
        found.ok().map(|index| candles[index].clone())
    }

    /// When nothing of `option` was traded.
    fn quiet(&self, option: &OptionContract) -> Vec<IstDateTime> {
        let candles = self.candles.get(&option.name).into_iter().flatten();
        let empty = candles.filter(|candle| candle.volume.is_zero());
        empty.map(|candle| candle.open_time).collect()
    }
}

/// What an option is called in a list of trades: `NIFTY 24 Nov 2026 26000 CE`.
fn called(option: &OptionContract) -> String {
    let symbol = option.name.split(':').nth(1).unwrap_or_default();
    let day = option.expiry;
    let month = day.month().to_string();
    let right = match option.right {
        flinttrade_strategy::file::Right::Call => "CE",
        flinttrade_strategy::file::Right::Put => "PE",
    };
    format!(
        "{symbol} {} {} {} {} {right}",
        day.day(),
        &month[..3],
        day.year(),
        option.strike
    )
}

/// Runs the test, as [`super::strategy`] does one of a single instrument.
pub fn test(
    test: &Test,
    file: &StrategyFile,
    mut runner: Runner,
    prices: &Prices,
    mut options: Options<'_>,
) -> Result<(Value, Vec<OrderUpdate>), State> {
    let (ask, candles) = (options.ask, &prices.candles);
    let mut legs = Legs::new(PlainRules::of(file, ask.lot_size, ask.money));
    let mut all: Vec<OrderUpdate> = Vec::new();
    let mut skipped = Vec::new();
    let mut news = Vec::new();
    for its in candles {
        if test.is_stopped() {
            return Err(State::Stopped);
        }
        news.extend(legs.candle(its, &mut |option| options.candle(option, its.open_time)));
        let decision = runner
            .on_candle(its, &legs.account(), &news)
            .map_err(|error| State::Failed("strategy_stopped", Some(error.to_string())))?;
        skipped.extend(decision.skipped.iter().map(|skipped| skipped.reason));
        all.append(&mut news);
        let day = its.open_time.date();
        news = legs.submit(its, &decision.requests, &mut |asked| {
            options.choose(asked, day).map(|option| (option, OnPaper))
        });
        if let Some(code) = options.failed {
            return Err(State::Failed(code, None));
        }
        test.done.fetch_add(1, Ordering::Relaxed);
    }
    all.append(&mut news);

    // An entry no option was found for belongs to none of them.
    let of = |update: &OrderUpdate| {
        let entry = match &update.state {
            OrderState::Filled(fill) => fill.entry,
            _ => update.number,
        };
        let mut chosen = legs.chosen().iter();
        chosen
            .find(|(number, _)| *number == entry)
            .map(|(_, option)| option)
    };
    let without = all.iter().filter(|update| of(update).is_none());
    let without: Vec<_> = without.cloned().collect();
    let mut found = result::of(&without, candles, FillTime::NextOpen, ask);
    let mut shown: Vec<&OptionContract> = Vec::new();
    for (_, option) in legs.chosen() {
        if shown.contains(&option) {
            continue;
        }
        shown.push(option);
        let its = all.iter().filter(|update| of(update) == Some(option));
        let its: Vec<_> = its.cloned().collect();
        let mut its = result::of(&its, candles, FillTime::NextOpen, ask);
        result::mark_without_trading(&mut its, &options.quiet(option));
        result::name(&mut its, &called(option));
        result::add(&mut found, &its);
    }
    found["comparison"] = result::comparison(&all, candles, FillTime::NextOpen, ask);
    found["kind"] = json!("strategy");
    found["options"] = json!(shown.len());
    found["skipped"] = result::counted(&skipped);
    Ok((found, all))
}
