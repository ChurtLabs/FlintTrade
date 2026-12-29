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

use crate::look::Appearance;
use crate::practice_sheet::Sheet;

/// The id the widgets' NSH surfaces run under.
const APP_ID: &str = "com.churtlabs.flinttrade.desk.widget";

/// A widget drawn by an NSH screen.
pub trait ScreenPanel: Render + Sized {
    /// What its screen shows now.
    fn screen(&self, cx: &App) -> Screen;

    /// What a press on its screen does.
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>);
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
    let screen = panel.screen(cx);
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
}

impl<P: ScreenPanel> Feed for Entity<P> {
    fn screen(&self, cx: &App) -> Screen {
        self.read(cx).screen(cx)
    }

    fn act(&self, action: Action, window: &mut Window, cx: &mut App) {
        self.update(cx, |p, cx| p.act(action, window, cx));
    }

    fn watch(&self, changed: Box<dyn Fn(&mut App)>, cx: &mut App) -> Subscription {
        cx.observe(self, move |_, cx| changed(cx))
    }
}

/// The feed of `panel`, when an NSH screen draws it.
pub fn feed(panel: &Arc<dyn BasePanelView>) -> Option<Rc<dyn Feed>> {
    use crate::panels::{
        agent, assistant, automation, basket, calculator, chain, chart, coming, depth, heatmap,
        news, open_interest, orders, payoff, pnl, pomodoro, portfolio, positions, safety, scalper,
        straddle, strategy, ticket, video, watchlists,
    };
    let view = panel.view();
    let view = match view.downcast::<positions::PositionsPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<portfolio::PortfolioPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<orders::OrdersPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<pnl::PnlPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<safety::SafetyPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<news::NewsPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<calculator::CalculatorPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<pomodoro::PomodoroPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<watchlists::WatchlistsPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<heatmap::HeatmapPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<payoff::PayoffPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<strategy::StrategyPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<depth::DepthPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<open_interest::OpenInterestPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<basket::BasketPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<straddle::StraddlePanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<chart::ChartPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<scalper::ScalperPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<chain::ChainPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<assistant::AssistantPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<ticket::TicketPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<automation::AutomationPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<agent::AgentPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    let view = match view.downcast::<video::VideoPanel>() {
        Ok(e) => return Some(Rc::new(e)),
        Err(view) => view,
    };
    match view.downcast::<coming::ComingPanel>() {
        Ok(e) => Some(Rc::new(e)),
        Err(_) => None,
    }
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
