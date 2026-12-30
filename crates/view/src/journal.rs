//! The Journal screen's view model: the fills the engine journalled, their
//! scores, the calendar, the breakdown and the day's note, in words.
//!
//! Built from [`crate::engine::JournalPage`] and [`crate::engine::DailyNote`]
//! with the maths in [`flinttrade_core::journal::review`]. Every figure goes
//! through [`crate::en_in`], every amount is a [`Decimal`] and every time is
//! shown in IST. The screen never shows a made-up fill: with no engine it
//! shows why, in words.

use flinttrade_core::Decimal;
use flinttrade_core::journal::notes;
use flinttrade_core::journal::review::{
    self, DayPnl, Fill, FillTotals, GroupPnl, Ratio, Side, Summary, YearMonth,
};
use time::{Date, Duration, Month, Weekday};

use crate::en_in;
use crate::engine::{DailyNote, JournalPage, Traded};
use crate::system::Tone;
use crate::words::journal as w;

/// How many instruments the breakdown lists.
pub const TOP_INSTRUMENTS: usize = 8;

/// The tone of an amount: gains good, losses bad, nothing plain.
#[must_use]
pub fn tone(value: Decimal) -> Tone {
    if value > Decimal::ZERO {
        Tone::Good
    } else if value < Decimal::ZERO {
        Tone::Bad
    } else {
        Tone::Plain
    }
}

/// A P&L in rupees with its sign: `+₹1,458.75`, `-₹678.00`, `₹0.00`.
#[must_use]
pub fn pnl(value: Decimal) -> String {
    let text = en_in::rupees(value.abs(), 2);
    if value > Decimal::ZERO {
        format!("+{text}")
    } else if value < Decimal::ZERO {
        format!("-{text}")
    } else {
        text
    }
}

/// A day typed as `YYYY-MM-DD`, when it is a real day.
#[must_use]
pub fn parse_day(text: &str) -> Option<Date> {
    let text = text.trim();
    if !notes::valid_date(text) {
        return None;
    }
    let year = text.get(0..4)?.parse().ok()?;
    let month = Month::try_from(text.get(5..7)?.parse::<u8>().ok()?).ok()?;
    let day = text.get(8..10)?.parse().ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

/// The quick ranges over the From and To boxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// Today, in IST.
    Today,
    /// The last seven days, today included.
    Week,
    /// This month so far.
    Month,
    /// The last ninety days, today included.
    Quarter,
    /// This year so far.
    Year,
}

impl Preset {
    /// Every preset, in the order the screen shows them.
    pub const ALL: [Self; 5] = [
        Self::Today,
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::Year,
    ];

    /// The preset's label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Today => w::TODAY,
            Self::Week => w::WEEK,
            Self::Month => w::MONTH,
            Self::Quarter => w::QUARTER,
            Self::Year => w::YEAR,
        }
    }

    /// The days it covers, ending `today`.
    #[must_use]
    pub fn range(self, today: Date) -> (Date, Date) {
        let start = match self {
            Self::Today => today,
            Self::Week => today.saturating_sub(Duration::days(6)),
            Self::Month => today.replace_day(1).unwrap_or(today),
            Self::Quarter => today.saturating_sub(Duration::days(89)),
            Self::Year => today.replace_ordinal(1).unwrap_or(today),
        };
        (start, today)
    }
}

/// Why the typed range cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeError {
    /// The From box is not a day.
    Start,
    /// The To box is not a day.
    End,
    /// From is after To.
    Reversed,
}

impl RangeError {
    /// The reason, as a sentence.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Start => w::BAD_START,
            Self::End => w::BAD_END,
            Self::Reversed => w::REVERSED,
        }
    }
}

/// The range typed in the From and To boxes.
///
/// # Errors
///
/// [`RangeError`] when a box is not a day or the days are the wrong way
/// round.
pub fn read_range(start: &str, end: &str) -> Result<(Date, Date), RangeError> {
    let start = parse_day(start).ok_or(RangeError::Start)?;
    let end = parse_day(end).ok_or(RangeError::End)?;
    if start > end {
        return Err(RangeError::Reversed);
    }
    Ok((start, end))
}

/// One score tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    /// What it is.
    pub label: &'static str,
    /// The figure.
    pub value: String,
    /// A line under it, when there is one.
    pub detail: Option<String>,
    /// How it looks.
    pub tone: Tone,
}

impl Tile {
    fn new(label: &'static str, value: String, tone: Tone) -> Self {
        Self {
            label,
            value,
            detail: None,
            tone,
        }
    }

    fn with(mut self, detail: String) -> Self {
        self.detail = Some(detail);
        self
    }
}

/// One row of a list of amounts: a strategy, a symbol, a weekday, a month.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The name.
    pub name: String,
    /// The amount, signed.
    pub value: String,
    /// The fills behind it, in words, when counted.
    pub count: Option<String>,
    /// How it looks.
    pub tone: Tone,
    /// The amount, for drawing a bar.
    pub amount: Decimal,
}

impl Row {
    fn group(group: &GroupPnl) -> Self {
        Self {
            name: group.name.clone(),
            value: pnl(group.pnl),
            count: Some(w::fills(group.trades)),
            tone: tone(group.pnl),
            amount: group.pnl,
        }
    }
}

/// The journal for one range: the fills the engine sent and everything the
/// screen shows from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    /// The first day asked for.
    pub start: Date,
    /// The last day asked for.
    pub end: Date,
    /// The fills, oldest first.
    pub fills: Vec<Fill>,
    /// How many fills the range holds; more than `fills` when cut.
    pub total: u64,
    /// Whose fills they are.
    pub kind: Traded,
}

/// `Upstox ••••4821` from the engine's `upstox:<account>`.
fn account_name(selector: &str) -> String {
    let (broker, account) = selector.split_once(':').unwrap_or((selector, ""));
    crate::brokers::account_name(broker, account)
}

impl Journal {
    /// The journal from the engine's answer. No broker says which strategy a
    /// trade came from, so a broker's fills go by their account instead.
    #[must_use]
    pub fn new(page: &JournalPage, kind: Traded, start: Date, end: Date) -> Self {
        Self {
            start,
            end,
            fills: page
                .trades
                .iter()
                .map(|trade| {
                    let mut fill = trade.read();
                    if let (Traded::AtBrokers, Some(account)) = (kind, &trade.account) {
                        fill.strategy = account_name(account);
                    }
                    fill
                })
                .collect(),
            total: page.total,
            kind,
        }
    }

    /// Whether the range holds no fill.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fills.is_empty()
    }

    /// The days asked for, in words: `14 Dec 2026 to 16 Dec 2026`.
    #[must_use]
    pub fn range_words(&self) -> String {
        w::range(&en_in::date(self.start), &en_in::date(self.end))
    }

    /// A note when the engine cut the range, so no score reads as the whole.
    #[must_use]
    pub fn slice_note(&self) -> Option<String> {
        let shown = self.fills.len() as u64;
        (self.total > shown).then(|| w::slice_note(shown, self.total))
    }

    /// The Performance tab.
    #[must_use]
    pub fn performance(&self) -> Performance {
        Performance::new(&self.fills)
    }

    /// The Breakdown tab.
    #[must_use]
    pub fn breakdown(&self) -> Breakdown {
        Breakdown::new(&self.fills)
    }

    /// The Calendar tab: three months ending with `anchor`, `today`
    /// ringed and later days greyed.
    #[must_use]
    pub fn calendar(&self, anchor: YearMonth, today: Date) -> Calendar {
        Calendar::new(&self.fills, anchor, today)
    }

    /// The Fills tab, filtered.
    #[must_use]
    pub fn fill_list(&self, side: SideFilter, search: &str) -> FillList {
        FillList::new(&self.fills, self.kind, side, search)
    }
}

/// The Performance tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Performance {
    /// The score tiles, Net P&L first.
    pub tiles: Vec<Tile>,
    /// Running net P&L after each closed fill, for the equity curve.
    pub equity: Vec<Decimal>,
    /// The current streak and the longest runs.
    pub streaks: Vec<Tile>,
    /// P&L by strategy, largest first.
    pub strategies: Vec<Row>,
    /// Restored fills left out of the scores, in words.
    pub restored: Option<String>,
    /// P&L by month, oldest first.
    pub months: Vec<Row>,
    /// P&L by weekday, Monday to Friday.
    pub weekdays: Vec<Row>,
    /// P&L by symbol, the largest ten.
    pub symbols: Vec<Row>,
    /// Whether any fill was closed: with none, the tab says so.
    pub scored: bool,
}

impl Performance {
    fn new(fills: &[Fill]) -> Self {
        let s = review::summary(fills);
        Self {
            tiles: tiles(&s, uncharged(fills)),
            equity: review::equity(fills),
            streaks: streak_tiles(&s),
            strategies: s.by_strategy.iter().map(Row::group).collect(),
            restored: (s.restored > 0).then(|| w::restored(s.restored)),
            months: review::monthly(fills)
                .into_iter()
                .map(|(month, value)| Row {
                    name: month_words(month),
                    value: pnl(value),
                    count: None,
                    tone: tone(value),
                    amount: value,
                })
                .collect(),
            weekdays: s
                .by_weekday
                .iter()
                .map(|day| Row {
                    name: weekday(day.day).to_owned(),
                    value: pnl(day.pnl),
                    count: Some(w::fills(day.count)),
                    tone: tone(day.pnl),
                    amount: day.pnl,
                })
                .collect(),
            symbols: s.by_symbol.iter().map(Row::group).collect(),
            scored: s.trades > 0,
        }
    }
}

/// How many of `fills` have charges nobody could work out.
fn uncharged<'a>(fills: impl IntoIterator<Item = &'a Fill>) -> usize {
    fills.into_iter().filter(|fill| fill.fees.is_none()).count()
}

fn tiles(s: &Summary, uncharged: usize) -> Vec<Tile> {
    let profit_factor = match s.profit_factor {
        Ratio::Finite(value) => Tile::new(w::PROFIT_FACTOR, en_in::number(value, 2), Tone::Plain),
        Ratio::Infinite => Tile::new(w::PROFIT_FACTOR, w::NO_LOSSES.to_owned(), Tone::Good),
    };
    vec![
        Tile::new(w::NET_PNL, pnl(s.net), tone(s.net)).with(w::gross_and_charges(
            &pnl(s.gross),
            &en_in::rupees(s.charges, 2),
            uncharged,
        )),
        Tile::new(w::TRADES, en_in::quantity(count(s.trades)), Tone::Plain)
            .with(w::won_and_lost(s.wins, s.losses)),
        Tile::new(w::WIN_RATE, en_in::percent(s.win_rate, 1), Tone::Plain),
        profit_factor,
        Tile::new(w::EXPECTANCY, pnl(s.expectancy), tone(s.expectancy))
            .with(w::PER_TRADE.to_owned()),
        Tile::new(w::AVERAGE_WIN, en_in::rupees(s.average_win, 2), Tone::Good),
        Tile::new(
            w::AVERAGE_LOSS,
            en_in::rupees(s.average_loss.abs(), 2),
            Tone::Bad,
        ),
        Tile::new(
            w::REWARD_TO_RISK,
            w::ratio(&en_in::number(s.reward_to_risk, 2)),
            Tone::Plain,
        ),
        Tile::new(w::BEST_TRADE, pnl(s.best), tone(s.best)),
        Tile::new(w::WORST_TRADE, pnl(s.worst), tone(s.worst)),
        Tile::new(
            w::MAX_DRAWDOWN,
            en_in::rupees(s.max_drawdown.abs(), 2),
            if s.max_drawdown.is_zero() {
                Tone::Plain
            } else {
                Tone::Bad
            },
        ),
    ]
}

fn streak_tiles(s: &Summary) -> Vec<Tile> {
    let current = match s.streak {
        Some(streak) if streak.wins => Tile::new(w::STREAK, w::wins(streak.length), Tone::Good),
        Some(streak) => Tile::new(w::STREAK, w::losses(streak.length), Tone::Bad),
        None => Tile::new(w::STREAK, w::NONE.to_owned(), Tone::Plain),
    };
    vec![
        current,
        Tile::new(w::LONGEST_WINS, w::wins(s.longest_wins), Tone::Plain),
        Tile::new(w::LONGEST_LOSSES, w::losses(s.longest_losses), Tone::Plain),
    ]
}

/// `Dec 2026`.
#[must_use]
pub fn month_words(month: YearMonth) -> String {
    format!("{} {}", en_in::month(month.month), month.year)
}

/// The weekday's short name.
#[must_use]
pub const fn weekday(day: Weekday) -> &'static str {
    w::WEEKDAYS[day.number_days_from_monday() as usize]
}

fn count(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The Breakdown tab: per-trade figures the scores leave out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Breakdown {
    /// Average P&L per closed fill, holding time and the green and red days.
    pub tiles: Vec<Tile>,
    /// Holding time: average, median, shortest, longest. Empty when
    /// nothing was measured.
    pub holding: Vec<Tile>,
    /// Win rate by ISO week, oldest first.
    pub weeks: Vec<Row>,
    /// Win rate by month, oldest first.
    pub months: Vec<Row>,
    /// The five best days.
    pub best_days: Vec<Row>,
    /// The five worst days.
    pub worst_days: Vec<Row>,
    /// The instruments with the largest P&L either way.
    pub instruments: Vec<Row>,
    /// Winning fills by multiple of the average loss: label and count.
    /// Empty when there was no loss to measure by.
    pub reward_spread: Vec<(String, usize)>,
}

impl Breakdown {
    fn new(fills: &[Fill]) -> Self {
        let days = review::days(fills);
        // As the terminal's Deep Analytics counted them: a flat day is red.
        let green = days.iter().filter(|d| d.pnl > Decimal::ZERO).count();
        let red = days.len() - green;
        let average = review::average_per_trade(fills);
        let held = review::holding(fills);
        let holding = if held.measured == 0 {
            Vec::new()
        } else {
            vec![
                Tile::new(w::AVERAGE, w::held(held.average), Tone::Plain)
                    .with(w::positions(held.measured)),
                Tile::new(w::MEDIAN, w::held(held.median), Tone::Plain),
                Tile::new(w::SHORTEST, w::held(held.shortest), Tone::Plain),
                Tile::new(w::LONGEST, w::held(held.longest), Tone::Plain),
            ]
        };
        let rate_row = |name: String, wins: usize, losses: usize, rate: Decimal| Row {
            name,
            value: en_in::percent(rate, 1),
            count: Some(w::won_and_lost(wins, losses)),
            tone: if rate >= Decimal::from(50) {
                Tone::Good
            } else {
                Tone::Bad
            },
            amount: rate,
        };
        Self {
            tiles: vec![
                Tile::new(w::AVERAGE_PER_TRADE, pnl(average), tone(average)),
                Tile::new(
                    w::TRADING_DAYS,
                    en_in::quantity(count(days.len())),
                    Tone::Plain,
                ),
                Tile::new(w::GREEN_DAYS, en_in::quantity(count(green)), Tone::Good),
                Tile::new(w::RED_DAYS, en_in::quantity(count(red)), Tone::Bad),
            ],
            holding,
            weeks: review::weekly_win_rate(fills)
                .into_iter()
                .map(|r| rate_row(w::week(r.period.0, r.period.1), r.wins, r.losses, r.rate))
                .collect(),
            months: review::monthly_win_rate(fills)
                .into_iter()
                .map(|r| rate_row(month_words(r.period), r.wins, r.losses, r.rate))
                .collect(),
            best_days: review::best_days(&days, review::TOP_DAYS)
                .iter()
                .map(day_row)
                .collect(),
            worst_days: review::worst_days(&days, review::TOP_DAYS)
                .iter()
                .map(day_row)
                .collect(),
            instruments: review::instruments(fills)
                .iter()
                .take(TOP_INSTRUMENTS)
                .map(Row::group)
                .collect(),
            reward_spread: {
                let counts = review::reward_spread(fills);
                review::REWARD_EDGES
                    .iter()
                    .zip(counts)
                    .map(|(&(low, high), n)| (w::reward_bucket(low, high), n))
                    .collect()
            },
        }
    }
}

fn day_row(day: &DayPnl) -> Row {
    Row {
        name: en_in::date(day.date),
        value: pnl(day.pnl),
        count: Some(w::fills(day.trades)),
        tone: tone(day.pnl),
        amount: day.pnl,
    }
}

/// How strongly a calendar day is shaded, by its share of the largest day
/// either way in the three months.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    /// No closed fill, or a flat day.
    None,
    /// Up to 40% of the largest day.
    Light,
    /// Over 40%.
    Mid,
    /// Over 75%.
    Strong,
}

impl Shade {
    fn of(value: Decimal, largest: Decimal) -> Self {
        if value.is_zero() || largest.is_zero() {
            return Self::None;
        }
        let share = value.abs() / largest;
        if share > Decimal::new(75, 2) {
            Self::Strong
        } else if share > Decimal::new(40, 2) {
            Self::Mid
        } else {
            Self::Light
        }
    }
}

/// One day on the calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The day.
    pub date: Date,
    /// The day of the month.
    pub day: u8,
    /// The net P&L, when the day had a closed fill.
    pub value: Option<String>,
    /// Gain, loss or neither.
    pub tone: Tone,
    /// How strongly it is shaded.
    pub shade: Shade,
    /// Today, in IST.
    pub today: bool,
    /// After today: greyed.
    pub future: bool,
    /// The line shown when the pointer rests on it.
    pub detail: String,
}

/// One month on the calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthGrid {
    /// `Dec 2026`.
    pub title: String,
    /// The month's net P&L.
    pub total: String,
    /// How the total looks.
    pub tone: Tone,
    /// Weeks, Monday first; `None` pads the first and last week.
    pub weeks: Vec<[Option<Cell>; 7]>,
}

/// The Calendar tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calendar {
    /// Trading days, green days, red days and the net, over the three
    /// months.
    pub summary: Vec<Tile>,
    /// The three months, oldest first.
    pub months: Vec<MonthGrid>,
}

impl Calendar {
    fn new(fills: &[Fill], anchor: YearMonth, today: Date) -> Self {
        let quarter = review::quarter_ending(anchor);
        let first = quarter[0].first();
        let last = quarter[2].last();
        let days: Vec<DayPnl> = review::days(fills)
            .into_iter()
            .filter(|d| first.is_some_and(|f| d.date >= f) && last.is_some_and(|l| d.date <= l))
            .collect();
        let largest = days
            .iter()
            .map(|d| d.pnl.abs())
            .max()
            .unwrap_or(Decimal::ZERO);
        let green = days.iter().filter(|d| d.pnl > Decimal::ZERO).count();
        let red = days.iter().filter(|d| d.pnl < Decimal::ZERO).count();
        let net = days
            .iter()
            .fold(Decimal::ZERO, |sum, d| sum.saturating_add(d.pnl));
        // As the terminal's Calendar counted them: a flat day is no trading
        // day, and neither green nor red.
        let traded = days.iter().filter(|d| !d.pnl.is_zero()).count();
        let summary = vec![
            Tile::new(w::TRADING_DAYS, en_in::quantity(count(traded)), Tone::Plain),
            Tile::new(w::GREEN_DAYS, en_in::quantity(count(green)), Tone::Good),
            Tile::new(w::RED_DAYS, en_in::quantity(count(red)), Tone::Bad),
            Tile::new(w::NET_PNL, pnl(net), tone(net)),
        ];
        let months = quarter
            .iter()
            .map(|&month| month_grid(month, &days, largest, today))
            .collect();
        Self { summary, months }
    }
}

fn month_grid(month: YearMonth, days: &[DayPnl], largest: Decimal, today: Date) -> MonthGrid {
    let (Some(first), Some(last)) = (month.first(), month.last()) else {
        return MonthGrid {
            title: month_words(month),
            total: pnl(Decimal::ZERO),
            tone: Tone::Plain,
            weeks: Vec::new(),
        };
    };
    let mut cells: Vec<Option<Cell>> =
        vec![None; usize::from(first.weekday().number_days_from_monday())];
    let mut total = Decimal::ZERO;
    let mut date = first;
    loop {
        let found = days.iter().find(|d| d.date == date);
        if let Some(day) = found {
            total = total.saturating_add(day.pnl);
        }
        cells.push(Some(Cell {
            date,
            day: date.day(),
            value: found.map(|d| pnl(d.pnl)),
            tone: found.map_or(Tone::Plain, |d| tone(d.pnl)),
            shade: found.map_or(Shade::None, |d| Shade::of(d.pnl, largest)),
            today: date == today,
            future: date > today,
            detail: found.map_or_else(
                || w::no_trades_on(&en_in::date(date)),
                |d| w::day_detail(&en_in::date(date), &pnl(d.pnl), d.trades),
            ),
        }));
        if date >= last {
            break;
        }
        let Some(next) = date.next_day() else { break };
        date = next;
    }
    while !cells.len().is_multiple_of(7) {
        cells.push(None);
    }
    let weeks = cells
        .chunks(7)
        .map(|week| std::array::from_fn(|i| week[i].clone()))
        .collect();
    MonthGrid {
        title: month_words(month),
        total: pnl(total),
        tone: tone(total),
        weeks,
    }
}

/// Which side the Fills tab lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideFilter {
    /// Both.
    #[default]
    All,
    /// Buys only.
    Buy,
    /// Sells only.
    Sell,
}

impl SideFilter {
    /// Every filter, in the order the screen shows them.
    pub const ALL: [Self; 3] = [Self::All, Self::Buy, Self::Sell];

    fn keeps(self, side: Side) -> bool {
        match self {
            Self::All => true,
            Self::Buy => side == Side::Buy,
            Self::Sell => side == Side::Sell,
        }
    }
}

/// One fill in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillRow {
    /// `16 Dec 2026, 10:26 IST`, or "No time".
    pub time: String,
    /// The symbol.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// Buy or Sell.
    pub side: &'static str,
    /// Buys good, sells bad, as the order ticket colours them.
    pub side_tone: Tone,
    /// Units.
    pub quantity: String,
    /// The fill price.
    pub price: String,
    /// Price times units.
    pub value: String,
    /// The realised P&L, on a closing fill.
    pub pnl: Option<String>,
    /// How the P&L looks.
    pub pnl_tone: Tone,
    /// Charges, when recorded.
    pub fees: Option<String>,
    /// The strategy.
    pub strategy: String,
}

/// The Fills tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillList {
    /// The filter chips: filter, label and how many fills each keeps.
    pub filters: Vec<(SideFilter, String)>,
    /// The fills kept, newest first.
    pub rows: Vec<FillRow>,
    /// The footer: fills, realised P&L and charges of the rows shown.
    pub footer: String,
    /// The rows shown as CSV, for the clipboard.
    pub csv: String,
}

impl FillList {
    fn new(fills: &[Fill], kind: Traded, side: SideFilter, search: &str) -> Self {
        let search = search.trim().to_uppercase();
        let matching: Vec<&Fill> = review::newest_first(fills)
            .into_iter()
            .filter(|f| search.is_empty() || f.symbol.contains(&search))
            .collect();
        let filters = SideFilter::ALL
            .iter()
            .map(|&filter| {
                let n = matching.iter().filter(|f| filter.keeps(f.side)).count();
                (filter, w::filter_label(filter_word(filter), n))
            })
            .collect();
        let kept: Vec<&Fill> = matching
            .into_iter()
            .filter(|f| side.keeps(f.side))
            .collect();
        let totals = review::fill_totals(kept.iter().copied());
        Self {
            filters,
            rows: kept.iter().map(|f| fill_row(f)).collect(),
            footer: footer(&totals, uncharged(kept.iter().copied())),
            csv: csv(&kept, kind),
        }
    }
}

const fn filter_word(filter: SideFilter) -> &'static str {
    match filter {
        SideFilter::All => w::ALL,
        SideFilter::Buy => w::BUY,
        SideFilter::Sell => w::SELL,
    }
}

const fn side_word(side: Side) -> &'static str {
    match side {
        Side::Buy => w::BUY,
        Side::Sell => w::SELL,
    }
}

fn fill_row(fill: &Fill) -> FillRow {
    let closed = fill.closed_pnl();
    FillRow {
        time: fill
            .at
            .map_or_else(|| w::NO_TIME.to_owned(), en_in::date_time),
        symbol: fill.symbol.clone(),
        exchange: fill.exchange.clone(),
        side: side_word(fill.side),
        side_tone: match fill.side {
            Side::Buy => Tone::Good,
            Side::Sell => Tone::Bad,
        },
        quantity: en_in::quantity(fill.quantity),
        price: en_in::number(fill.price, 2),
        value: en_in::rupees(fill.value(), 2),
        pnl: closed.map(pnl),
        pnl_tone: closed.map_or(Tone::Plain, tone),
        fees: fill.fees.map(|f| en_in::rupees(f, 2)),
        strategy: fill.strategy.clone(),
    }
}

fn footer(totals: &FillTotals, uncharged: usize) -> String {
    w::footer(
        totals.fills,
        &pnl(totals.realised),
        totals.charges.map(|c| en_in::rupees(c, 2)).as_deref(),
        uncharged,
    )
}

/// The fills as CSV, newest first: IST times, plain numbers, one fill a
/// line, as a spreadsheet reads them.
fn csv(fills: &[&Fill], kind: Traded) -> String {
    let mut out = w::csv_header(kind);
    out.push('\n');
    for fill in fills {
        let time = fill.at.map_or_else(String::new, |at| {
            format!(
                "{} {}",
                crate::engine::route::iso_date(at.date()),
                en_in::time(at.time())
            )
        });
        let plain =
            |value: Option<Decimal>| value.map_or_else(String::new, |v| v.normalize().to_string());
        let fields = [
            time,
            review::csv_field(&fill.symbol),
            review::csv_field(&fill.exchange),
            side_word(fill.side).to_owned(),
            fill.quantity.to_string(),
            plain(Some(fill.price)),
            plain(Some(fill.value())),
            plain(fill.closed_pnl()),
            plain(fill.fees),
            review::csv_field(&fill.strategy),
        ];
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

/// Where the day's note stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteState {
    /// Being read.
    Reading,
    /// Read, and unchanged since.
    Saved,
    /// Changed, waiting for the pause before it is saved.
    Unsaved,
    /// On its way to the engine.
    Saving,
    /// The engine did not take it; the text stays.
    Failed,
    /// Too long to save.
    TooLong,
    /// It could not be read, so it cannot be changed.
    Locked,
}

/// The day's note, as the Notes tab shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteView {
    /// `Notes for 16 Dec 2026`.
    pub title: String,
    /// Where the note stands, in words.
    pub state: String,
    /// How that looks.
    pub tone: Tone,
    /// `12 words`.
    pub words: String,
    /// Whether the text can be changed.
    pub editable: bool,
}

/// The Notes tab's words for the note of `day`.
#[must_use]
pub fn note_view(
    day: Date,
    content: &str,
    state: NoteState,
    saved: Option<&DailyNote>,
) -> NoteView {
    let saved_at = saved
        .and_then(|note| note.updated_at.as_deref())
        .and_then(crate::system::engine_time);
    let (state_words, tone) = match state {
        NoteState::Reading => (w::READING_NOTE.to_owned(), Tone::Plain),
        NoteState::Saved => (
            saved_at.map_or_else(
                || w::NO_NOTE_YET.to_owned(),
                |at| w::saved_at(&en_in::clock(at)),
            ),
            Tone::Plain,
        ),
        NoteState::Unsaved => (w::UNSAVED.to_owned(), Tone::Warn),
        NoteState::Saving => (w::SAVING.to_owned(), Tone::Plain),
        NoteState::Failed => (w::SAVE_FAILED.to_owned(), Tone::Bad),
        NoteState::TooLong => (w::NOTE_TOO_LONG.to_owned(), Tone::Bad),
        NoteState::Locked => (w::NOTE_LOCKED.to_owned(), Tone::Bad),
    };
    NoteView {
        title: w::notes_for(&en_in::date(day)),
        state: state_words,
        tone,
        words: w::word_count(notes::word_count(content)),
        editable: !matches!(state, NoteState::Reading | NoteState::Locked),
    }
}

/// Whether the note can be sent as it is.
#[must_use]
pub fn note_fits(content: &str) -> bool {
    notes::content_fits(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::JournalFill;
    use time::macros::date;

    #[test]
    fn a_brokers_trades_go_by_their_account() {
        let fill = |action: &str, price: i64, pnl: Option<i64>| JournalFill {
            timestamp: "2026-12-16T04:56:40".to_owned(),
            orderid: None,
            symbol: "SBIN".to_owned(),
            exchange: "NSE".to_owned(),
            action: action.to_owned(),
            quantity: 10,
            price: price.into(),
            product: None,
            strategy: None,
            entry_price: None,
            exit_price: None,
            pnl: pnl.map(Into::into),
            slippage: None,
            fees: None,
            mode: Some("live".to_owned()),
            account: Some("kotakneo:SAMPLE4821".to_owned()),
        };
        let page = JournalPage {
            trades: vec![fill("BUY", 800, None), fill("SELL", 810, Some(100))],
            total: 2,
        };
        assert!(page.is_of(Traded::AtBrokers));
        assert!(!page.is_of(Traded::Practice));
        let day = date!(2026 - 12 - 16);
        let journal = Journal::new(&page, Traded::AtBrokers, day, day);
        assert_eq!(
            journal.performance().strategies[0].name,
            "Kotak Neo ••••4821"
        );
        let list = journal.fill_list(SideFilter::All, "");
        assert_eq!(list.rows[0].strategy, "Kotak Neo ••••4821");
        let mut lines = list.csv.lines();
        assert!(lines.next().is_some_and(|head| head.ends_with(",Account")));
        assert!(lines.any(|line| line.ends_with(",100,,Kotak Neo ••••4821")));

        // An engine that does not know the brokers' trades sends others.
        let mut other = page.clone();
        other.trades[0].mode = None;
        assert!(!other.is_of(Traded::AtBrokers));
    }

    #[test]
    fn days_are_read_only_when_real() {
        assert_eq!(parse_day("2026-12-16"), Some(date!(2026 - 12 - 16)));
        assert_eq!(parse_day(" 2026-12-16 "), Some(date!(2026 - 12 - 16)));
        assert_eq!(parse_day("2026-02-30"), None);
        assert_eq!(parse_day("16-12-2026"), None);
        assert_eq!(parse_day(""), None);
        assert_eq!(
            read_range("2026-12-16", "2026-12-14"),
            Err(RangeError::Reversed)
        );
        assert_eq!(read_range("x", "2026-12-14"), Err(RangeError::Start));
        assert_eq!(read_range("2026-12-14", "x"), Err(RangeError::End));
    }

    #[test]
    fn presets_end_today() {
        let today = date!(2026 - 12 - 16);
        assert_eq!(Preset::Today.range(today), (today, today));
        assert_eq!(Preset::Week.range(today).0, date!(2026 - 12 - 10));
        assert_eq!(Preset::Month.range(today).0, date!(2026 - 12 - 01));
        assert_eq!(Preset::Quarter.range(today).0, date!(2026 - 09 - 18));
        assert_eq!(Preset::Year.range(today).0, date!(2026 - 01 - 01));
    }

    #[test]
    fn amounts_carry_their_sign_before_the_rupee() {
        assert_eq!(pnl(Decimal::new(145_875, 2)), "+₹1,458.75");
        assert_eq!(pnl(Decimal::new(-678, 0)), "-₹678.00");
        assert_eq!(pnl(Decimal::ZERO), "₹0.00");
        assert_eq!(tone(Decimal::new(-1, 0)), Tone::Bad);
    }

    #[test]
    fn shading_follows_the_share_of_the_largest_day() {
        let largest = Decimal::from(100);
        assert_eq!(Shade::of(Decimal::from(80), largest), Shade::Strong);
        assert_eq!(Shade::of(Decimal::from(-75), largest), Shade::Mid);
        assert_eq!(Shade::of(Decimal::from(40), largest), Shade::Light);
        assert_eq!(Shade::of(Decimal::ZERO, largest), Shade::None);
    }

    #[test]
    fn an_unread_note_cannot_be_changed() {
        let day = date!(2026 - 12 - 16);
        let locked = note_view(day, "", NoteState::Locked, None);
        assert!(!locked.editable);
        let fresh = note_view(day, "two words", NoteState::Saved, None);
        assert!(fresh.editable);
        assert_eq!(fresh.words, "2 words");
        assert_eq!(fresh.title, "Notes for 16 Dec 2026");
    }
}
