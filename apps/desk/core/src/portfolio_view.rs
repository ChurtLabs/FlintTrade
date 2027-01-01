//! What the Portfolio widget shows: a real broker account's holdings,
//! positions, margin and pledged holdings, as the desk last read them
//! ([`crate::engine::client::Client::portfolio`]), worded and formatted.
//!
//! Read only: nothing here places an order. A figure the broker leaves out
//! reads as not given, never as zero, and a holding without a price is left
//! out of the totals and counted under them.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{
    brokers::{AccountRow, Brokers},
    en_in,
    engine::{AccountFunds, AccountHolding, AccountList, AccountPosition, FundedShares, MtfLoans},
    words::{kept_stops, portfolio as w, practice},
};
use rust_decimal::prelude::ToPrimitive;

use crate::engine::client::{AccountHeld, AccountId, Held, Part, PortfolioSnapshot, account_shown};

/// The falls the margin tab works out, in percent.
const FALLS: [i64; 4] = [5, 10, 20, 30];

/// The widget's views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// The shares held.
    #[default]
    Holdings,
    /// The positions at the broker.
    Positions,
    /// The money for trading, and what a fall would take from it.
    Margin,
    /// The holdings pledged for margin.
    Pledged,
    /// The shares bought partly with the broker's money.
    Funded,
    /// The shares the broker lends money to buy, where it says so.
    Fundable,
}

impl Tab {
    /// The views, in order.
    pub const ALL: [Self; 6] = [
        Self::Holdings,
        Self::Positions,
        Self::Margin,
        Self::Pledged,
        Self::Funded,
        Self::Fundable,
    ];
}

/// The colour of a figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    /// Main text.
    #[default]
    Plain,
    /// Secondary text: a figure that is not given.
    Quiet,
    /// A profit.
    Up,
    /// A loss.
    Down,
}

/// A figure and its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Figure {
    /// The label.
    pub label: String,
    /// The figure.
    pub value: String,
    /// Its colour.
    pub tone: Tone,
}

/// One cell of the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// The text.
    pub text: String,
    /// Its colour.
    pub tone: Tone,
    /// A quiet line under it.
    pub note: Option<String>,
    /// It is a button, posting this id.
    pub press: Option<String>,
}

/// The rows, or what shows in their place.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    /// A table: each column's title and least width, and the rows. The
    /// first column holds words, the rest figures.
    Table {
        /// The columns.
        columns: Vec<(&'static str, f32)>,
        /// The rows.
        rows: Vec<Vec<Cell>>,
    },
    /// A heading and what to do about it.
    Empty {
        /// The heading.
        heading: String,
        /// What to do.
        detail: String,
    },
    /// One quiet line.
    Note(String),
}

impl Body {
    pub(crate) fn empty(heading: impl Into<String>, detail: &str) -> Self {
        Self::Empty {
            heading: heading.into(),
            detail: detail.to_owned(),
        }
    }
}

/// One view of the widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// The large figure and those it is made of.
    pub summary: Option<(Figure, Vec<Figure>)>,
    /// The rows.
    pub body: Body,
    /// The note at the foot.
    pub foot: Option<String>,
}

impl Sheet {
    pub(crate) const fn only(body: Body) -> Self {
        Self {
            summary: None,
            body,
            foot: None,
        }
    }
}

/// The widget as a whole.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The accounts to choose from: each one's words, and whether it is the
    /// one shown.
    pub accounts: Vec<(String, bool)>,
    /// The views' names, with how many rows each holds; empty when there is
    /// nothing to switch between.
    pub tabs: Vec<String>,
    /// When it was read.
    pub read_at: Option<String>,
    /// The view shown.
    pub sheet: Sheet,
}

/// The account at `index` of the list [`View::accounts`] was made from.
#[must_use]
pub fn account_at(read: &PortfolioSnapshot, index: usize) -> Option<AccountId> {
    let account = read.accounts.read()?.accounts.get(index)?;
    Some(AccountId {
        adapter: account.adapter_id.clone(),
        account: account.account_id.clone(),
    })
}

/// The widget from what was read, at `tab`, with `picked` the account the
/// person chose.
#[must_use]
pub fn view(read: Option<&PortfolioSnapshot>, picked: Option<&AccountId>, tab: Tab) -> View {
    let bare = |body| View {
        accounts: Vec::new(),
        tabs: Vec::new(),
        read_at: None,
        sheet: Sheet::only(body),
    };
    let Some(read) = read else {
        return bare(Body::Note(w::READING.to_owned()));
    };
    let accounts = match &read.accounts {
        Part::Read(list) => list,
        Part::NotAllowed => return bare(Body::empty(w::NOT_ALLOWED, w::NOT_ALLOWED_DETAIL)),
        Part::NotOpen => return bare(Body::empty(w::VAULT_CLOSED, w::VAULT_CLOSED_DETAIL)),
    };
    let Some(shown) = account_shown(accounts, picked) else {
        return bare(Body::empty(w::NO_ACCOUNT, w::NO_ACCOUNT_DETAIL));
    };
    let rows = Brokers {
        catalogue: read.catalogue.read(),
        accounts: Some(accounts),
        ..Brokers::default()
    }
    .account_rows();
    let broker = rows
        .iter()
        .zip(&accounts.accounts)
        .find(|(_, a)| std::ptr::eq(*a, shown))
        .map(|(row, _)| row.broker.clone())
        .unwrap_or_default();
    let picks = rows
        .iter()
        .zip(&accounts.accounts)
        .map(|(row, a)| (account_words(row), std::ptr::eq(a, shown)))
        .collect();
    let held = read
        .held
        .as_ref()
        .filter(|h| h.id.adapter == shown.adapter_id && h.id.account == shown.account_id);
    let Some(held) = held else {
        // Signed out, or picked a moment ago and not read yet.
        let body = if shown.has_session == Some(true) {
            Body::Note(w::READING.to_owned())
        } else {
            Body::empty(w::sign_in(&broker), w::SIGN_IN_DETAIL)
        };
        return View {
            accounts: picks,
            ..bare(body)
        };
    };
    let sheet = match tab {
        Tab::Holdings => part(&held.holdings, &broker, holdings),
        Tab::Positions => part(&held.positions, &broker, positions),
        Tab::Margin => part(&held.funds, &broker, margin),
        Tab::Pledged => part(&held.holdings, &broker, |list| {
            pledged(list, held.funds.read())
        }),
        Tab::Funded => match &held.loans {
            Some(read) => part(read, &broker, loans),
            None => part(&held.positions, &broker, |_| {
                Sheet::only(Body::empty(
                    w::NO_FUNDED,
                    if held.id.adapter == "groww" {
                        w::FUNDED_NOT_SHOWN
                    } else {
                        w::NO_FUNDED_DETAIL
                    },
                ))
            }),
        },
        // The list is read by itself: [`fundable`].
        Tab::Fundable => Sheet::only(Body::Note(w::READING.to_owned())),
    };
    View {
        accounts: picks,
        tabs: tabs(held),
        read_at: Some(read_at(read.read_at)),
        sheet,
    }
}

/// `Upstox ••4821`, or the name given to the account before its id.
fn account_words(row: &AccountRow) -> String {
    format!("{} {}", row.title, row.id)
}

pub(crate) fn read_at(at: IstDateTime) -> String {
    practice::read_at(&format!("{} IST", en_in::time(at.time())))
}

fn tabs(held: &AccountHeld) -> Vec<String> {
    let (holdings, positions) = (&held.holdings, &held.positions);
    let named = |name: &str, count: Option<usize>| {
        count
            .filter(|n| *n > 0)
            .map_or_else(|| name.to_owned(), |n| w::counted(name, n))
    };
    Tab::ALL
        .iter()
        .filter(|tab| **tab != Tab::Fundable || lists_funded(&held.id))
        .map(|tab| match tab {
            Tab::Fundable => w::FUNDABLE.to_owned(),
            Tab::Holdings => named(w::HOLDINGS, holdings.read().map(|l| l.rows.len())),
            Tab::Positions => named(w::POSITIONS, positions.read().map(|l| l.rows.len())),
            Tab::Margin => w::MARGIN.to_owned(),
            Tab::Pledged => named(
                w::PLEDGED,
                holdings
                    .read()
                    .map(|l| l.rows.iter().filter(|h| is_pledged(h)).count()),
            ),
            Tab::Funded => named(
                w::FUNDED,
                positions
                    .read()
                    .map(|l| l.rows.iter().filter(|p| p.is_funded()).count()),
            ),
        })
        .collect()
}

/// Whether the broker of `id` says which shares it lends on.
#[must_use]
pub fn lists_funded(id: &AccountId) -> bool {
    id.adapter == "upstox"
}

/// The account shown, when its [`Tab::Fundable`] can be.
#[must_use]
pub fn listed_account(read: &PortfolioSnapshot) -> Option<&AccountId> {
    let id = &read.held.as_ref()?.id;
    lists_funded(id).then_some(id)
}

/// The shares the broker lends money to buy whose code holds `find`, with
/// how many of each are in `held`.
#[must_use]
pub fn fundable(told: &Held<FundedShares>, held: &AccountHeld, find: &str) -> Sheet {
    let list = match told {
        Held::Read(list) => list,
        Held::NoAnswer => {
            return Sheet::only(Body::empty(w::FUNDABLE_LATER, w::FUNDABLE_LATER_DETAIL));
        }
        other => return part(other, "", |_| Sheet::only(Body::Note(String::new()))),
    };
    // A share on two exchanges is one row.
    let mut shares: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for one in &list.shares {
        let exchanges = shares.entry(&one.symbol).or_default();
        if !exchanges.contains(&one.exchange.as_str()) {
            exchanges.push(&one.exchange);
        }
    }
    let count = shares.len();
    let find = find.trim().to_uppercase();
    let mine = |symbol: &str| {
        let rows = &held.holdings.read()?.rows;
        let row = rows.iter().find(|row| row.symbol == symbol)?;
        Some(quantity(row.quantity))
    };
    let rows: Vec<Vec<Cell>> = shares
        .into_iter()
        .filter(|(symbol, _)| symbol.contains(&find))
        .map(|(symbol, mut exchanges)| {
            exchanges.sort_unstable_by(|a, b| b.cmp(a));
            [
                symbol.to_owned(),
                exchanges.join(", "),
                mine(symbol).unwrap_or_default(),
            ]
            .map(|text| Cell {
                text,
                ..Cell::default()
            })
            .to_vec()
        })
        .collect();
    Sheet {
        summary: Some((
            Figure {
                label: w::FUNDABLE_COUNT.to_owned(),
                value: en_in::number(Decimal::from(count), 0),
                tone: Tone::Plain,
            },
            Vec::new(),
        )),
        body: if rows.is_empty() {
            Body::empty(w::FUNDABLE_NONE, w::FUNDABLE_NONE_DETAIL)
        } else {
            Body::Table {
                columns: vec![(w::SHARE, 120.0), (w::EXCHANGE, 90.0), (w::YOU_HOLD, 80.0)],
                rows,
            }
        },
        foot: Some(w::FUNDABLE_NOTE.to_owned()),
    }
}

/// `read` through `show`, or why the broker gave nothing.
fn part<T>(read: &Held<T>, broker: &str, show: impl FnOnce(&T) -> Sheet) -> Sheet {
    Sheet::only(match read {
        Held::Read(value) => return show(value),
        Held::SignInNeeded => Body::empty(w::sign_in(broker), w::SIGN_IN_DETAIL),
        Held::Closed => Body::empty(w::closed(broker), w::CLOSED_DETAIL),
        Held::Unsupported => Body::empty(w::unsupported(broker), w::UNSUPPORTED_DETAIL),
        Held::NotAllowed => Body::empty(w::NOT_ALLOWED, w::NOT_ALLOWED_DETAIL),
        Held::NoAnswer => Body::empty(w::no_answer(broker), w::NO_ANSWER_DETAIL),
    })
}

/// An amount in the account's currency: rupees when it names none.
fn money(value: Decimal, currency: Option<&str>) -> String {
    match currency {
        None | Some("INR") => en_in::rupees(value, 2),
        Some(code) => format!("{code} {}", en_in::number(value, 2)),
    }
}

fn plain(label: &str, value: Option<Decimal>, currency: Option<&str>) -> Figure {
    Figure {
        label: label.to_owned(),
        value: value.map_or_else(|| w::NOT_GIVEN.to_owned(), |v| money(v, currency)),
        tone: if value.is_some() {
            Tone::Plain
        } else {
            Tone::Quiet
        },
    }
}

fn move_tone(value: Decimal) -> Tone {
    let shown = value.round_dp(2);
    if shown.is_zero() {
        Tone::Plain
    } else if shown.is_sign_positive() {
        Tone::Up
    } else {
        Tone::Down
    }
}

/// `+₹1,234.50`: a profit or a loss with its sign.
fn signed(value: Decimal, currency: Option<&str>) -> String {
    let sign = if move_tone(value) == Tone::Up {
        "+"
    } else {
        ""
    };
    format!("{sign}{}", money(value, currency))
}

/// `+2.41%` of `base`.
fn part_of(value: Decimal, base: Decimal) -> Option<String> {
    let percent = percent_of(value, base)?;
    Some(format!("{}%", en_in::signed(percent, 2)))
}

fn percent_of(value: Decimal, base: Decimal) -> Option<Decimal> {
    if base <= Decimal::ZERO {
        return None;
    }
    value.checked_mul(Decimal::ONE_HUNDRED)?.checked_div(base)
}

fn pnl_figure(
    label: &str,
    value: Option<Decimal>,
    base: Option<Decimal>,
    currency: Option<&str>,
) -> Figure {
    let Some(value) = value else {
        return plain(label, None, currency);
    };
    let words = signed(value, currency);
    Figure {
        label: label.to_owned(),
        value: match base.and_then(|base| part_of(value, base)) {
            Some(percent) => format!("{words} ({percent})"),
            None => words,
        },
        tone: move_tone(value),
    }
}

pub(crate) fn amount(value: Option<Decimal>) -> Cell {
    figure(value, 2)
}

/// A price on `exchange`, with the decimals its prices have there.
pub(crate) fn price_on(exchange: &str, value: Option<Decimal>) -> Cell {
    figure(value, en_in::places_on(exchange))
}

fn figure(value: Option<Decimal>, places: u32) -> Cell {
    match value {
        Some(v) => Cell {
            text: en_in::number(v, places),
            ..Cell::default()
        },
        None => not_given(),
    }
}

fn not_given() -> Cell {
    Cell {
        text: w::NOT_GIVEN.to_owned(),
        tone: Tone::Quiet,
        note: None,
        press: None,
    }
}

fn move_cell(value: Option<Decimal>, note: Option<String>) -> Cell {
    match value {
        Some(v) => Cell {
            text: en_in::signed(v, 2),
            tone: move_tone(v),
            note,
            press: None,
        },
        None => not_given(),
    }
}

/// A quantity: whole for shares, with its decimals where there are any.
pub(crate) fn quantity(value: Decimal) -> String {
    match (value.fract().is_zero(), value.to_i64()) {
        (true, Some(whole)) => en_in::quantity(whole),
        _ => en_in::number(value, value.normalize().scale()),
    }
}

fn is_pledged(holding: &AccountHolding) -> bool {
    holding.pledged > Decimal::ZERO
}

/// The sum, while every step fits.
fn sum(values: impl IntoIterator<Item = Decimal>) -> Option<Decimal> {
    values
        .into_iter()
        .try_fold(Decimal::ZERO, |total, v| total.checked_add(v))
}

/// A holding with the figures worked out from it.
struct Priced<'a> {
    row: &'a AccountHolding,
    value: Option<Decimal>,
    invested: Option<Decimal>,
    pnl: Option<Decimal>,
    today: Option<Decimal>,
}

impl<'a> Priced<'a> {
    fn of(row: &'a AccountHolding) -> Self {
        let times = |price: Option<Decimal>| price.and_then(|p| p.checked_mul(row.quantity));
        let (value, invested) = (times(row.last_price), times(row.average_price));
        Self {
            row,
            value,
            invested,
            pnl: match (value, invested) {
                (Some(now), Some(cost)) => now.checked_sub(cost),
                _ => row.pnl,
            },
            today: match (value, times(row.close_price)) {
                (Some(now), Some(close)) => now.checked_sub(close),
                _ => None,
            },
        }
    }
}

/// The holdings, the largest first, under what they are worth.
fn holdings(list: &AccountList<AccountHolding>) -> Sheet {
    let foot = |left_out: usize| {
        let mut words = Vec::new();
        if left_out > 0 {
            words.push(w::not_in_totals(left_out));
        }
        if !list.unread.is_empty() {
            words.push(w::unread(list.unread.len()));
        }
        (!words.is_empty()).then(|| words.join(" "))
    };
    if list.rows.is_empty() {
        return Sheet {
            foot: foot(0),
            ..Sheet::only(Body::empty(w::NO_HOLDINGS, w::NO_HOLDINGS_DETAIL))
        };
    }
    let mut rows: Vec<Priced<'_>> = list.rows.iter().map(Priced::of).collect();
    rows.sort_by(|a, b| {
        b.value
            .cmp(&a.value)
            .then_with(|| a.row.symbol.cmp(&b.row.symbol))
    });
    // The totals are of the holdings with a price and a cost, so the profit
    // is always the value less the cost beside it.
    let whole: Vec<(&Priced<'_>, Decimal, Decimal)> = rows
        .iter()
        .filter_map(|r| Some((r, r.value?, r.invested?)))
        .collect();
    let total = (!whole.is_empty())
        .then(|| sum(whole.iter().map(|(_, value, _)| *value)))
        .flatten();
    let invested = total.and_then(|_| sum(whole.iter().map(|(_, _, cost)| *cost)));
    let pnl = total.zip(invested).and_then(|(t, i)| t.checked_sub(i));
    let today = total.and_then(|_| {
        let moves: Option<Vec<Decimal>> = whole.iter().map(|(r, _, _)| r.today).collect();
        sum(moves?)
    });
    let before = total.zip(today).and_then(|(t, d)| t.checked_sub(d));
    let left_out = rows.len() - whole.len();
    let table = rows
        .iter()
        .map(|r| {
            let marks: Vec<String> = [
                (r.row.pledged, w::pledged as fn(&str) -> String),
                (r.row.awaiting_delivery, w::on_the_way),
            ]
            .into_iter()
            .filter(|(count, _)| *count > Decimal::ZERO)
            .map(|(count, words)| words(&quantity(count)))
            .collect();
            vec![
                Cell {
                    text: r.row.symbol.clone(),
                    tone: Tone::Plain,
                    note: Some(if marks.is_empty() {
                        r.row.exchange.clone()
                    } else {
                        marks.join(", ")
                    }),
                    press: None,
                },
                Cell {
                    text: quantity(r.row.quantity),
                    ..Cell::default()
                },
                amount(r.row.average_price),
                Cell {
                    note: r
                        .today
                        .zip(r.value)
                        .and_then(|(today, value)| part_of(today, value.checked_sub(today)?)),
                    ..amount(r.row.last_price)
                },
                Cell {
                    note: r
                        .value
                        .zip(total)
                        .filter(|_| r.invested.is_some())
                        .and_then(|(value, total)| percent_of(value, total))
                        .map(|part| w::of_total(&en_in::percent(part, 1))),
                    ..amount(r.value)
                },
                move_cell(
                    r.pnl,
                    r.pnl.zip(r.invested).and_then(|(p, i)| part_of(p, i)),
                ),
            ]
        })
        .collect();
    Sheet {
        summary: Some((
            plain(w::CURRENT_VALUE, total, None),
            vec![
                plain(w::INVESTED, invested, None),
                pnl_figure(w::OVERALL_PNL, pnl, invested, None),
                pnl_figure(w::TODAY, today, before, None),
            ],
        )),
        body: Body::Table {
            columns: vec![
                (w::SHARE, 120.0),
                (w::QUANTITY, 64.0),
                (w::AVERAGE, 84.0),
                (w::LAST, 84.0),
                (w::VALUE, 104.0),
                (w::PNL, 96.0),
            ],
            rows: table,
        },
        foot: foot(left_out),
    }
}

/// The broker's positions, open ones first, under their profit or loss.
pub(crate) fn positions(list: &AccountList<AccountPosition>) -> Sheet {
    positions_with(list, RowEnds::default())
}

/// What a position's Close cell says, and what it posts when it is a button.
pub type CloseCell<'a> = &'a dyn Fn(&AccountPosition) -> (&'static str, Option<String>);

/// The cells after a position's figures.
#[derive(Clone, Copy, Default)]
pub struct RowEnds<'a> {
    /// Which stop it has, where that was read.
    pub stop: Option<&'a dyn Fn(&AccountPosition) -> Cell>,
    /// Its Close button.
    pub close: Option<CloseCell<'a>>,
}

/// [`positions`], with the last columns `ends` gives.
pub(crate) fn positions_with(list: &AccountList<AccountPosition>, ends: RowEnds<'_>) -> Sheet {
    let foot = (!list.unread.is_empty()).then(|| w::unread(list.unread.len()));
    if list.rows.is_empty() {
        return Sheet {
            foot,
            ..Sheet::only(Body::empty(w::NO_POSITIONS, w::NO_POSITIONS_DETAIL))
        };
    }
    let currency = list.rows[0].currency.as_deref();
    let one_currency = list.rows.iter().all(|p| p.currency.as_deref() == currency);
    // A total is of every position in one currency, or it is not given.
    let total = |of: fn(&AccountPosition) -> Option<Decimal>| {
        let values: Option<Vec<Decimal>> = list.rows.iter().map(of).collect();
        values.filter(|_| one_currency).and_then(sum)
    };
    let open = list.rows.iter().filter(|p| !p.quantity.is_zero()).count();
    let mut rows: Vec<&AccountPosition> = list.rows.iter().collect();
    rows.sort_by_key(|p| p.quantity.is_zero());
    let table = rows
        .into_iter()
        .map(|p| {
            let mut note = format!("{} {}", p.product, p.exchange);
            if let Some(code) = &p.currency {
                note = format!("{note}, {code}");
            }
            let mut row = vec![
                Cell {
                    text: p.symbol.clone(),
                    tone: if p.quantity.is_zero() {
                        Tone::Quiet
                    } else {
                        Tone::Plain
                    },
                    note: Some(note),
                    press: None,
                },
                Cell {
                    text: quantity(p.quantity),
                    ..Cell::default()
                },
                price_on(&p.exchange, p.average_price),
                price_on(&p.exchange, p.last_price),
                move_cell(p.pnl, None),
            ];
            row.extend(ends.stop.map(|stop| stop(p)));
            row.extend(ends.close.map(|close| {
                let (text, press) = close(p);
                Cell {
                    text: text.to_owned(),
                    press,
                    ..Cell::default()
                }
            }));
            row
        })
        .collect();
    let mut columns = vec![
        (w::INSTRUMENT, 160.0),
        (w::QUANTITY, 64.0),
        (w::AVERAGE, 84.0),
        (w::LAST, 84.0),
        (w::PNL, 96.0),
    ];
    columns.extend(ends.stop.map(|_| (kept_stops::STOP, 150.0)));
    columns.extend(ends.close.map(|_| ("", 72.0)));
    Sheet {
        summary: Some((
            pnl_figure(&w::positions_pnl(open), total(|p| p.pnl), None, currency),
            vec![
                pnl_figure(w::OPEN, total(|p| p.unrealised), None, currency),
                pnl_figure(w::BOOKED, total(|p| p.realised), None, currency),
            ],
        )),
        body: Body::Table {
            columns,
            rows: table,
        },
        foot,
    }
}

/// The money for trading, over what a fall in the pledged holdings would
/// take from it.
fn margin(funds: &AccountFunds) -> Sheet {
    let currency = funds.currency.as_deref();
    let mut parts = vec![
        plain(w::FREE_CASH, funds.cash, currency),
        plain(w::FREE_PLEDGE, funds.pledged, currency),
        plain(w::USED, funds.used, currency),
    ];
    // These show only when there is something to say.
    parts.extend(
        [
            (w::USED_MTF, funds.used_for_mtf),
            (w::UNSETTLED, funds.unsettled),
            (w::ADDED, funds.added),
            (w::WITHDRAWN, funds.withdrawn),
        ]
        .into_iter()
        .filter(|(_, value)| value.is_some_and(|v| !v.is_zero()))
        .map(|(label, value)| plain(label, value, currency)),
    );
    let (body, foot) = match funds.margin_from_pledge {
        None => (Body::Note(w::PLEDGE_MARGIN_NOT_GIVEN.to_owned()), None),
        Some(given) if given <= Decimal::ZERO => {
            (Body::Note(w::NOTHING_PLEDGED_MARGIN.to_owned()), None)
        }
        Some(given) => (
            Body::Table {
                columns: vec![
                    (w::IF_PLEDGED_FALL, 150.0),
                    (w::MARGIN_LOST, 110.0),
                    (w::FREE_AFTER, 110.0),
                ],
                rows: FALLS
                    .iter()
                    .filter_map(|&fall| {
                        let part = Decimal::from(fall).checked_div(Decimal::ONE_HUNDRED)?;
                        let lost = given.checked_mul(part)?;
                        let left = funds.available.checked_sub(lost)?;
                        Some(vec![
                            Cell {
                                text: en_in::percent(Decimal::from(fall), 0),
                                ..Cell::default()
                            },
                            Cell {
                                text: money(lost, currency),
                                ..Cell::default()
                            },
                            Cell {
                                text: money(left, currency),
                                tone: if left < Decimal::ZERO {
                                    Tone::Down
                                } else {
                                    Tone::Plain
                                },
                                note: None,
                                press: None,
                            },
                        ])
                    })
                    .collect(),
            },
            Some(w::FALL_NOTE.to_owned()),
        ),
    };
    Sheet {
        summary: Some((plain(w::FREE, Some(funds.available), currency), parts)),
        body,
        foot,
    }
}

/// A haircut in percent: brokers give a part of one, or a percentage.
fn haircut_percent(haircut: Decimal) -> Decimal {
    if haircut <= Decimal::ONE {
        haircut * Decimal::ONE_HUNDRED
    } else {
        haircut
    }
}

/// The pledged holdings, the largest first, over the margin they give.
fn pledged(list: &AccountList<AccountHolding>, funds: Option<&AccountFunds>) -> Sheet {
    let mut rows: Vec<(&AccountHolding, Option<Decimal>)> = list
        .rows
        .iter()
        .filter(|h| is_pledged(h))
        .map(|h| (h, h.last_price.and_then(|p| p.checked_mul(h.pledged))))
        .collect();
    if rows.is_empty() {
        return Sheet::only(Body::empty(w::NO_PLEDGED, w::NO_PLEDGED_DETAIL));
    }
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.symbol.cmp(&b.0.symbol)));
    let values: Option<Vec<Decimal>> = rows.iter().map(|(_, value)| *value).collect();
    let table = rows
        .iter()
        .map(|(h, value)| {
            let haircut = h.haircut.map(haircut_percent);
            let after = value.zip(haircut).and_then(|(v, cut)| {
                let kept = Decimal::ONE_HUNDRED.checked_sub(cut)?;
                v.checked_mul(kept)?.checked_div(Decimal::ONE_HUNDRED)
            });
            vec![
                Cell {
                    text: h.symbol.clone(),
                    tone: Tone::Plain,
                    note: Some(h.exchange.clone()),
                    press: None,
                },
                Cell {
                    text: quantity(h.pledged),
                    ..Cell::default()
                },
                amount(*value),
                haircut.map_or_else(not_given, |cut| Cell {
                    text: en_in::percent(cut, 1),
                    ..Cell::default()
                }),
                amount(after),
            ]
        })
        .collect();
    Sheet {
        summary: Some((
            plain(w::PLEDGED_VALUE, values.and_then(sum), None),
            vec![plain(
                w::PLEDGE_MARGIN,
                funds.and_then(|f| f.margin_from_pledge),
                None,
            )],
        )),
        body: Body::Table {
            columns: vec![
                (w::SHARE, 120.0),
                (w::QUANTITY, 64.0),
                (w::VALUE, 104.0),
                (w::HAIRCUT, 80.0),
                (w::AFTER_HAIRCUT, 104.0),
            ],
            rows: table,
        },
        foot: Some(w::PLEDGED_NOTE.to_owned()),
    }
}

/// The margin-funded shares over what the broker has lent on them, all of
/// it an estimate.
fn loans(told: &MtfLoans) -> Sheet {
    let rows =
        told.positions
            .iter()
            .map(|p| {
                vec![
                    Cell {
                        text: p.symbol.clone(),
                        note: Some(p.reason.as_deref().map_or_else(
                            || p.exchange.clone(),
                            |why| w::loan_unknown(why).to_owned(),
                        )),
                        ..Cell::default()
                    },
                    Cell {
                        text: quantity(p.quantity),
                        ..Cell::default()
                    },
                    amount(p.value),
                    amount(p.own),
                    amount(p.loan),
                ]
            })
            .collect();
    let rate = told.rate.as_ref().map_or_else(
        || w::NO_RATE.to_owned(),
        |rate| w::rate_read(&en_in::date(rate.read_on)),
    );
    Sheet {
        summary: Some((
            plain(w::LOAN_ABOUT, told.loan, None),
            vec![
                plain(w::PAID, told.value, None),
                plain(w::OWN_ABOUT, told.own, None),
                plain(w::INTEREST_ABOUT, told.interest_a_day, None),
            ],
        )),
        body: Body::Table {
            columns: vec![
                (w::SHARE, 120.0),
                (w::QUANTITY, 64.0),
                (w::PAID_SHORT, 104.0),
                (w::OWN_SHORT, 104.0),
                (w::LOAN_SHORT, 104.0),
            ],
            rows,
        },
        foot: Some(format!("{} {rate}", w::LOANS_NOTE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn from<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
        serde_json::from_value(value).expect("fixture")
    }

    fn read() -> PortfolioSnapshot {
        PortfolioSnapshot {
            catalogue: Part::NotOpen,
            accounts: Part::Read(from(json!({"accounts": [
                {"adapter_id": "upstox", "account_id": "AB12345678", "has_session": true,
                 "is_primary": true},
                {"adapter_id": "zerodha", "account_id": "ZX98765432", "label": "Family",
                 "has_session": false}
            ]}))),
            held: Some(AccountHeld {
                id: AccountId {
                    adapter: "upstox".into(),
                    account: "AB12345678".into(),
                },
                funds: Held::Read(from(json!({
                    "available": "150000", "cash": "40000", "pledged": "110000",
                    "used": "60000", "margin_from_pledge": "160000", "unsettled": "0"
                }))),
                holdings: Held::Read(from(json!({"unread": [], "rows": [
                    {"symbol": "ITC", "exchange": "NSE", "quantity": "100",
                     "awaiting_delivery": "10", "pledged": "0", "average_price": "400",
                     "last_price": "420", "close_price": "410"},
                    {"symbol": "RELIANCE", "exchange": "NSE", "quantity": "50",
                     "awaiting_delivery": "0", "pledged": "40", "haircut": "0.125",
                     "average_price": "3000", "last_price": "2900", "close_price": "2920"}
                ]}))),
                positions: Held::Read(from(json!({"rows": [], "unread": []}))),
                loans: None,
            }),
            read_at: IstDateTime::new(
                time::macros::date!(2026 - 12 - 29),
                time::macros::time!(10:41),
            ),
        }
    }

    fn rows(sheet: &Sheet) -> &[Vec<Cell>] {
        match &sheet.body {
            Body::Table { rows, .. } => rows,
            other => panic!("no table: {other:?}"),
        }
    }

    fn heading(view: &View) -> &str {
        match &view.sheet.body {
            Body::Empty { heading, .. } | Body::Note(heading) => heading,
            Body::Table { .. } => panic!("a table"),
        }
    }

    #[::core::prelude::v1::test]
    fn the_holdings_add_up_and_the_largest_is_first() {
        let v = view(Some(&read()), None, Tab::Holdings);
        assert_eq!(
            v.tabs,
            [
                "Holdings (2)",
                "Positions",
                "Margin",
                "Pledged (1)",
                "MTF",
                "MTF list"
            ]
        );
        assert_eq!(v.read_at.as_deref(), Some("Read at 10:41:00 IST"));
        let (total, parts) = v.sheet.summary.as_ref().expect("summary");
        assert_eq!(total.value, "₹1,87,000.00");
        assert_eq!(parts[0].value, "₹1,90,000.00");
        assert_eq!(parts[1].value, "-₹3,000.00 (-1.58%)");
        assert_eq!(parts[1].tone, Tone::Down);
        // ITC rose 1,000 and RELIANCE fell 1,000.
        assert_eq!(parts[2].value, "₹0.00 (0.00%)");
        let rows = rows(&v.sheet);
        assert_eq!(rows[0][0].text, "RELIANCE");
        assert_eq!(rows[0][0].note.as_deref(), Some("40 pledged"));
        assert_eq!(rows[0][4].note.as_deref(), Some("77.5% of total"));
        assert_eq!(rows[1][0].note.as_deref(), Some("10 on the way"));
        assert_eq!(rows[1][3].note.as_deref(), Some("+2.44%"));
        assert_eq!(rows[1][5].text, "+2,000.00");
        assert_eq!(v.sheet.foot, None);
    }

    #[::core::prelude::v1::test]
    fn a_holding_without_a_price_is_left_out_and_counted() {
        let mut read = read();
        if let Some(held) = &mut read.held
            && let Held::Read(list) = &mut held.holdings
        {
            list.rows[1].last_price = None;
            list.unread.push(json!({"row": 4, "field": "isin"}));
        }
        let v = view(Some(&read), None, Tab::Holdings);
        let (total, parts) = v.sheet.summary.as_ref().expect("summary");
        assert_eq!(total.value, "₹42,000.00");
        assert_eq!(parts[0].value, "₹40,000.00");
        assert_eq!(
            v.sheet.foot,
            Some(format!("{} {}", w::not_in_totals(1), w::unread(1)))
        );
        let last = &rows(&v.sheet)[1];
        assert_eq!(last[0].text, "RELIANCE");
        assert_eq!(last[4].text, w::NOT_GIVEN);
        assert_eq!(last[5].text, w::NOT_GIVEN);
    }

    #[::core::prelude::v1::test]
    fn a_fall_in_pledged_holdings_takes_its_part_of_the_margin() {
        let v = view(Some(&read()), None, Tab::Margin);
        let (free, parts) = v.sheet.summary.as_ref().expect("summary");
        assert_eq!(free.value, "₹1,50,000.00");
        // Nothing unsettled, so it is not listed; MTF is not given and has
        // nothing to say either.
        let labels: Vec<&str> = parts.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, [w::FREE_CASH, w::FREE_PLEDGE, w::USED]);
        let rows = rows(&v.sheet);
        assert_eq!(rows[1][0].text, "10%");
        assert_eq!(rows[1][1].text, "₹16,000.00");
        assert_eq!(rows[1][2].text, "₹1,34,000.00");
        assert_eq!(v.sheet.foot.as_deref(), Some(w::FALL_NOTE));
    }

    #[::core::prelude::v1::test]
    fn a_figure_the_broker_leaves_out_is_not_zero() {
        let mut read = read();
        if let Some(held) = &mut read.held {
            held.funds = Held::Read(from(json!({"available": "1234.5", "currency": "USD"})));
        }
        let v = view(Some(&read), None, Tab::Margin);
        let (free, parts) = v.sheet.summary.as_ref().expect("summary");
        assert_eq!(free.value, "USD 1,234.50");
        assert!(parts.iter().all(|p| p.value == w::NOT_GIVEN));
        assert_eq!(heading(&v), w::PLEDGE_MARGIN_NOT_GIVEN);
    }

    #[::core::prelude::v1::test]
    fn the_pledged_view_takes_the_haircut_off() {
        let v = view(Some(&read()), None, Tab::Pledged);
        let (value, parts) = v.sheet.summary.as_ref().expect("summary");
        assert_eq!(value.value, "₹1,16,000.00");
        assert_eq!(parts[0].value, "₹1,60,000.00");
        let row = &rows(&v.sheet)[0];
        assert_eq!(row[1].text, "40");
        assert_eq!(row[3].text, "12.5%");
        assert_eq!(row[4].text, "1,01,500.00");
        assert_eq!(haircut_percent(Decimal::from(15)), Decimal::from(15));
    }

    #[::core::prelude::v1::test]
    fn a_loan_is_an_estimate_and_one_not_known_is_never_zero() {
        let mut read = read();
        assert_eq!(heading(&view(Some(&read), None, Tab::Funded)), w::NO_FUNDED);
        let mut told = json!({"estimate": true, "value": "40000", "own": "10000",
            "loan": "30000", "interest_a_day": "12.05",
            "rate": {"source": "https://example.com", "read_on": "2026-12-28"},
            "positions": [{"exchange": "NSE", "symbol": "ITC", "instrument": "NSE_EQ|1",
                "quantity": "100", "average_price": "400", "value": "40000", "own": "10000",
                "loan": "30000", "reason": null}]});
        let mut set = |told: &serde_json::Value| {
            if let Some(held) = &mut read.held {
                held.loans = Some(Held::Read(from(told.clone())));
            }
            view(Some(&read), None, Tab::Funded).sheet
        };
        let sheet = set(&told);
        let (loan, parts) = sheet.summary.as_ref().expect("summary");
        assert_eq!(loan.value, "₹30,000.00");
        assert_eq!(parts[2].value, "₹12.05");
        assert_eq!(rows(&sheet)[0][4].text, "30,000.00");
        assert!(sheet.foot.expect("foot").contains("28 Dec 2026"));

        for part in ["value", "own", "loan", "interest_a_day", "rate"] {
            told[part] = serde_json::Value::Null;
        }
        told["positions"][0]["loan"] = serde_json::Value::Null;
        told["positions"][0]["reason"] = json!("price_not_given");
        let sheet = set(&told);
        let (loan, parts) = sheet.summary.as_ref().expect("summary");
        assert_eq!(loan.value, w::NOT_GIVEN);
        assert!(parts.iter().all(|part| part.value == w::NOT_GIVEN));
        assert_eq!(rows(&sheet)[0][4].text, w::NOT_GIVEN);
        assert_eq!(
            rows(&sheet)[0][0].note.as_deref(),
            Some(w::loan_unknown("price_not_given"))
        );
        assert!(sheet.foot.expect("foot").ends_with(w::NO_RATE));
    }

    #[::core::prelude::v1::test]
    fn positions_total_only_what_can_be_added() {
        let mut read = read();
        let position = |symbol: &str, quantity: &str, pnl: &str, currency: Option<&str>| {
            json!({"symbol": symbol, "exchange": "NFO", "product": "NRML", "quantity": quantity,
                   "average_price": "100", "last_price": "110", "realised": "0",
                   "unrealised": pnl, "pnl": pnl, "currency": currency})
        };
        let mut set = |rows: Vec<serde_json::Value>| {
            if let Some(held) = &mut read.held {
                held.positions = Held::Read(from(json!({"rows": rows, "unread": []})));
            }
            view(Some(&read), None, Tab::Positions).sheet
        };
        let both = set(vec![
            position("CLOSED", "0", "-50", None),
            position("OPEN", "-65", "650", None),
        ]);
        let (total, _) = both.summary.as_ref().expect("summary");
        assert_eq!(total.label, "P&L (1 open)");
        assert_eq!(total.value, "+₹600.00");
        assert_eq!(rows(&both)[0][0].text, "OPEN");
        assert_eq!(rows(&both)[0][1].text, "-65");
        let mixed = set(vec![
            position("BTCUSD", "1", "5", Some("USD")),
            position("OPEN", "65", "650", None),
        ]);
        assert_eq!(mixed.summary.expect("summary").0.value, w::NOT_GIVEN);
    }

    #[::core::prelude::v1::test]
    fn each_account_state_says_what_to_do() {
        assert_eq!(heading(&view(None, None, Tab::Holdings)), w::READING);
        let mut read = read();
        // The account's id is never shown whole.
        let v = view(Some(&read), None, Tab::Holdings);
        assert_eq!(v.accounts.len(), 2);
        assert!(v.accounts[0].1 && v.accounts[0].0.ends_with("••••5678"));
        assert!(v.accounts[1].0.starts_with("Family "));
        // One that is signed out asks for a sign-in and keeps the choice.
        let other = account_at(&read, 1).expect("account");
        let v = view(Some(&read), Some(&other), Tab::Holdings);
        assert_eq!(heading(&v), w::sign_in("zerodha"));
        assert!(v.accounts[1].1 && v.tabs.is_empty());
        for (held, words) in [
            (Held::SignInNeeded, w::sign_in("upstox")),
            (Held::Closed, w::closed("upstox")),
            (Held::Unsupported, w::unsupported("upstox")),
            (Held::NoAnswer, w::no_answer("upstox")),
        ] {
            if let Some(h) = &mut read.held {
                h.funds = held;
            }
            assert_eq!(heading(&view(Some(&read), None, Tab::Margin)), words);
        }
        read.accounts = Part::Read(from(json!({"accounts": []})));
        assert_eq!(
            heading(&view(Some(&read), None, Tab::Margin)),
            w::NO_ACCOUNT
        );
        read.accounts = Part::NotOpen;
        assert_eq!(
            heading(&view(Some(&read), None, Tab::Margin)),
            w::VAULT_CLOSED
        );
    }

    #[::core::prelude::v1::test]
    fn the_funded_list_is_one_row_a_share_and_says_what_is_held() {
        let snapshot = read();
        assert!(listed_account(&snapshot).is_some());
        let held = snapshot.held.as_ref().expect("held");
        let told = Held::Read(from(json!({"as_of": "2026-12-31", "shares": [
            {"exchange": "BSE", "symbol": "ITC"}, {"exchange": "NSE", "symbol": "ITC"},
            {"exchange": "NSE", "symbol": "WIPRO"}, {"exchange": "NSE", "symbol": "INFY"}
        ]})));
        let texts = |sheet: &Sheet| -> Vec<Vec<String>> {
            let row = |row: &Vec<Cell>| row.iter().map(|cell| cell.text.clone()).collect();
            rows(sheet).iter().map(row).collect()
        };
        let all = fundable(&told, held, "");
        assert_eq!(all.summary.as_ref().expect("count").0.value, "3");
        assert_eq!(
            texts(&all),
            [
                ["INFY", "NSE", ""],
                ["ITC", "NSE, BSE", "100"],
                ["WIPRO", "NSE", ""]
            ]
        );
        let found = fundable(&told, held, " it ");
        assert_eq!(texts(&found), [["ITC", "NSE, BSE", "100"]]);
        assert_eq!(found.summary.as_ref().expect("count").0.value, "3");
        for (told, words) in [
            (&told, w::FUNDABLE_NONE),
            (&Held::NoAnswer, w::FUNDABLE_LATER),
            (&Held::NotAllowed, w::NOT_ALLOWED),
        ] {
            let Body::Empty { heading, .. } = fundable(told, held, "zzz").body else {
                panic!("not empty");
            };
            assert_eq!(heading, words);
        }
        // A broker that says nothing has no such tab.
        let mut other = read();
        if let Some(held) = &mut other.held {
            held.id.adapter = "zerodha".into();
        }
        assert!(listed_account(&other).is_none());
    }
}
