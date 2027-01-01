//! The widgets drawn by NSH screens ([`flinttrade_screens::tracking`]):
//! the positions, portfolio, orders, P&L dashboard, safety, news, calculator,
//! pomodoro, watchlists and heatmap widgets, the options widgets
//! (payoff, strategy builder, depth, open interest, basket, straddle), the
//! chart widget, the Scalper, the option chain, the Assistant, the order
//! ticket, the automation and video widgets and the placeholder for a
//! widget this desk does not know: every widget.
//!
//! Each stays a GPUI Kit dock panel, which keeps the widget's state, its
//! saved state, its title and its tab menu, and works out what the screen
//! shows ([`ScreenPanel::screen`]) and what a press on it does
//! ([`ScreenPanel::act`]). The screen itself is drawn by NSH, in one of two
//! places:
//!
//! - in the NSH shell (the default), by the shell itself, in the widget's
//!   place in its dock, fed through a [`Feed`] ([`crate::nsh_shell`]);
//! - in the GPUI Kit shell (`--kit-shell`), on an NSH surface of the
//!   widget's own, mounted in the panel ([`Mount`]).
//!
//! The screen keeps nothing: both places send it what the panel works out
//! whenever the panel changes, and hand its presses back to the panel.

use std::rc::Rc;
use std::sync::Arc;

use flinttrade_screens::theme::{self, theme_json};
use flinttrade_screens::tracking::{
    self, ACT_POST, Act, Action, Art, SCREEN_EVENT, Screen, Shown, Tone,
    board::{Board, Body, Cell, Column, Heading, Table},
};
use flinttrade_view::system::Tone as StateTone;
use flinttrade_view::theme::LinkColour;
use gpui_kit::component::dock::BasePanelView;
use gpui_kit::*;
use nsh_platform_gpui::{App as NshApp, AppOptions, AppView};

use crate::hidden_amounts;
use crate::look::Appearance;
use crate::practice_sheet::Sheet;

/// The id the widgets' NSH surfaces run under.
const APP_ID: &str = "com.churtlabs.flinttrade.desk.widget";

/// A widget drawn by an NSH screen.
pub trait ScreenPanel: Render + Sized {
    /// What its screen shows now.
    fn screen(&self, cx: &App) -> Screen;

    /// Whether its screen shows what the user's own money amounts to, which
    /// [`hidden_amounts`] then hides when they ask.
    fn shows_amounts(&self) -> bool {
        false
    }

    /// What a press on its screen does.
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>);

    /// Where it keeps whether it is on show, when it asks for it: a widget
    /// that reads something over and over does so only while it is.
    fn on_show(&mut self) -> Option<&mut OnShow> {
        None
    }
}

/// Whether a widget is on show. The NSH shell draws a widget's screen
/// itself, so there the widget's own `render` never runs and the shell says
/// so instead; a surface of the widget's own says so as it draws.
#[derive(Debug, Clone, Copy, Default)]
pub struct OnShow {
    told: bool,
    drawn: bool,
}

impl OnShow {
    /// The widget drew itself.
    pub fn drawn(&mut self) {
        self.drawn = true;
    }

    /// Whether it is on show, or was drawn since this was last asked.
    pub fn seen(&mut self) -> bool {
        std::mem::take(&mut self.drawn) || self.told
    }

    /// The shell shows it, or no longer does; whether that is new.
    fn tell(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.told, on) != on
    }
}

/// The widget's own NSH surface in the GPUI Kit shell, and what it was
/// sent.
pub struct Mount {
    view: Entity<AppView>,
    sent: Option<Screen>,
    theme: String,
    _acts: Task<()>,
}

impl Mount {
    /// The surface, for the panel's focus.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.read(cx).focus_handle(cx)
    }
}

/// What `panel`'s screen shows now, with its amounts hidden when they are to
/// be.
fn shown<P: ScreenPanel>(panel: &P, cx: &App) -> Screen {
    let screen = panel.screen(cx);
    if panel.shows_amounts() && hidden_amounts::hidden(cx) {
        hidden_amounts::hide(screen)
    } else {
        screen
    }
}

/// The widget's screen on its own NSH surface, started the first time it is
/// drawn, and sent the screen and the desk's colours whenever either
/// changed.
pub fn mounted<P: ScreenPanel>(
    panel: &P,
    mount: &mut Option<Mount>,
    appearance: &Entity<Appearance>,
    title: &str,
    window: &mut Window,
    cx: &mut Context<'_, P>,
) -> AnyElement {
    let mount = mount.get_or_insert_with(|| start(title, window, cx));
    let theme = theme_json(&crate::nsh_look::tokens(appearance.read(cx), None, cx));
    if mount.theme != theme {
        if let Err(e) = mount.view.update(cx, |v, cx| v.set_theme_json(&theme, cx)) {
            log::warn!("widget screen theme: {e}");
        }
        mount.theme = theme;
    }
    let screen = shown(panel, cx);
    if mount.sent.as_ref() != Some(&screen) {
        send(&mount.view.read(cx).host(), "", Some(&screen));
        mount.sent = Some(screen);
    }
    div()
        .size_full()
        .child(mount.view.clone())
        .into_any_element()
}

fn start<P: ScreenPanel>(title: &str, window: &mut Window, cx: &mut Context<'_, P>) -> Mount {
    let options = AppOptions {
        inline_root: true,
        app_id: APP_ID.to_owned(),
        title: title.to_owned(),
        ..AppOptions::default()
    };
    let view = cx.new(|cx| AppView::new(options, window, cx));
    let (tx, rx) = async_channel::unbounded::<Action>();
    // On the engine thread: hand the press to the panel.
    view.read(cx).host().handle(ACT_POST, move |call| {
        match serde_json::from_value::<Act>(call.data().clone()) {
            Ok(act) => {
                let _ = tx.try_send(act.action);
            }
            // Not the parse error itself: it can quote what was posted,
            // which may be a masked box's text.
            Err(_) => log::warn!("{ACT_POST}: a press the desk cannot read"),
        }
    });
    view.read(cx).load(NshApp::Rust(tracking::root()));
    let acts = cx.spawn_in(window, async move |this, cx| {
        while let Ok(action) = rx.recv().await {
            if this
                .update_in(cx, |this, window, cx| this.act(action, window, cx))
                .is_err()
            {
                break;
            }
        }
    });
    Mount {
        view,
        sent: None,
        theme: String::new(),
        _acts: acts,
    }
}

/// Sends what the widget `key` shows (`None`: it is gone) over `host`.
pub fn send(host: &nsh_engine::HostChannel, key: &str, screen: Option<&Screen>) {
    let shown = Shown {
        key: key.to_owned(),
        screen: screen.cloned(),
    };
    match serde_json::to_value(shown) {
        Ok(data) => {
            if let Err(e) = host.send(SCREEN_EVENT, data) {
                log::warn!("{SCREEN_EVENT}: {e}");
            }
        }
        Err(e) => log::warn!("{SCREEN_EVENT}: {e}"),
    }
}

/// A widget drawn by an NSH screen, as the NSH shell feeds it.
pub trait Feed {
    /// What its screen shows now.
    fn screen(&self, cx: &App) -> Screen;
    /// Hands a press on its screen to the widget.
    fn act(&self, action: Action, window: &mut Window, cx: &mut App);
    /// Calls `changed` whenever the widget may show something new.
    fn watch(&self, changed: Box<dyn Fn(&mut App)>, cx: &mut App) -> Subscription;
    /// Tells the widget whether the shell shows it.
    fn show(&self, on: bool, cx: &mut App);
}

impl<P: ScreenPanel> Feed for Entity<P> {
    fn screen(&self, cx: &App) -> Screen {
        shown(self.read(cx), cx)
    }

    fn act(&self, action: Action, window: &mut Window, cx: &mut App) {
        self.update(cx, |p, cx| p.act(action, window, cx));
    }

    fn watch(&self, changed: Box<dyn Fn(&mut App)>, cx: &mut App) -> Subscription {
        cx.observe(self, move |_, cx| changed(cx))
    }

    fn show(&self, on: bool, cx: &mut App) {
        self.update(cx, |p, cx| {
            if p.on_show().is_some_and(|shown| shown.tell(on)) {
                cx.notify();
            }
        });
    }
}

/// The feed of `panel`, when an NSH screen draws it. A widget left out here
/// would still draw, on a surface of its own with a window's ground.
pub fn feed(panel: &Arc<dyn BasePanelView>) -> Option<Rc<dyn Feed>> {
    use crate::panels::{
        agent, arbitrage, assistant, automation, basket, brief, calculator, chain, chart, coming,
        commodities, company, covered_calls, crypto, dates, depth, flow, group_stop, heatmap,
        ladder, market_view, news, open_interest, orders, overnight_risk, parts, past, payoff, pnl,
        pomodoro, portfolio, positions, price_alerts, rebalance, replay, safety, scalper, scanner,
        straddle, strategy, study, ticket, video, watchlists,
    };
    macro_rules! first_of {
        ($view:expr; $($panel:ty),+ $(,)?) => {{
            let view = $view;
            $(let view = match view.downcast::<$panel>() {
                Ok(e) => return Some(Rc::new(e)),
                Err(view) => view,
            };)+
            let _ = view;
            None
        }};
    }
    first_of!(panel.view(); agent::AgentPanel,
        arbitrage::ArbitragePanel,
        assistant::AssistantPanel,
        automation::AutomationPanel,
        basket::BasketPanel,
        brief::BriefPanel,
        calculator::CalculatorPanel,
        chain::ChainPanel,
        chart::ChartPanel,
        coming::ComingPanel,
        commodities::CommoditiesPanel,
        company::CompanyPanel,
        covered_calls::CoveredCallsPanel,
        crypto::CryptoPanel,
        price_alerts::PriceAlertsPanel,
        rebalance::RebalancePanel,
        replay::ReplayPanel,
        group_stop::GroupStopPanel,
        dates::DatesPanel,
        depth::DepthPanel,
        heatmap::HeatmapPanel,
        ladder::LadderPanel,
        flow::FlowPanel,
        market_view::MarketPanel,
        news::NewsPanel,
        open_interest::OpenInterestPanel,
        orders::OrdersPanel,
        parts::PartsPanel,
        overnight_risk::OvernightRiskPanel,
        past::PastPanel,
        payoff::PayoffPanel,
        pnl::PnlPanel,
        pomodoro::PomodoroPanel,
        portfolio::PortfolioPanel,
        positions::PositionsPanel,
        safety::SafetyPanel,
        scalper::ScalperPanel,
        scanner::ScannerPanel,
        straddle::StraddlePanel,
        strategy::StrategyPanel,
        study::StudyPanel,
        ticket::TicketPanel,
        video::VideoPanel,
        watchlists::WatchlistsPanel,)
}

/// The theme token of link colour `colour` ([`theme::link_token`]), none
/// when the widget is not linked.
#[must_use]
pub fn link_token(colour: LinkColour) -> Option<String> {
    if colour == LinkColour::Unlinked {
        return None;
    }
    let name = serde_json::to_value(colour).ok()?.as_str()?.to_owned();
    Some(theme::link_token(&name))
}

/// The colour of a state's tone.
#[must_use]
pub const fn tone(tone: StateTone) -> Tone {
    match tone {
        StateTone::Plain => Tone::Plain,
        StateTone::Good => Tone::Good,
        StateTone::Warn => Tone::Warn,
        StateTone::Bad => Tone::Bad,
    }
}

/// A board with only an empty widget's heading and how to fill it.
#[must_use]
pub fn empty_board(art: Art, heading: &str, detail: &str) -> Board {
    Board {
        body: Body::Empty {
            heading: heading.to_owned(),
            detail: detail.to_owned(),
            art,
        },
        ..Board::default()
    }
}

/// A Practice account's part as a board: the heading and when it was read
/// over the rows, each made into cells by `cells`, or the line that says
/// why there are none. Every figure is in the numbers typeface, the first
/// column takes the room the others leave.
#[must_use]
pub fn practice_board<R>(
    sheet: Sheet<R>,
    first: &str,
    columns: &[(&str, f32)],
    cells: impl Fn(R) -> Vec<Cell>,
) -> Board {
    let column = |title: &str, width: f32, grow: bool| Column {
        title: title.to_owned(),
        width,
        grow,
        numbers: true,
        ..Column::default()
    };
    let body = match sheet.body {
        Err(why) => Body::Note {
            text: why.to_owned(),
        },
        Ok(rows) => Body::Table(Table {
            columns: std::iter::once(column(first, 140., true))
                .chain(columns.iter().map(|&(t, w)| column(t, w, false)))
                .collect(),
            rows: rows.into_iter().map(cells).collect(),
        }),
    };
    Board {
        heading: Some(Heading {
            title: sheet.title.to_owned(),
            read_at: sheet.read_at,
        }),
        body,
        ..Board::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_widget_is_seen_while_the_shell_shows_it_and_once_for_each_drawing() {
        let mut shown = OnShow::default();
        assert!(!shown.seen());
        shown.drawn();
        assert!(shown.seen());
        assert!(!shown.seen());
        assert!(shown.tell(true));
        assert!(!shown.tell(true));
        assert!(shown.seen());
        assert!(shown.seen());
        assert!(shown.tell(false));
        assert!(!shown.seen());
    }
    use flinttrade_view::words::practice as w;

    #[::core::prelude::v1::test]
    fn a_practice_part_not_read_shows_why_and_no_row() {
        let board = practice_board(
            crate::practice_sheet::positions(None),
            w::SYMBOL,
            &[(w::NET, 64.)],
            |_| Vec::new(),
        );
        assert_eq!(
            board.heading.as_ref().map(|h| h.title.as_str()),
            Some(w::POSITIONS)
        );
        assert_eq!(
            board.body,
            Body::Note {
                text: w::NOT_READ.to_owned()
            }
        );
    }

    /// Every widget an NSH screen draws is fed by the desk's own surface.
    #[::core::prelude::v1::test]
    fn every_widget_with_a_screen_has_its_feed() {
        let here = include_str!("screen_host.rs");
        let fed = here
            .split_once("first_of!(panel.view();")
            .and_then(|(_, rest)| rest.split_once(")\n}"))
            .expect("the list")
            .0;
        let panels = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/panels");
        let mut seen = 0;
        for file in std::fs::read_dir(panels).expect("the panels") {
            let path = file.expect("a file").path();
            // A folder holds the parts of a panel beside it.
            if path.is_dir() {
                continue;
            }
            let source = std::fs::read_to_string(path).expect("source");
            for rest in source.split("impl ScreenPanel for ").skip(1) {
                let name = rest.split_whitespace().next().expect("a name");
                assert!(fed.contains(&format!("::{name},")), "{name} has no feed");
                seen += 1;
            }
        }
        assert!(seen > 20, "{seen}");
    }

    #[::core::prelude::v1::test]
    fn a_link_colour_names_its_token_and_unlinked_none() {
        assert_eq!(link_token(LinkColour::Blue).as_deref(), Some("link-blue"));
        assert_eq!(link_token(LinkColour::Unlinked), None);
    }

    #[::core::prelude::v1::test]
    fn state_tones_keep_their_meaning() {
        assert_eq!(tone(StateTone::Good), Tone::Good);
        assert_eq!(tone(StateTone::Bad), Tone::Bad);
        assert_eq!(tone(StateTone::Warn), Tone::Warn);
        assert_eq!(tone(StateTone::Plain), Tone::Plain);
    }
}
