//! The option-chain table: calls on the left, strikes in the middle, puts on
//! the right. The at-the-money strike is marked and in-the-money cells are
//! shaded. Cells are drawn in the numbers family, headings in the interface
//! family. The owner hands it rows with [`OptionChain::set_rows`].

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_view::{
    en_in,
    words::{glossary, option_kind_detail},
};
use gpui_kit::component::{
    ActiveTheme as _,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::*;

use crate::{chart::decimal, widgets::numbers_family};

/// One side of a strike.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quote {
    /// The last traded price.
    pub ltp: f64,
    /// Implied volatility, a decimal per year (0.13 is 13%).
    pub iv: f64,
    /// Delta against the forward.
    pub delta: f64,
    /// Open interest in units.
    pub oi: u64,
}

/// One strike with its call and put.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    /// The strike.
    pub strike: f64,
    /// The call.
    pub call: Quote,
    /// The put.
    pub put: Quote,
}

/// The column that holds the strikes.
const STRIKE_COLUMN: usize = 4;
const COLUMNS: usize = 9;

/// A column's heading.
#[must_use]
pub fn heading(col: usize) -> String {
    let side = |kind, what| format!("{} {what}", option_kind_detail(kind));
    match col {
        0 => side(OptionKind::Call, glossary::OI),
        1 => side(OptionKind::Call, glossary::IV),
        2 => side(OptionKind::Call, glossary::DELTA),
        3 => side(OptionKind::Call, glossary::LTP),
        STRIKE_COLUMN => glossary::STRIKE.to_owned(),
        5 => side(OptionKind::Put, glossary::LTP),
        6 => side(OptionKind::Put, glossary::DELTA),
        7 => side(OptionKind::Put, glossary::IV),
        _ => side(OptionKind::Put, glossary::OI),
    }
}

/// Open interest: in lakh or crore from one lakh up, whole units below.
fn oi(units: u64) -> String {
    match i64::try_from(units) {
        Ok(small) if small < 100_000 => en_in::quantity(small),
        _ => en_in::lakh_crore(Decimal::from(units), 1),
    }
}

fn iv(value: f64) -> String {
    en_in::percent(decimal(value * 100.0), 1)
}

/// A cell's text, in en-IN numbers.
#[must_use]
pub fn cell(row: &Row, col: usize) -> String {
    match col {
        0 => oi(row.call.oi),
        1 => iv(row.call.iv),
        2 => en_in::number(decimal(row.call.delta), 2),
        3 => en_in::number(decimal(row.call.ltp), 2),
        STRIKE_COLUMN => en_in::number(decimal(row.strike), 0),
        5 => en_in::number(decimal(row.put.ltp), 2),
        6 => en_in::number(decimal(row.put.delta), 2),
        7 => iv(row.put.iv),
        _ => oi(row.put.oi),
    }
}

/// The chain's rows and where the market is, for a [`TableState`].
#[derive(Clone, Debug, Default)]
pub struct OptionChain {
    rows: Vec<Row>,
    forward: f64,
    atm: f64,
}

impl OptionChain {
    /// A chain of `rows` around `forward`, with `atm` the at-the-money strike.
    #[must_use]
    pub fn new(rows: Vec<Row>, forward: f64, atm: f64) -> Self {
        Self { rows, forward, atm }
    }

    /// Replaces the rows and the forward.
    pub fn set_rows(&mut self, rows: Vec<Row>, forward: f64, atm: f64) {
        self.rows = rows;
        self.forward = forward;
        self.atm = atm;
    }

    /// The row of the at-the-money strike, or the first row.
    #[must_use]
    pub fn atm_row(&self) -> usize {
        self.rows
            .iter()
            .position(|r| (r.strike - self.atm).abs() < 1e-6)
            .unwrap_or(0)
    }

    fn in_the_money(&self, row: &Row, col: usize) -> bool {
        if col < STRIKE_COLUMN {
            row.strike < self.forward
        } else {
            row.strike > self.forward
        }
    }
}

impl TableDelegate for OptionChain {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, col: usize, _: &App) -> Column {
        let name = heading(col);
        let c =
            Column::new(name.clone(), name).width(px(if col == STRIKE_COLUMN { 84. } else { 80. }));
        if col == STRIKE_COLUMN {
            c.text_center()
        } else {
            c.text_right()
        }
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<'_, TableState<Self>>,
    ) -> impl IntoElement {
        let Some(r) = self.rows.get(row) else {
            return div();
        };
        let content = div()
            .w_full()
            .font_family(numbers_family(cx))
            .child(cell(r, col));
        let theme = cx.theme();
        if col == STRIKE_COLUMN {
            let atm = (r.strike - self.atm).abs() < 1e-6;
            content
                .font_weight(if atm {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if atm { theme.primary } else { theme.foreground })
        } else if self.in_the_money(r, col) {
            content
                .bg(theme.muted.opacity(0.5))
                .text_color(theme.foreground)
        } else {
            content.text_color(theme.foreground)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Row {
        Row {
            strike: 24_050.0,
            call: Quote {
                ltp: 123.449,
                iv: 0.1325,
                delta: 0.4812,
                oi: 1_234_567,
            },
            put: Quote {
                ltp: 1_173.4,
                iv: 0.1325,
                delta: -0.5188,
                oi: 98_765,
            },
        }
    }

    #[::core::prelude::v1::test]
    fn cells_read_in_en_in() {
        let texts: Vec<String> = (0..COLUMNS).map(|col| cell(&row(), col)).collect();
        assert_eq!(
            texts,
            [
                "12.3 L", "13.3%", "0.48", "123.45", "24,050", "1,173.40", "-0.52", "13.3%",
                "98,765"
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn headings_name_both_sides() {
        assert_eq!(heading(0), "Call OI");
        assert_eq!(heading(STRIKE_COLUMN), "Strike");
        assert_eq!(heading(5), "Put LTP");
        assert_eq!(heading(6), "Put Delta");
    }

    #[::core::prelude::v1::test]
    fn in_the_money_follows_the_forward() {
        let chain = OptionChain::new(vec![row()], 24_100.0, 24_100.0);
        assert!(chain.in_the_money(&row(), 0));
        assert!(!chain.in_the_money(&row(), 5));
        assert_eq!(chain.atm_row(), 0);
    }
}
