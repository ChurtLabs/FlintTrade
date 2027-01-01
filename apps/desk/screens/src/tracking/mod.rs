//! The tracking and utility widgets on NSH: positions, orders and the P&L
//! dashboard ([`board`]), safety ([`safety`]), news ([`news`]), the
//! calculator ([`calculator`]), the pomodoro timer ([`pomodoro`]), the
//! watchlists ([`watchlists`]), the heatmap ([`heatmap`]), and the options
//! widgets: payoff and the strategy builder ([`payoff`]), depth
//! ([`depth`]), open interest ([`open_interest`]), the basket
//! ([`basket`]) and the straddle ([`straddle`]), with their small plots
//! ([`plot`]) and the parts they share ([`options`]); the candle chart
//! ([`candles`]), a past day replayed ([`replay`]), the Scalper
//! ([`scalper`]), the option chain
//! ([`chain`]), the Assistant ([`assistant`]), the order ticket
//! ([`ticket`]), and pages of blocks ([`page`]): the automation and video
//! widgets, the placeholder for a widget this desk does not know, and the
//! desk's windows.
//!
//! The host keeps each widget's state and works out what it shows, worded
//! and formatted, as a [`Screen`]; it sends it in event [`SCREEN_EVENT`]
//! ([`Shown`], keyed by the widget) each time it changes. A press the host
//! acts on (the kill switch, a news topic, a calculator key, the timer's
//! buttons, a watchlist's menus and rows, a heatmap's tiles, an options
//! widget's views, steppers and basket legs, what the pointer does on a
//! chart, the Scalper's orders, strikes and lots, the chain's controls and
//! a press on one of its prices, the Assistant's Send, Stop and New chat,
//! the order ticket's pick, side, lots, Live limit and Send) posts an
//! [`Act`] as
//! [`ACT_POST`], with the widget's key. The screens keep nothing of their
//! own but what the host sent last, so a widget keeps its state wherever
//! it is drawn. Nothing here places an order: the safety screen's kill
//! switch only asks the host to turn the desk's switch, and the basket's
//! Place basket, the Scalper's Buy and Sell (and its hotkeys) and the order
//! ticket's Send only ask the host to hand their orders to the order gate,
//! which decides. The order ticket shows Live locked and posts no Send in
//! Live, whatever the host sent.
//!
//! A screen is shown two ways:
//!
//! - inside the NSH shell's dock, by the widget's key, beside widgets the
//!   host still draws itself ([`crate::shell`]);
//! - on a surface of its own ([`root`]), one widget per surface, as the
//!   GPUI Kit desk mounts it in a widget there (the key is then empty).

pub mod assistant;
pub mod basket;
pub mod board;
pub mod calculator;
pub mod candles;
pub mod chain;
pub mod charges;
pub mod depth;
pub mod heatmap;
pub mod ladder;
pub mod news;
pub mod open_interest;
pub mod options;
pub mod order_note;
pub mod page;
pub mod payoff;
pub mod plot;
pub mod pomodoro;
pub mod prose;
pub mod replay;
pub mod safety;
pub mod scalper;
pub mod script;
pub mod straddle;
pub mod ticket;
pub mod watchlists;
pub mod workbench;

use nsh_base::{button, switch, theme};
use nsh_core::JsonValue;
use nsh_core::element::Root;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

pub use assistant::Assistant;
pub use basket::Basket;
pub use board::Board;
pub use calculator::Calculator;
pub use candles::{CandleChart, CandleWidget, ChartInput};
pub use chain::Chain;
pub use depth::Depth;
pub use heatmap::Heatmap;
pub use ladder::Ladder;
pub use news::News;
pub use open_interest::OpenInterest;
pub use options::{
    Chart, Choice, Choices, Dial, Figure, Group, Key, LegEdit, Notice, Stepper, Swatch,
};
pub use page::Page;
pub use payoff::{Payoff, Strategy};
pub use pomodoro::Pomodoro;
pub use replay::Replay;
pub use safety::Safety;
pub use scalper::Scalper;
pub use straddle::Straddle;
pub use ticket::{TicketAction, TicketForm};
pub use watchlists::Watchlists;

/// The event that carries a [`Shown`] from the host.
pub const SCREEN_EVENT: &str = "flinttrade.tracking";

/// The post that carries an [`Act`] to the host.
pub const ACT_POST: &str = "flinttrade.tracking.act";

/// A tracking widget on a surface of its own, for a host to load. It
/// declares the one host post it makes, [`ACT_POST`]: NSH refuses a post
/// its root has not declared, and this root may make no other.
#[must_use]
pub fn root() -> Root {
    let mut capabilities = nsh_core::access::Capabilities::default();
    capabilities.host = vec![ACT_POST.to_owned()];
    Root::of::<TrackingScreen>().capabilities(capabilities)
}

/// What one widget shows, as the host sends it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    /// The widget's key: its key in the shell's dock, or empty on a surface
    /// of its own.
    pub key: String,
    /// What it shows; `None` once the widget is gone.
    pub screen: Option<Screen>,
}

/// What a tracking widget shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Screen {
    /// Positions, orders or the P&L dashboard.
    Board(Board),
    /// The kill switch, the MTM breaker and the limits.
    Safety(Safety),
    /// The news.
    News(News),
    /// The calculator.
    Calculator(Calculator),
    /// The pomodoro timer (boxed: the largest).
    Pomodoro(Box<Pomodoro>),
    /// The watchlists.
    Watchlists(Watchlists),
    /// The heatmap.
    Heatmap(Heatmap),
    /// An options widget's heading and how to fill it, in place of its
    /// figures.
    Notice(Notice),
    /// The payoff widget.
    Payoff(Box<Payoff>),
    /// The strategy builder.
    Strategy(Box<Strategy>),
    /// The depth widget.
    Depth(Box<Depth>),
    /// The order ladder.
    Ladder(Box<Ladder>),
    /// The open interest widget.
    OpenInterest(Box<OpenInterest>),
    /// The basket.
    Basket(Box<Basket>),
    /// The straddle widget.
    Straddle(Box<Straddle>),
    /// The chart widget.
    Candles(Box<CandleWidget>),
    /// A past day's chart beside its controls.
    Replay(Box<Replay>),
    /// The Scalper.
    Scalper(Box<Scalper>),
    /// The option chain.
    Chain(Box<Chain>),
    /// The Assistant.
    Assistant(Box<Assistant>),
    /// The order ticket.
    Ticket(Box<TicketForm>),
    /// A page of blocks: the automation and video widgets, the placeholder
    /// for a widget this desk does not know, and the desk's windows.
    Page(Box<Page>),
}

/// Which screen, without its figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Board,
    Safety,
    News,
    Calculator,
    Pomodoro,
    Watchlists,
    Heatmap,
    Notice,
    Payoff,
    Strategy,
    Depth,
    Ladder,
    OpenInterest,
    Basket,
    Straddle,
    Candles,
    Replay,
    Scalper,
    Chain,
    Assistant,
    Ticket,
    Page,
}

impl Screen {
    const fn kind(&self) -> Kind {
        match self {
            Self::Board(_) => Kind::Board,
            Self::Safety(_) => Kind::Safety,
            Self::News(_) => Kind::News,
            Self::Calculator(_) => Kind::Calculator,
            Self::Pomodoro(_) => Kind::Pomodoro,
            Self::Watchlists(_) => Kind::Watchlists,
            Self::Heatmap(_) => Kind::Heatmap,
            Self::Notice(_) => Kind::Notice,
            Self::Payoff(_) => Kind::Payoff,
            Self::Strategy(_) => Kind::Strategy,
            Self::Depth(_) => Kind::Depth,
            Self::Ladder(_) => Kind::Ladder,
            Self::OpenInterest(_) => Kind::OpenInterest,
            Self::Basket(_) => Kind::Basket,
            Self::Straddle(_) => Kind::Straddle,
            Self::Candles(_) => Kind::Candles,
            Self::Replay(_) => Kind::Replay,
            Self::Scalper(_) => Kind::Scalper,
            Self::Chain(_) => Kind::Chain,
            Self::Assistant(_) => Kind::Assistant,
            Self::Ticket(_) => Kind::Ticket,
            Self::Page(_) => Kind::Page,
        }
    }
}

/// A press the host acts on, from the widget `key`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Act {
    /// The widget's key, as [`Shown::key`].
    pub key: String,
    /// What was pressed.
    pub action: Action,
}

/// What was pressed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Safety: one of the kill switch's buttons.
    KillSwitch {
        /// What it asks for.
        press: safety::KillPress,
    },
    /// News: a topic tab, by its index in [`News::topics`].
    Topic {
        /// The index.
        index: usize,
    },
    /// News: the linked-instrument-only box.
    LinkedOnly {
        /// Ticked.
        on: bool,
    },
    /// Calculator: a key of the pad, by its index in [`Calculator::keys`].
    Key {
        /// The index.
        index: usize,
    },
    /// Calculator: a key typed while it has the focus, as the web names it
    /// (`Enter`, `Backspace`, or the character), with whether Ctrl, Alt or
    /// the platform key was held.
    Typed {
        /// The key.
        key: String,
        /// A shortcut's modifier was held.
        held: bool,
    },
    /// Pomodoro: a period's tab, by its index in [`Pomodoro::phases`].
    Phase {
        /// The index.
        index: usize,
    },
    /// Pomodoro: the settings button.
    Settings,
    /// Pomodoro: a setting's minus or plus, by its index in
    /// [`pomodoro::SettingsSection::fields`].
    Step {
        /// The field's index.
        field: usize,
        /// `-1` or `1`.
        by: i32,
    },
    /// Pomodoro: the auto-start breaks switch.
    AutoBreaks {
        /// On.
        on: bool,
    },
    /// Pomodoro: the auto-start focus switch.
    AutoFocus {
        /// On.
        on: bool,
    },
    /// Pomodoro: back to the usual times.
    UsualTimes,
    /// Pomodoro: reset the period.
    Reset,
    /// Pomodoro: start, or pause while it runs.
    StartPause,
    /// Pomodoro: on to the next period.
    Skip,
    /// Watchlists: open a list's tab, by its index in
    /// [`watchlists::Lists::tabs`].
    OpenList {
        /// The index.
        index: usize,
    },
    /// Watchlists: add a watchlist.
    AddList,
    /// Watchlists: add a scan view of the saved scan `key`.
    AddScanView {
        /// The scan's key, as the menu named it.
        key: String,
    },
    /// Watchlists: rename the open list (its tab becomes a field).
    StartRename,
    /// Watchlists: the open list's new name, typed in its tab.
    Rename {
        /// The name.
        name: String,
    },
    /// Watchlists: remove the open list.
    RemoveList,
    /// Watchlists: look up the shares `text` finds, or none when it is
    /// empty.
    FindShare {
        /// What was typed.
        text: String,
    },
    /// Watchlists: add the symbol `key` to the open list.
    AddSymbol {
        /// The symbol's key, as the menu named it.
        key: String,
    },
    /// Watchlists and heatmap: show the symbol `key` on the widget's link
    /// colour.
    Follow {
        /// The symbol's key, as its row or tile named it.
        key: String,
    },
    /// Watchlists: move the symbol `key` up or down the open list.
    MoveSymbol {
        /// The symbol's key.
        key: String,
        /// Up (else down).
        up: bool,
    },
    /// Watchlists: remove the symbol `key` from the open list.
    RemoveSymbol {
        /// The symbol's key.
        key: String,
    },
    /// Heatmap: show a source, by its index in [`heatmap::Map::sources`].
    Source {
        /// The index.
        index: usize,
    },
    /// Heatmap: each tile as large as its company, or all the same.
    TileSize {
        /// As large as its company.
        by_size: bool,
    },
    /// Heatmap: a sector's tiles together, or not.
    BySector {
        /// Together.
        on: bool,
    },
    /// An options widget: a choice of a row, by its place in the row.
    Choose {
        /// The row.
        group: Group,
        /// The choice's place.
        index: usize,
    },
    /// An options widget: a stepper's minus or plus.
    Nudge {
        /// What it moves.
        dial: Dial,
        /// `-1` or `1`.
        by: i32,
    },
    /// Strategy builder: put its legs in the basket.
    AddToBasket,
    /// Basket: an edit of the leg `id`.
    EditLeg {
        /// The leg's id.
        id: u64,
        /// What changes.
        edit: LegEdit,
    },
    /// Basket: take every leg out.
    ClearBasket,
    /// Basket: hand every leg to the host's order gate.
    PlaceBasket,
    /// A chart: what the pointer did on it, by its place in the widget
    /// ([`CandleChart::chart`]).
    Chart {
        /// Which chart.
        chart: usize,
        /// What the pointer did.
        input: ChartInput,
    },
    /// Scalper: buy or sell a side, from a button or a hotkey. Only a
    /// request: the host's order gate decides.
    Trade {
        /// The call or the put.
        leg: scalper::Leg,
        /// Buy or sell.
        side: scalper::Side,
        /// From a hotkey.
        hotkey: bool,
    },
    /// Scalper: move a side's strike `steps` strikes, or to the money for
    /// none.
    Strike {
        /// The call or the put.
        leg: scalper::Leg,
        /// How many strikes, up or down; zero for the money.
        steps: i32,
    },
    /// Scalper: a side's lots, as typed.
    Lots {
        /// The call or the put.
        leg: scalper::Leg,
        /// What was typed.
        text: String,
    },
    /// Scalper: a side's lots one fewer or one more.
    LotsBy {
        /// The call or the put.
        leg: scalper::Leg,
        /// `-1` or `1`.
        by: i32,
    },
    /// Option chain: a press on a price, by its row's place in the table
    /// and the option. The host adds that option to the basket.
    Pick {
        /// The row's place.
        row: usize,
        /// The call or the put.
        side: chain::OptionSide,
    },
    /// Option chain: add an option to the basket as a bought or a sold leg,
    /// by its row's place. No order: the basket holds it until it is placed.
    AddLeg {
        /// The row's place.
        row: usize,
        /// The call or the put.
        side: chain::OptionSide,
        /// A sold leg, else a bought one.
        sell: bool,
    },
    /// Option chain: one of its switches.
    Flip {
        /// Which.
        flag: chain::Flag,
    },
    /// Order ladder: buy or sell at a row's price. Only a request: the
    /// host's order gate decides.
    Rung {
        /// Buy or sell.
        side: scalper::Side,
        /// The row's price, as [`ladder::Rung::key`] writes it.
        price: String,
    },
    /// Order ladder: cancel the user's own orders on one side of a row.
    RungCancel {
        /// Buy or sell.
        side: scalper::Side,
        /// The row's price.
        price: String,
    },
    /// Assistant: send the box's text. Only a request: the host sends it
    /// when it can and says so ([`Assistant::cleared`]).
    Send {
        /// The text.
        text: String,
    },
    /// Assistant: stop the answer being written.
    Stop,
    /// Assistant: forget the conversation.
    NewChat,
    /// Order ticket: what the user did on it. Only a request: the host
    /// decides, and Send goes to its order gate. The ticket posts no Send
    /// in Live.
    Ticket {
        /// What the user did.
        ticket: TicketAction,
    },
    /// A page: a button, a tab or a cell that presses, by its id.
    Press {
        /// The id.
        id: String,
    },
    /// A page: a switch, by its id.
    Check {
        /// The id.
        id: String,
        /// On.
        on: bool,
    },
    /// A page, or an order's note ([`order_note::ID`]): what is now in the
    /// box `id`. For a masked box this is the
    /// secret being typed: the host keeps it in memory only, and never
    /// sends it back or logs it.
    Field {
        /// The box's id: its block's.
        id: String,
        /// Its text.
        text: String,
    },
}

impl Action {
    /// The act without the text of a box, for a log line.
    #[must_use]
    pub fn quiet(&self) -> String {
        match self {
            Self::Field { id, .. } => format!("field {id}"),
            Self::Send { .. } => "send".to_owned(),
            other => format!("{other:?}"),
        }
    }
}

/// The colour of a word or a figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Main text.
    #[default]
    Plain,
    /// Secondary text.
    Muted,
    /// A rise, a profit, a fill.
    Up,
    /// A fall, a loss, a refusal.
    Down,
    /// Working, or done.
    Good,
    /// To be checked.
    Warn,
    /// Not working, or refused.
    Bad,
}

/// The colour of `tone` in the host's theme.
#[must_use]
pub fn ink(tone: Tone) -> AdaptiveColor {
    let t = theme();
    let token = |name: &str, fallback: AdaptiveColor| t.color(name).unwrap_or(fallback);
    match tone {
        Tone::Plain => t.foreground,
        Tone::Muted => t.muted_foreground,
        Tone::Up => token(crate::theme::UP_TOKEN, t.primary),
        Tone::Down => token(crate::theme::DOWN_TOKEN, t.destructive),
        Tone::Good => token(crate::theme::GOOD_TOKEN, t.primary),
        Tone::Warn => token(crate::theme::WARN_TOKEN, t.muted_foreground),
        Tone::Bad => token(crate::theme::BAD_TOKEN, t.destructive),
    }
}

/// The host's numbers typeface (empty: NSH's own).
pub(crate) fn numbers() -> SharedString {
    theme().font_mono.clone().unwrap_or_default()
}

/// The typeface of code, where every character has the same width.
pub(crate) fn code() -> SharedString {
    flinttrade_view::theme::type_faces::GEIST_MONO.into()
}

/// Code is drawn as it is typed: joined up, `>=` hides the space before it.
pub(crate) const CODE_FEATURES: &str = "'liga' off, 'calt' off";

/// What the host sent last; one per surface.
#[derive(Clone, Default, PartialEq)]
struct Last(Option<Screen>);

/// A tracking widget on a surface of its own: the root [`root`] loads.
#[component]
pub fn TrackingScreen() -> impl IntoElement {
    workbench::register();
    let last = global::<Last>();
    on_host_event(
        SCREEN_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<Shown>(data.clone()) {
            Ok(shown) => last.set(Last(shown.screen)),
            Err(e) => log::warn!("{SCREEN_EVENT}: {e}"),
        },
    );
    let screen = computed(move || last.with(|Last(s)| s.clone()));
    view()
        .flex_1()
        .bg(move || crate::chrome::token(crate::look::LOOK_TOKENS.window))
        .text_color(move || theme().foreground)
        .child(draw(String::new(), screen))
}

/// The screen `screen` holds, for the widget `key`: drawn again only when
/// the kind of screen changes; within one kind, each part follows its own
/// figures.
#[must_use]
pub fn draw(key: String, screen: Memo<Option<Screen>>) -> AnyElement {
    let kind = computed(move || screen.with(|s| s.as_ref().map(Screen::kind)));
    dynamic(move || {
        let key = key.clone();
        match kind.get() {
            None => view().into_element(),
            Some(Kind::Board) => board::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Board(b)) => b,
                    _ => Board::default(),
                }),
            ),
            Some(Kind::Safety) => safety::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Safety(s)) => s,
                    _ => Safety::default(),
                }),
            ),
            Some(Kind::News) => news::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::News(n)) => n,
                    _ => News::default(),
                }),
            ),
            Some(Kind::Calculator) => calculator::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Calculator(c)) => c,
                    _ => Calculator::default(),
                }),
            ),
            Some(Kind::Pomodoro) => pomodoro::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Pomodoro(p)) => *p,
                    _ => Pomodoro::default(),
                }),
            ),
            Some(Kind::Watchlists) => watchlists::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Watchlists(w)) => w,
                    _ => Watchlists::default(),
                }),
            ),
            Some(Kind::Heatmap) => heatmap::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Heatmap(h)) => h,
                    _ => Heatmap::default(),
                }),
            ),
            Some(Kind::Notice) => {
                options::notice(computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Notice(n)) => n,
                    _ => Notice::default(),
                }))
            }
            Some(Kind::Payoff) => payoff::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Payoff(p)) => *p,
                    _ => Payoff::default(),
                }),
            ),
            Some(Kind::Strategy) => {
                let first = screen.with_untracked(Clone::clone);
                let Some(Screen::Strategy(first)) = first else {
                    return view().into_element();
                };
                payoff::draw_strategy(
                    key,
                    computed(move || match screen.with(Clone::clone) {
                        Some(Screen::Strategy(s)) => *s,
                        _ => (*first).clone(),
                    }),
                )
            }
            Some(Kind::Depth) => depth::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Depth(d)) => *d,
                    _ => Depth::default(),
                }),
            ),
            Some(Kind::Ladder) => ladder::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Ladder(l)) => *l,
                    _ => Ladder::default(),
                }),
            ),
            Some(Kind::OpenInterest) => {
                let first = screen.with_untracked(Clone::clone);
                let Some(Screen::OpenInterest(first)) = first else {
                    return view().into_element();
                };
                open_interest::draw(
                    key,
                    computed(move || match screen.with(Clone::clone) {
                        Some(Screen::OpenInterest(o)) => *o,
                        _ => (*first).clone(),
                    }),
                )
            }
            Some(Kind::Basket) => basket::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Basket(b)) => *b,
                    _ => Basket::default(),
                }),
            ),
            Some(Kind::Straddle) => {
                let first = screen.with_untracked(Clone::clone);
                let Some(Screen::Straddle(first)) = first else {
                    return view().into_element();
                };
                straddle::draw(
                    key,
                    computed(move || match screen.with(Clone::clone) {
                        Some(Screen::Straddle(s)) => *s,
                        _ => (*first).clone(),
                    }),
                )
            }
            Some(Kind::Candles) => {
                let first = screen.with_untracked(Clone::clone);
                let Some(Screen::Candles(first)) = first else {
                    return view().into_element();
                };
                candles::draw_widget(
                    key,
                    computed(move || match screen.with(Clone::clone) {
                        Some(Screen::Candles(c)) => *c,
                        _ => (*first).clone(),
                    }),
                )
            }
            Some(Kind::Replay) => replay::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Replay(r)) => *r,
                    _ => Replay::default(),
                }),
            ),
            Some(Kind::Scalper) => {
                let first = screen.with_untracked(Clone::clone);
                let Some(Screen::Scalper(first)) = first else {
                    return view().into_element();
                };
                scalper::draw(
                    key,
                    computed(move || match screen.with(Clone::clone) {
                        Some(Screen::Scalper(s)) => *s,
                        _ => (*first).clone(),
                    }),
                )
            }
            Some(Kind::Assistant) => assistant::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Assistant(a)) => *a,
                    _ => Assistant::default(),
                }),
            ),
            Some(Kind::Ticket) => ticket::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Ticket(t)) => *t,
                    _ => TicketForm::default(),
                }),
            ),
            Some(Kind::Page) => page::draw(
                key,
                computed(move || match screen.with(Clone::clone) {
                    Some(Screen::Page(p)) => *p,
                    _ => Page::default(),
                }),
            ),
            Some(Kind::Chain) => {
                let first = screen.with_untracked(Clone::clone);
                let Some(Screen::Chain(first)) = first else {
                    return view().into_element();
                };
                chain::draw(
                    key,
                    computed(move || match screen.with(Clone::clone) {
                        Some(Screen::Chain(c)) => *c,
                        _ => (*first).clone(),
                    }),
                )
            }
        }
    })
}

/// Posts `action` from the widget `key`.
fn post(key: &str, action: Action) {
    let act = Act {
        key: key.to_owned(),
        action,
    };
    match serde_json::to_value(&act) {
        Ok(data) => crate::link::tell(ACT_POST, data),
        Err(e) => log::warn!("{ACT_POST}: {e}"),
    }
}

/// The drawing over an empty widget's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Art {
    /// A box: no figures.
    #[default]
    Box,
    /// An open parcel: no orders.
    Orders,
    /// Boxes over water: no positions.
    Positions,
    /// Field glasses: nothing watched.
    Watch,
}

impl Art {
    const fn glyph(self) -> crate::icons::Glyph {
        use crate::icons::Glyph;
        match self {
            Self::Box => Glyph::Box,
            Self::Orders => Glyph::Parcel,
            Self::Positions => Glyph::Stacked,
            Self::Watch => Glyph::Glasses,
        }
    }
}

/// An empty widget's heading and how to fill it, centred.
fn empty_state(
    heading: impl Fn() -> String + 'static,
    detail: impl Fn() -> String + 'static,
) -> View {
    empty_with(Art::default(), heading, detail)
}

/// The same, under the drawing `art`.
fn empty_with(
    art: Art,
    heading: impl Fn() -> String + 'static,
    detail: impl Fn() -> String + 'static,
) -> View {
    let side = if art == Art::Box { 44.0 } else { 60.0 };
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_1()
        .p_4()
        .child(
            view()
                .pb_2()
                .child(crate::icons::icon_in(art.glyph(), side, || {
                    theme().muted_foreground
                })),
        )
        .child(
            text(heading)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .child(
            text(detail)
                .max_w(px(360.0))
                .text_center()
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
}

/// A widget's note at its foot.
fn foot_note(words: impl Fn() -> String + 'static) -> Text {
    text(words)
        .flex_none()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

/// A tab over a line: `chosen` bright with the line under it.
fn underline_tab(label: String, chosen: bool, on_press: impl Fn() + 'static) -> AnyElement {
    button()
        .selected(chosen)
        .flex_none()
        .flex_col()
        .justify_center()
        .h(px(30.0))
        .px_3()
        .relative()
        .on_press(on_press)
        .children(chosen.then(|| {
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .h(px(2.0))
                .bg(move || theme().foreground)
        }))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if chosen {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

/// A switch with its label after it.
fn labelled_switch(
    label: String,
    on: impl Fn() -> bool + Copy + 'static,
    on_change: impl Fn(bool) + 'static,
) -> AnyElement {
    switch()
        .checked(on)
        .accessibility_label(label.clone())
        .flex_row()
        .items_center()
        .gap_2()
        .track_class(
            "w-8 h-4 rounded-full bg-input checked:bg-primary flex-row items-center px-0.5",
        )
        .thumb_class("size-3 rounded-full bg-background checked:translate-x-4")
        .on_change(move |next: &bool| on_change(*next))
        .child(text(label).text_sm().text_color(move || theme().foreground))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn acts_name_themselves_in_words() {
        let act = Act {
            key: "w4".into(),
            action: Action::Step { field: 2, by: -1 },
        };
        assert_eq!(
            serde_json::to_value(&act).unwrap(),
            json!({ "key": "w4", "action": { "action": "step", "field": 2, "by": -1 } })
        );
        let typed = Act {
            key: String::new(),
            action: Action::Typed {
                key: "Enter".into(),
                held: false,
            },
        };
        let back: Act = serde_json::from_value(serde_json::to_value(&typed).unwrap()).unwrap();
        assert_eq!(back, typed);
    }

    #[test]
    fn a_screen_crosses_the_channel_by_its_kind() {
        let shown = Shown {
            key: "w2".into(),
            screen: Some(Screen::Calculator(Calculator::default())),
        };
        let json = serde_json::to_value(&shown).unwrap();
        assert_eq!(json["screen"]["kind"], "calculator");
        assert_eq!(serde_json::from_value::<Shown>(json).unwrap(), shown);
        let gone = Shown {
            key: "w2".into(),
            screen: None,
        };
        assert_eq!(serde_json::to_value(&gone).unwrap()["screen"], json!(null));
    }
}
