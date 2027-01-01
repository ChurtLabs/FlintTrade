//! The P&L dashboard: the Practice account's P&L, open, booked and after
//! charges, how it moved today while the desk was open, what each position
//! made, and the positions themselves, as the engine marks them. Outside
//! Practice it shows its empty state and says why, never a made-up figure.
//! Nothing here places an order. Its screen is NSH's
//! ([`crate::screen_host`]).

use flinttrade_core::{Decimal, ist::IstDateTime};
use flinttrade_desk_core::{
    pnl_view::{DayLine, Figures},
    pnl_words::{pnl_axis, pnl_text},
};
use flinttrade_screens::tracking::board::{Board, Body};
use flinttrade_screens::tracking::page::{BarRow, Look, Page, Part, Tile};
use flinttrade_screens::tracking::plot::{Ink, Mark, Series};
use flinttrade_screens::tracking::{Action, Art, Screen, Tone};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, practice as w},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    page::{Builder, button},
    plot_screen::PlotSpec,
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "PnlDashboard";

/// The height of today's line.
const LINE_H: f32 = 180.0;
/// The press that opens the Journal window.
const OPEN_JOURNAL: &str = "open-journal";

/// The P&L dashboard panel.
pub struct PnlPanel {
    h: WidgetHandles,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PnlPanel {
    /// A P&L dashboard.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        Self {
            h: h.clone(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }
}

impl EventEmitter<PanelEvent> for PnlPanel {}
impl Focusable for PnlPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PnlPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for PnlPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_PNL_DASHBOARD,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PNL_DASHBOARD.into())
    }
}
impl ScreenPanel for PnlPanel {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        if practice.in_live() {
            return Screen::Board(super::positions::live_board(
                practice,
                flinttrade_desk_core::portfolio_view::RowEnds::default(),
            ));
        }
        if !practice.in_practice() {
            return Screen::Board(screen_host::empty_board(
                Art::Box,
                desk::NO_MODE,
                desk::PNL_DASHBOARD_DETAIL,
            ));
        }
        let board = super::positions::day_board(practice);
        match practice.book().and_then(Figures::of) {
            Some(figures) => Screen::Page(Box::new(page(&figures, practice.day_line(), board))),
            None => Screen::Board(board),
        }
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action
            && id == OPEN_JOURNAL
        {
            Desk::global(cx).update(cx, |d, cx| d.open_journal(cx));
        }
    }
}

fn tone(value: Decimal) -> Tone {
    if value.is_zero() {
        Tone::Plain
    } else if value.is_sign_positive() {
        Tone::Up
    } else {
        Tone::Down
    }
}

/// The dashboard: `figures`, today's `line`, and the rows of `board`.
#[must_use]
pub fn page(figures: &Figures, line: &DayLine, board: Board) -> Page {
    let mut b = Builder::widget();
    let (up, down) = figures.up_and_down();
    let pnl = |label: &str, value: Decimal, detail: Option<String>| Tile {
        label: label.to_owned(),
        value: pnl_text(value),
        tone: tone(value),
        detail,
    };
    b.add(
        "figures",
        Part::Tiles {
            tiles: vec![
                pnl(w::TOTAL, figures.total, Some(w::SINCE_RESET.to_owned())),
                pnl(w::OPEN, figures.open, Some(w::up_down(up, down))),
                pnl(w::BOOKED, figures.booked, None),
                Tile {
                    label: w::EST_CHARGES.to_owned(),
                    value: en_in::rupees(figures.charges, 2),
                    ..Tile::default()
                },
                pnl(w::AFTER_CHARGES, figures.after_charges(), None),
            ],
        },
    );
    today(&mut b, line);
    if !figures.shares.is_empty() {
        b.heading("shares-heading", w::BY_POSITION, None).add(
            "shares",
            Part::Bars {
                rows: shares(figures),
            },
        );
    }
    let read_at = board.heading.and_then(|h| h.read_at);
    b.heading("positions-heading", w::DETAILS, read_at);
    match board.body {
        Body::Table(table) => {
            b.table("positions", table);
        }
        Body::Empty { heading, .. } => {
            b.quiet("positions-none", heading);
        }
        _ => {}
    }
    b.controls(
        "journal",
        vec![button(OPEN_JOURNAL, w::OPEN_JOURNAL, Look::Outline, false)],
    );
    b.finish()
}

/// How the P&L moved today, coloured by where it stands.
fn today(b: &mut Builder, line: &DayLine) {
    let points = line.points();
    let extremes = line
        .extremes()
        .filter(|_| !points.is_empty())
        .map(|(high, low)| w::high_low(&pnl_axis(high), &pnl_axis(low)));
    b.heading("today-heading", w::TODAY_LINE, extremes);
    let (Some(last), Some((from, to))) = (points.iter().rev().flatten().next(), line.ends()) else {
        b.quiet("today-none", w::LINE_STARTS);
        return;
    };
    let ink = if *last < Decimal::ZERO {
        Ink::Down
    } else {
        Ink::Up
    };
    // The clock a quarter, half and three quarters along: a label at the very
    // end would be cut off.
    #[expect(clippy::cast_precision_loss, reason = "a place along the plot")]
    let end = (points.len() - 1) as f64;
    let span = to.unix_millis() - from.unix_millis();
    let clocks = [(0.25, 1), (0.5, 2), (0.75, 3)]
        .into_iter()
        .filter_map(|(part, quarters)| {
            let at = IstDateTime::from_unix_millis(from.unix_millis() + span * quarters / 4)?;
            Some((end * part, en_in::time(at.time())))
        })
        .collect();
    let axis = |v: f64| pnl_axis(Decimal::try_from(v).unwrap_or_default());
    let plot = PlotSpec::lines(
        points.len(),
        vec![Series {
            values: points
                .iter()
                .map(|p| p.and_then(|v| f64::try_from(v).ok()))
                .collect(),
            ink,
            ..Series::default()
        }],
        &axis,
    )
    .levels(vec![Mark {
        at: 0.0,
        ink: Ink::Dim,
        ..Mark::default()
    }])
    .x_labels(clocks)
    .finish();
    b.add(
        "today",
        Part::Plot {
            plot: Box::new(plot),
            height: LINE_H,
        },
    );
}

/// A bar for each position, against the largest.
fn shares(figures: &Figures) -> Vec<BarRow> {
    let largest = figures
        .shares
        .iter()
        .map(|s| s.amount.abs())
        .max()
        .filter(|largest| !largest.is_zero());
    figures
        .shares
        .iter()
        .map(|s| BarRow {
            label: s.name.clone(),
            share: largest
                .and_then(|largest| f32::try_from(s.amount.abs() / largest).ok())
                .unwrap_or(0.0),
            value: pnl_text(s.amount),
            tone: tone(s.amount),
            note: None,
        })
        .collect()
}

impl Render for PnlPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_PNL_DASHBOARD,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_desk_core::pnl_view::Share;
    use flinttrade_screens::tracking::page::Block;
    use time::macros::{date, time};

    fn figures() -> Figures {
        let share = |name: &str, amount: i64| Share {
            name: name.to_owned(),
            amount: Decimal::from(amount),
        };
        Figures {
            total: Decimal::from(300),
            open: Decimal::from(-100),
            booked: Decimal::from(400),
            charges: Decimal::from(50),
            shares: vec![share("A", 100), share("B", -200)],
        }
    }

    fn part<'a>(page: &'a Page, id: &str) -> Option<&'a Part> {
        page.blocks
            .iter()
            .find(|b: &&Block| b.id == id)
            .map(|b| &b.part)
    }

    #[::core::prelude::v1::test]
    fn the_dashboard_shows_the_parts_and_the_positions_against_the_largest() {
        let page = page(&figures(), &DayLine::default(), Board::default());
        let Some(Part::Tiles { tiles }) = part(&page, "figures") else {
            panic!("no figures");
        };
        let shown: Vec<_> = tiles.iter().map(|t| (t.value.as_str(), t.tone)).collect();
        assert_eq!(
            shown,
            [
                ("+₹300.00", Tone::Up),
                ("-₹100.00", Tone::Down),
                ("+₹400.00", Tone::Up),
                ("₹50.00", Tone::Plain),
                ("+₹250.00", Tone::Up),
            ]
        );
        assert_eq!(tiles[1].detail.as_deref(), Some("1 up, 1 down"));
        let Some(Part::Bars { rows }) = part(&page, "shares") else {
            panic!("no bars");
        };
        assert!((rows[0].share - 0.5).abs() < f32::EPSILON);
        assert_eq!(
            (rows[1].tone, rows[1].value.as_str()),
            (Tone::Down, "-₹200.00")
        );
        assert!(part(&page, "today").is_none(), "no line is made up");
        assert!(part(&page, "today-none").is_some());
    }

    #[::core::prelude::v1::test]
    fn todays_line_runs_between_its_first_and_last_reading() {
        let at = |clock| IstDateTime::new(date!(2026 - 12 - 30), clock);
        let mut line = DayLine::default();
        line.push(at(time!(10:00)), Decimal::from(200));
        line.push(at(time!(10:00:40)), Decimal::from(-40));
        let page = page(&figures(), &line, Board::default());
        let Some(Part::Plot { plot, .. }) = part(&page, "today") else {
            panic!("no line");
        };
        assert_eq!(plot.lines[0].values, [Some(200.0), None, Some(-40.0)]);
        assert_eq!(plot.lines[0].ink, Ink::Down);
        let clocks: Vec<_> = plot.x_labels.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(clocks, ["10:00:07", "10:00:15", "10:00:22"]);
    }
}
