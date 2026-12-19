//! The watchlists widget: the desk's watchlists as tabs, each row with its
//! last price, change and change %. A fixed list is edited here (add,
//! remove and move symbols; add, rename and remove lists); a scan view
//! lists the symbols that match a saved scan now, worked out with the
//! core's scan conditions on the market's candles. In Practice with Upstox
//! connected the prices are live ([`crate::live`]); a symbol with no live
//! price (a test stock, or a strike Upstox does not list for the nearest
//! expiry) shows dashes. Scan views need the test market's candle history,
//! so with live prices they list no matches yet. With no prices at all the
//! widget shows its empty state.
//!
//! Clicking a row shows its symbol on the widget's link colour. The
//! watchlists themselves live in the [`WatchStore`] every widget shares,
//! saved beside the layout; the widget keeps only which list is open and
//! its link colour. Nothing here places an order.

use flinttrade_core::codes::OptionKind;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    feed::STRIKE_STEP,
    instrument::Instrument,
    quotes,
    scan_view::ScanCache,
    watchlist::{self, AddRefused, Watchlist, Watchlists},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Watchlists";

/// How many strikes either side of the money the Add symbol menu offers.
const STRIKES_EACH_SIDE: i64 = 2;

/// The list a widget saved, if any.
fn saved_list(saved: Option<&Value>) -> Option<u32> {
    saved
        .and_then(|v| v.get("list"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

/// The options the Add symbol menu offers: calls and puts at the money and
/// [`STRIKES_EACH_SIDE`] strikes either side of it.
fn option_choices(atm: f64) -> Vec<Instrument> {
    #[allow(clippy::cast_possible_truncation)]
    let step_size = STRIKE_STEP as i64;
    #[allow(clippy::cast_possible_truncation)]
    let atm = (atm / STRIKE_STEP).round() as i64 * step_size;
    (-STRIKES_EACH_SIDE..=STRIKES_EACH_SIDE)
        .filter_map(|step| u32::try_from(atm + step * step_size).ok())
        .filter(|&strike| strike > 0)
        .flat_map(|strike| {
            [
                Instrument::option(OptionKind::Call, strike),
                Instrument::option(OptionKind::Put, strike),
            ]
        })
        .collect()
}

/// The watchlists panel.
pub struct WatchlistsPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The open list's id; the first list when it is gone.
    list: Option<u32>,
    scans: ScanCache,
    renaming: Option<(Entity<InputState>, Subscription)>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl WatchlistsPanel {
    /// A watchlists widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&h.market, |_, _, cx| cx.notify()),
            cx.observe(&h.watch, |_, _, cx| cx.notify()),
            cx.observe(&h.links, |_, _, cx| cx.notify()),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            list: saved_list(saved),
            scans: ScanCache::default(),
            renaming: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The open list's id, as it stands now.
    fn open_id(&self, cx: &App) -> Option<u32> {
        self.h
            .watch
            .read(cx)
            .lists
            .list_or_first(self.list)
            .map(|l| l.id)
    }

    fn open(&mut self, id: u32, cx: &mut Context<'_, Self>) {
        if self.list != Some(id) {
            self.list = Some(id);
            self.renaming = None;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// Changes the watchlists and saves them.
    fn change<R>(
        &self,
        change: impl FnOnce(&mut Watchlists) -> R,
        changed: impl Fn(&R) -> bool,
        cx: &mut Context<'_, Self>,
    ) -> R {
        self.h
            .watch
            .update(cx, |w, cx| w.change(change, changed, cx))
    }

    fn add_list(&mut self, scan: Option<u32>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let added = self.change(
            |w| match scan {
                Some(scan) => w.add_scan_view(scan),
                None => w.add_list(),
            },
            Option::is_some,
            cx,
        );
        match added {
            Some(id) => self.open(id, cx),
            None => window.push_notification(Notification::warning(desk::WATCHLIST_LIMIT), cx),
        }
    }

    fn remove_list(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.remove_list(id), |r| *r, cx);
            self.list = None;
            self.renaming = None;
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(id) = self.open_id(cx) else {
            return;
        };
        let name = self
            .h
            .watch
            .read(cx)
            .lists
            .list(id)
            .map(|l| l.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let sub = cx.subscribe_in(
            &input,
            window,
            move |this: &mut Self, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let name = input.read(cx).value().to_string();
                    this.change(|w| w.rename(id, &name), |r| *r, cx);
                    this.renaming = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        input.update(cx, |i, cx| i.focus(window, cx));
        self.renaming = Some((input, sub));
        cx.notify();
    }

    fn add_item(
        &mut self,
        instrument: Instrument,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(id) = self.open_id(cx) else {
            return;
        };
        let added = self.change(|w| w.add_item(id, instrument), Result::is_ok, cx);
        if let Err(refused) = added {
            let note: AddRefused = refused;
            window.push_notification(Notification::warning(note.words()), cx);
        }
    }

    fn remove_item(&mut self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.remove_item(id, instrument), |r| *r, cx);
        }
    }

    fn move_item(&mut self, instrument: Instrument, up: bool, cx: &mut Context<'_, Self>) {
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.move_item(id, instrument, up), |r| *r, cx);
        }
    }

    /// Shows `instrument` on this widget's colour.
    fn follow(&self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        let link = self.link;
        self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// The open list's symbols: its own, or its scan's matches now.
    fn symbols(&mut self, list: &Watchlist, cx: &App) -> Vec<Instrument> {
        match list.scan {
            None => list.items.clone(),
            Some(scan) => {
                let Some(scan) = self.h.watch.read(cx).lists.scan(scan).cloned() else {
                    return Vec::new();
                };
                let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
                    return Vec::new();
                };
                self.scans
                    .matches(&scan, feed)
                    .iter()
                    .map(|m| m.instrument)
                    .collect()
            }
        }
    }

    /// The tab bar: a tab per list and the watchlist menu.
    fn tabs(
        &self,
        lists: &Watchlists,
        open: Option<u32>,
        cx: &mut Context<'_, Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let can_add = lists.lists.len() < watchlist::MAX_LISTS;
        let can_remove = lists.lists.len() > 1;
        let scans: Vec<(u32, String)> = lists
            .scans
            .iter()
            .filter(|s| s.usable())
            .map(|s| (s.id, s.name.clone()))
            .collect();
        let this = cx.entity().downgrade();
        let menu = Button::new("watchlist-menu")
            .xsmall()
            .ghost()
            .icon(IconName::Plus)
            .tooltip(desk::WATCHLIST_MENU)
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let act = |f: fn(
                    &mut WatchlistsPanel,
                    &mut Window,
                    &mut Context<'_, WatchlistsPanel>,
                )| {
                    let this = this.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |p, cx| f(p, window, cx));
                    }
                };
                let menu = menu
                    .item(
                        PopupMenuItem::new(desk::ADD_WATCHLIST)
                            .disabled(!can_add)
                            .on_click(act(|p, window, cx| p.add_list(None, window, cx))),
                    )
                    .separator()
                    .label(desk::ADD_SCAN_VIEW);
                let menu = scans.iter().fold(menu, |menu, (id, name)| {
                    let (this, id) = (this.clone(), *id);
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .disabled(!can_add)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |p, cx| p.add_list(Some(id), window, cx));
                            }),
                    )
                });
                menu.separator()
                    .item(
                        PopupMenuItem::new(desk::RENAME_WATCHLIST)
                            .on_click(act(WatchlistsPanel::start_rename)),
                    )
                    .item(
                        PopupMenuItem::new(desk::REMOVE_WATCHLIST)
                            .disabled(!can_remove)
                            .on_click(act(|p, _, cx| p.remove_list(cx))),
                    )
            });
        let renaming = self.renaming.as_ref().map(|(input, _)| input.clone());
        h_flex()
            .id("watchlist-tabs")
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(theme.border)
            .children(lists.lists.iter().enumerate().map(|(i, list)| {
                let chosen = Some(list.id) == open;
                let id = list.id;
                if chosen && let Some(input) = &renaming {
                    return div()
                        .w(px(160.))
                        .child(Input::new(input).xsmall())
                        .into_any_element();
                }
                let label = if list.scan.is_some() {
                    format!("{} · {}", list.name, desk::SCAN)
                } else {
                    list.name.clone()
                };
                Button::new(("watchlist-tab", i))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open(id, cx)))
                    .into_any_element()
            }))
            .child(menu)
    }

    /// The Add symbol button and its menu: the future, the stocks and
    /// options around the money, those on the list already greyed.
    fn add_symbol(&self, list: &Watchlist, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let atm = self.h.market.read(cx).atm_strike().map_or(0.0, f64::from);
        let listed = list.items.clone();
        let full = list.items.len() >= watchlist::MAX_ITEMS;
        let this = cx.entity().downgrade();
        Button::new("add-symbol")
            .xsmall()
            .outline()
            .icon(IconName::Plus)
            .label(desk::ADD_SYMBOL)
            .tooltip(if full {
                desk::WATCHLIST_FULL
            } else {
                desk::ADD_SYMBOL
            })
            .disabled(full)
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let item = |menu: PopupMenu, instrument: Instrument, label: String| {
                    let this = this.clone();
                    menu.item(
                        PopupMenuItem::new(label)
                            .disabled(listed.contains(&instrument))
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |p, cx| p.add_item(instrument, window, cx));
                            }),
                    )
                };
                let menu = item(
                    menu.label(desk::FUTURE),
                    Instrument::Future,
                    Instrument::Future.symbol(),
                );
                let menu = Instrument::stocks()
                    .into_iter()
                    .fold(menu.separator().label(desk::STOCKS), |menu, stock| {
                        item(menu, stock, stock.name())
                    });
                option_choices(atm)
                    .into_iter()
                    .fold(menu.separator().label(desk::OPTIONS), |menu, option| {
                        item(menu, option, option.symbol())
                    })
                    .max_h(px(420.))
                    .scrollable(true)
            })
    }
}

impl EventEmitter<PanelEvent> for WatchlistsPanel {}
impl Focusable for WatchlistsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for WatchlistsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = match self.open_id(cx) {
            Some(id) => serde_json::json!({ "list": id }),
            None => Value::Null,
        };
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for WatchlistsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_WATCHLISTS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_WATCHLISTS.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

/// A cell `width` pixels wide, right-aligned in the numbers face.
fn num(text: String, width: f32, numbers: &SharedString) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .text_right()
        .font_family(numbers.clone())
        .child(text)
}

impl Render for WatchlistsPanel {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.h.market.read(cx).has_prices() {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let numbers = numbers_family(cx);
        let lists = self.h.watch.read(cx).lists.clone();
        let open = lists.list_or_first(self.list).cloned();
        let tabs = self.tabs(&lists, open.as_ref().map(|l| l.id), cx);
        let Some(list) = open else {
            return v_flex().size_full().child(tabs).into_any_element();
        };
        let symbols = self.symbols(&list, cx);
        let linked = self
            .h
            .links
            .read(cx)
            .links
            .follow(self.link, Instrument::Future);
        let is_scan = list.scan.is_some();
        let scan = list.scan.and_then(|id| lists.scan(id).cloned());
        let bar = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .when(!is_scan, |d| d.child(self.add_symbol(&list, cx)))
            .when_some(scan, |d, scan| {
                d.child(div().text_color(theme.muted_foreground).child(format!(
                    "{}: {}",
                    desk::SCAN,
                    watchlist::scan_text(&scan)
                )))
            })
            .child(div().flex_1());
        let body = if symbols.is_empty() {
            let (title, detail) = if is_scan {
                (desk::NO_MATCHES, desk::SCAN_DETAIL)
            } else {
                (desk::EMPTY_WATCHLIST, desk::WATCHLIST_DETAIL)
            };
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .p_4()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
                .into_any_element()
        } else {
            let market = self.h.market.read(cx);
            let quotes: Vec<(Instrument, Option<quotes::Quote>)> =
                symbols.iter().map(|&i| (i, market.quote(i))).collect();
            let header = h_flex()
                .px_2()
                .py_1()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w(px(110.)).child(desk::NAME))
                .child(
                    div()
                        .w(px(80.))
                        .flex_none()
                        .text_right()
                        .child(glossary::LTP),
                )
                .child(
                    div()
                        .w(px(72.))
                        .flex_none()
                        .text_right()
                        .child(desk::CHANGE),
                )
                .child(
                    div()
                        .w(px(64.))
                        .flex_none()
                        .text_right()
                        .child(desk::CHANGE_PCT),
                )
                .when(!is_scan, |d| d.child(div().w(px(72.)).flex_none()));
            let last = quotes.len().saturating_sub(1);
            let rows = quotes
                .into_iter()
                .enumerate()
                .map(|(i, (instrument, quote))| {
                    let ink = quote
                        .and_then(|q| q.up())
                        .map(|u| if u { colours.up } else { colours.down });
                    let text = |f: fn(&quotes::Quote) -> String| {
                        quote.as_ref().map_or_else(|| desk::NO_VALUE.to_owned(), f)
                    };
                    let chosen = instrument == linked && self.link != LinkColour::Unlinked;
                    h_flex()
                        .id(("watch-row", i))
                        .px_2()
                        .py_0p5()
                        .gap_2()
                        .text_sm()
                        .items_center()
                        .cursor_pointer()
                        .when(chosen, |d| d.bg(theme.accent))
                        .hover(|d| d.bg(theme.list_hover))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.follow(instrument, cx);
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(110.))
                                .overflow_hidden()
                                .child(instrument.short())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(instrument.name()),
                                ),
                        )
                        .child(
                            num(text(quotes::Quote::last_text), 80., &numbers)
                                .when(quote.is_none(), |d| d.text_color(theme.muted_foreground)),
                        )
                        .child(
                            num(text(quotes::Quote::change_text), 72., &numbers)
                                .when_some(ink, |d, ink| d.text_color(ink)),
                        )
                        .child(
                            num(text(quotes::Quote::change_pct_text), 64., &numbers)
                                .when_some(ink, |d, ink| d.text_color(ink)),
                        )
                        .when(!is_scan, |d| {
                            d.child(
                                h_flex()
                                    .w(px(72.))
                                    .flex_none()
                                    .justify_end()
                                    .child(
                                        Button::new(("watch-up", i))
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::ChevronUp)
                                            .tooltip(desk::MOVE_UP)
                                            .disabled(i == 0)
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.move_item(instrument, true, cx);
                                                },
                                            )),
                                    )
                                    .child(
                                        Button::new(("watch-down", i))
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::ChevronDown)
                                            .tooltip(desk::MOVE_DOWN)
                                            .disabled(i == last)
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.move_item(instrument, false, cx);
                                                },
                                            )),
                                    )
                                    .child(
                                        Button::new(("watch-remove", i))
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::Close)
                                            .tooltip(desk::REMOVE_SYMBOL)
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.remove_item(instrument, cx);
                                                },
                                            )),
                                    ),
                            )
                        })
                });
            div()
                .id("watch-table")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .child(v_flex().min_w(px(460.)).child(header).children(rows))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(tabs)
            .child(bar)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_open_list_saves_and_old_state_loads() {
        assert_eq!(saved_list(None), None);
        assert_eq!(saved_list(Some(&json!({ "link": "blue" }))), None);
        assert_eq!(
            saved_list(Some(&json!({ "list": 3, "link": "blue" }))),
            Some(3)
        );
        assert_eq!(saved_list(Some(&json!({ "list": "3" }))), None);
        assert_eq!(saved_list(Some(&json!({ "list": -1 }))), None);
    }

    #[::core::prelude::v1::test]
    fn the_add_menu_offers_options_around_the_money() {
        let choices = option_choices(24_012.4);
        assert_eq!(choices.len(), 10);
        assert_eq!(choices[0], Instrument::option(OptionKind::Call, 23_900));
        assert_eq!(choices[1], Instrument::option(OptionKind::Put, 23_900));
        assert_eq!(choices[9], Instrument::option(OptionKind::Put, 24_100));
        assert!(choices.iter().all(|c| c.known()));
        // Far down, no strike at or below zero is offered.
        assert!(option_choices(40.0).iter().all(|c| c.known()));
    }
}
