//! What a saved strategy has done on the Practice account, by version: the
//! page behind Record in the Strategies window's saved list. It only reads.

use flinttrade_core::Decimal;
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Column, Table},
    page::Look,
};
use flinttrade_view::en_in;
use flinttrade_view::strategy_record::{RecordOf, RecordTrade, StrategyRecord};
use flinttrade_view::system::{Line, Tone as Mark};
use flinttrade_view::words::{
    strategies as sw, strategy_record as w, strategy_run as rw, strategy_test as tw,
};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::client::Tested,
    page::{Builder, button, column, tab},
    strategy_runner::{SAVED, sign, units},
    strategy_tester::{figures, price, when},
};

/// What the page's presses start with.
pub const PREFIX: &str = "record:";
const VERSION: &str = "version:";
const AGAIN: &str = "again";

/// The record, as last read.
#[derive(Debug, Default)]
enum Read {
    #[default]
    Reading,
    Told(StrategyRecord),
    NotThere,
    Lost,
}

/// The page's state.
pub struct RecordPage {
    desk: Entity<Desk>,
    /// The saved strategy it is of, and its name.
    of: Option<(i64, String)>,
    read: Read,
    /// The version shown, by its place in the list.
    at: usize,
    reading: Option<Task<()>>,
}

impl RecordPage {
    /// The page on the running desk.
    pub const fn new(desk: Entity<Desk>) -> Self {
        Self {
            desk,
            of: None,
            read: Read::Reading,
            at: 0,
            reading: None,
        }
    }

    /// Shows what saved strategy `id` has done.
    pub fn open(&mut self, id: i64, name: String, cx: &mut Context<'_, Self>) {
        self.of = Some((id, name));
        self.at = 0;
        self.read(cx);
    }

    /// Reads it again when the session changed.
    pub fn read(&mut self, cx: &mut Context<'_, Self>) {
        self.reading = None;
        self.read = Read::Reading;
        let link = self.desk.read(cx).engine.clone();
        let (Some((id, _)), Some(reader)) = (&self.of, link.read(cx).reader()) else {
            return;
        };
        let (id, generation) = (*id, reader.generation);
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.strategy_record(&reader.session, id) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if let Err(error) = &answer {
                    link.update(cx, |link, cx| link.read_failed(generation, error, cx));
                }
                this.read = match answer {
                    Ok(Tested::Told(record)) => Read::Told(record),
                    Ok(Tested::NotThere) => Read::NotThere,
                    _ => Read::Lost,
                };
                cx.notify();
            });
        }));
    }

    /// Takes a press, its id without [`PREFIX`].
    pub fn act(&mut self, action: &Action, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action {
            if id == AGAIN {
                self.read(cx);
            } else if let Some(at) = id.strip_prefix(VERSION) {
                self.at = at.parse().unwrap_or(0);
            }
        }
        cx.notify();
    }

    /// The page. The caller has said that a session is needed when there is
    /// none.
    pub fn page(&self, b: &mut Builder) {
        let name = self.of.as_ref().map_or("", |(_, name)| name);
        draw(b, name, &self.read, self.at);
    }
}

fn draw(b: &mut Builder, name: &str, read: &Read, at: usize) {
    b.place("record")
        .controls("back", vec![button(SAVED, w::BACK, Look::Ghost, false)])
        .title("title", &w::title(name));
    match read {
        Read::Reading => {
            b.quiet("reading", w::READING);
        }
        Read::Told(record) if record.versions.is_empty() => {
            b.empty("none", w::NONE, w::NONE_DETAIL);
        }
        Read::Told(record) => {
            let at = at.min(record.versions.len() - 1);
            let tabs = record.versions.iter().enumerate().map(|(i, of)| {
                tab(
                    &format!("{PREFIX}{VERSION}{i}"),
                    &w::version(of.version, &of.symbol),
                    i == at,
                )
            });
            b.quiet("detail", w::DETAIL)
                .controls("versions", tabs.collect());
            version(b, &record.versions[at]);
        }
        Read::NotThere | Read::Lost => {
            b.warning(
                "trouble",
                if matches!(read, Read::Lost) {
                    w::LOST
                } else {
                    w::NOT_THERE
                },
            )
            .controls(
                "again",
                vec![button(
                    &format!("{PREFIX}{AGAIN}"),
                    sw::TRY_AGAIN,
                    Look::Outline,
                    false,
                )],
            );
        }
    }
}

/// The strategy's own settings: `fast 12, slow 26`.
fn settings(of: &RecordOf) -> Option<String> {
    let told: Vec<String> = of
        .settings
        .as_object()?
        .iter()
        .map(|(name, value)| {
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            format!("{} {value}", name.replace('_', " "))
        })
        .collect();
    (!told.is_empty()).then(|| told.join(", "))
}

fn version(b: &mut Builder, of: &RecordOf) {
    let score = &of.score;
    let mut about = format!("{} {}, {}", of.symbol, of.exchange, of.product);
    if let Some((from, to)) = of.from.zip(of.to) {
        about = format!("{about}, {}", w::between(&when(from), &when(to)));
    }
    b.heading("about", &about, None);
    if let Some(told) = settings(of) {
        b.quiet("settings", w::settings(&told));
    }
    if score.trades > 0 {
        b.tiles("figures", &tiles(of));
    }
    if score.trades > 0 && score.trades < w::FEWEST {
        b.warning("few", w::TOO_FEW);
    }
    // What the figures leave out is said before the trades.
    if score.open > 0 {
        b.warning("open", w::open(score.open));
    }
    if score.unknown > 0 {
        b.warning("unknown", w::unknown(score.unknown));
    }
    for (why, n) in refusals(of) {
        b.small(&format!("refused-{why}"), w::refused(n, why), Tone::Muted);
    }
    b.heading("trades", w::LAST_TRADES, None);
    if of.trades.is_empty() {
        b.quiet("no-trades", w::NO_TRADES);
        return;
    }
    b.table("trades-table", trades(&of.trades));
    // The engine sends the newest; its score counts them all.
    let (shown, all) = (of.trades.len() as u64, score.trades + score.unknown);
    if all > shown {
        b.quiet("last", tw::last_shown(shown, all));
    }
}

/// The refused entries by the words for why: several codes can say the same.
fn refusals(of: &RecordOf) -> Vec<(&'static str, u64)> {
    let mut found: Vec<(&'static str, u64)> = Vec::new();
    for (code, n) in &of.score.refused {
        let why = rw::not_done(code);
        match found.iter_mut().find(|(known, _)| *known == why) {
            Some((_, known)) => *known += n,
            None => found.push((why, *n)),
        }
    }
    found
}

fn tiles(of: &RecordOf) -> Vec<Line> {
    let score = &of.score;
    let money = |label, value: Decimal| Line {
        label,
        value: en_in::signed(value, 2),
        detail: None,
        tone: match sign(value) {
            Tone::Good => Mark::Good,
            Tone::Bad => Mark::Bad,
            _ => Mark::Plain,
        },
    };
    let plain = |label, value| Line {
        label,
        value,
        detail: None,
        tone: Mark::Plain,
    };
    vec![
        money(w::NET, score.net),
        plain(w::WINS, w::of(score.wins, score.trades)),
        money(w::BEST, score.best),
        money(w::WORST, score.worst),
        plain(w::WORST_FALL, en_in::rupees(score.worst_fall.abs(), 2)),
        plain(w::CHARGES, en_in::rupees(score.charges, 2)),
    ]
}

/// The trades, the newest first as the engine sends them.
fn trades(trades: &[RecordTrade]) -> Table {
    Table {
        columns: vec![
            column(tw::COL_SIDE, 60.0, false),
            figures(tw::COL_UNITS, 80.0),
            Column {
                grow: true,
                ..figures(tw::COL_ENTRY, 230.0)
            },
            figures(tw::COL_EXIT, 250.0),
            column(tw::COL_CLOSED, 170.0, false),
            Column {
                end: true,
                ..figures(w::COL_RESULT, 120.0)
            },
        ],
        rows: trades
            .iter()
            .map(|trade| {
                let exit = trade.exit.map_or_else(
                    || when(trade.closed),
                    |exit| tw::at(&when(trade.closed), &price(exit)),
                );
                vec![
                    if trade.is_long {
                        Cell::toned(tw::LONG, Tone::Good)
                    } else {
                        Cell::toned(tw::SHORT, Tone::Bad)
                    },
                    Cell::plain(units(trade.units)),
                    Cell::plain(tw::at(&when(trade.opened), &price(trade.entry))),
                    Cell::plain(exit),
                    Cell::toned(w::closed_by(&trade.reason), Tone::Muted),
                    trade.result.map_or_else(
                        || Cell::toned(w::NOT_KNOWN, Tone::Muted),
                        |made| Cell::toned(en_in::signed(made, 2), sign(made)),
                    ),
                ]
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::{drawn, words};

    fn record(open: u64, trades: u64) -> Read {
        let trade = |exit: Option<&str>, result: Option<&str>, reason: &str| {
            serde_json::json!({
                "is_long": true, "units": "5", "opened": "2026-12-24T10:05:00+05:30",
                "entry": "410", "closed": "2026-12-24T10:10:00+05:30", "exit": exit,
                "charges": "2.10", "result": result, "reason": reason
            })
        };
        let value = serde_json::json!({"versions": [{
            "version": 2, "name": "Cross", "settings": {"fast_days": 12}, "exchange": "NSE",
            "symbol": "ITC", "product": "MIS", "from": "2026-12-24T10:05:00+05:30",
            "to": "2026-12-24T10:10:00+05:30",
            "score": {"trades": trades, "wins": 1, "net": "-12.50", "charges": "2.10",
                      "best": "12.50", "worst": "-25", "worst_fall": "-25", "unknown": 1,
                      "open": open, "entries": 9,
                      "refused": {"no_size": 2, "part_lot": 1, "no_price": 1}},
            "trades": [trade(None, None, "closed_elsewhere"), trade(Some("412"), Some("7.9"), "target")]
        }]});
        Read::Told(serde_json::from_value(value).expect("reads"))
    }

    #[::core::prelude::v1::test]
    fn what_the_figures_leave_out_is_said() {
        let said = words(&drawn(|b| draw(b, "Cross", &record(2, 12), 0)));
        for line in [
            w::open(2),
            w::unknown(1),
            w::TOO_FEW.to_owned(),
            // Two codes with the same words are one line.
            w::refused(3, rw::not_done("no_size")),
            w::refused(1, rw::not_done("no_price")),
            w::NOT_KNOWN.to_owned(),
            w::settings("fast days 12"),
            tw::last_shown(2, 13),
        ] {
            assert!(said.contains(&line), "{line} in {said:?}");
        }
    }

    #[::core::prelude::v1::test]
    fn thirty_trades_with_nothing_open_warn_of_neither() {
        let said = words(&drawn(|b| draw(b, "Cross", &record(0, 30), 7)));
        assert!(!said.contains(&w::TOO_FEW.to_owned()));
        assert!(!said.contains(&w::open(0)));
    }

    #[::core::prelude::v1::test]
    fn a_strategy_that_never_traded_says_so() {
        let none = Read::Told(StrategyRecord::default());
        let said = words(&drawn(|b| draw(b, "Cross", &none, 0)));
        assert!(said.contains(&w::NONE_DETAIL.to_owned()));
    }
}
