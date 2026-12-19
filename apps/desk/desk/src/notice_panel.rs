//! The notice history: the drawer the bell in the top bar opens.
//!
//! It lists the newest notices first, each with its category, the time in
//! IST, the mode it came in (Practice, or none), its text and the widget it is
//! about. Chips pick a category: Orders, Safety, System or AI. A notice can
//! be marked read, dismissed (deleted) or opened, which shows its widget,
//! adding it to the layout when it is not there. Mark all read and Clear
//! act on the category shown. The search box finds notices by their title,
//! text or account through the store's search, newest first.
//!
//! With the focus in the drawer, Up and Down (Home and End) choose a
//! notice, Enter opens it, R marks it read, Delete dismisses it and Esc
//! closes the drawer (or leaves the search box). Every row has a label a screen reader reads whole,
//! and the unread count is announced as it changes.

use flinttrade_store::notices::{Category, Notice};
use flinttrade_view::words::desk;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    live_region::LiveRegion,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    notices::{self, Move, NoticeLog, Row},
    top_bar::now,
    widgets::WidgetKind,
};

/// The drawer's width.
const WIDTH: f32 = 440.;

/// Asks the window to show a widget a notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenWidget(pub WidgetKind);

/// The notice history drawer.
pub struct NoticePanel {
    log: Entity<NoticeLog>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The search box, made on first draw.
    search: Option<(Entity<InputState>, Subscription)>,
    /// What is typed in the search box.
    query: String,
    /// What is listed and how many there are in all, worked out again when
    /// the history, the category or the search changes.
    listed: (Vec<Notice>, usize),
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenWidget> for NoticePanel {}

impl Focusable for NoticePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NoticePanel {
    /// A drawer over `log`.
    pub fn new(log: Entity<NoticeLog>, cx: &mut Context<'_, Self>) -> Self {
        let on_log = cx.observe(&log, |this, _, cx| this.refresh(cx));
        let mut this = Self {
            log,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            search: None,
            query: String::new(),
            listed: (Vec::new(), 0),
            _subs: vec![on_log],
        };
        this.refresh(cx);
        this
    }

    /// Works out the list again.
    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let log = self.log.read(cx);
        self.listed = notices::listed(&log.history, log.board.filter, &self.query);
        cx.notify();
    }

    /// The search box, made on first use.
    fn search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.search {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(desk::SEARCH_NOTICES));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, input, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    this.query = input.read(cx).value().to_string();
                    this.log.update(cx, |l, _| l.board.selected = None);
                    this.refresh(cx);
                }
            },
        );
        self.search = Some((input.clone(), sub));
        input
    }

    /// The ids listed now, top to bottom.
    fn ids(&self) -> Vec<i64> {
        self.listed.0.iter().map(|n| n.id).collect()
    }

    fn select(&mut self, step: Move, cx: &mut Context<'_, Self>) {
        let ids = self.ids();
        let chosen = notices::step(self.log.read(cx).board.selected, &ids, step);
        if let Some(index) = chosen.and_then(|id| ids.iter().position(|&i| i == id)) {
            self.scroll.scroll_to_item(index);
        }
        self.log.update(cx, |l, cx| {
            l.board.selected = chosen;
            cx.notify();
        });
    }

    fn choose(&mut self, id: i64, cx: &mut Context<'_, Self>) {
        self.log.update(cx, |l, cx| {
            l.board.selected = Some(id);
            cx.notify();
        });
    }

    fn set_filter(&mut self, filter: Option<Category>, cx: &mut Context<'_, Self>) {
        self.log.update(cx, |l, cx| {
            l.board.filter = filter;
            l.board.selected = None;
            cx.notify();
        });
        self.scroll.scroll_to_item(0);
    }

    fn mark_read(&mut self, id: i64, cx: &mut Context<'_, Self>) {
        self.log.update(cx, |l, cx| {
            if l.history.mark_read(id) {
                cx.notify();
            }
        });
    }

    /// Deletes a notice; the choice moves to the one below it, or above
    /// when it was the last.
    fn dismiss(&mut self, id: i64, cx: &mut Context<'_, Self>) {
        let ids = self.ids();
        let at = ids.iter().position(|&i| i == id);
        let next = at
            .and_then(|i| {
                ids.get(i + 1)
                    .or_else(|| i.checked_sub(1).and_then(|j| ids.get(j)))
            })
            .copied();
        self.log.update(cx, |l, cx| {
            l.history.dismiss(id);
            if l.board.selected == Some(id) {
                l.board.selected = next;
            }
            cx.notify();
        });
    }

    /// Opens the widget a notice is about and marks it read.
    fn open(&mut self, id: i64, cx: &mut Context<'_, Self>) {
        let link = self
            .log
            .read(cx)
            .history
            .get(id)
            .and_then(|n| n.link.as_deref())
            .and_then(notices::parse_link);
        self.mark_read(id, cx);
        if let Some(kind) = link {
            cx.emit(OpenWidget(kind));
        }
    }

    fn close(&mut self, cx: &mut Context<'_, Self>) {
        self.log.update(cx, |l, cx| {
            l.board.open = false;
            cx.notify();
        });
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let ks = &event.keystroke;
        if ks.modifiers.control || ks.modifiers.platform || ks.modifiers.alt {
            return;
        }
        // While typing a search, letters and Delete belong to the box: Up
        // and Down still move, and Esc leaves the box.
        let typing = self
            .search
            .as_ref()
            .is_some_and(|(input, _)| input.read(cx).focus_handle(cx).is_focused(window));
        if typing {
            match ks.key.as_str() {
                "up" => self.select(Move::Up, cx),
                "down" => self.select(Move::Down, cx),
                "escape" => self.focus.focus(window, cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        let selected = self.log.read(cx).board.selected;
        match ks.key.as_str() {
            "up" => self.select(Move::Up, cx),
            "down" => self.select(Move::Down, cx),
            "home" => self.select(Move::First, cx),
            "end" => self.select(Move::Last, cx),
            "enter" => {
                if let Some(id) = selected {
                    self.open(id, cx);
                }
            }
            "r" => {
                if let Some(id) = selected {
                    self.mark_read(id, cx);
                }
            }
            "delete" | "backspace" => {
                if let Some(id) = selected {
                    self.dismiss(id, cx);
                }
            }
            "escape" => self.close(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn row(&self, row: Row, selected: bool, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme();
        let stripe = match row.category {
            Category::Orders => theme.primary,
            Category::Safety => theme.danger,
            Category::System => theme.muted_foreground,
            Category::Ai => theme.info,
        };
        let id = row.id;
        let title_colour = if row.read {
            theme.muted_foreground
        } else {
            theme.foreground
        };
        div()
            .id(("notice", u64::try_from(id).unwrap_or(0)))
            .role(Role::ListItem)
            .aria_label(row.label.clone())
            .aria_selected(selected)
            .flex()
            .gap_2()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .when(selected, |this| this.bg(theme.accent))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(id, cx)))
            .child(div().w(px(3.)).flex_none().rounded_sm().bg(stripe))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(row.category_name)
                            .child(row.when.clone())
                            .child(row.account.clone())
                            .when(!row.read, |this| {
                                this.child(
                                    div()
                                        .text_color(theme.primary)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(desk::NOTICE_UNREAD),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(if row.read {
                                FontWeight::NORMAL
                            } else {
                                FontWeight::SEMIBOLD
                            })
                            .text_color(title_colour)
                            .child(row.title.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.foreground)
                            .child(row.body.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .pt_0p5()
                            .when_some(row.link, |this, (_, name)| {
                                this.child(
                                    Button::new(("notice-open", u64::try_from(id).unwrap_or(0)))
                                        .label(format!("{} {name}", desk::OPEN))
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open(id, cx);
                                        })),
                                )
                            })
                            .when(!row.read, |this| {
                                this.child(
                                    Button::new(("notice-read", u64::try_from(id).unwrap_or(0)))
                                        .label(desk::MARK_READ)
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mark_read(id, cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new(("notice-dismiss", u64::try_from(id).unwrap_or(0)))
                                    .label(desk::DISMISS)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.dismiss(id, cx);
                                    })),
                            ),
                    ),
            )
    }
}

impl Render for NoticePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let search = self.search(window, cx);
        let log = self.log.read(cx);
        let board = log.board;
        let saved = log.history.saved();
        let unread = log.history.unread(None);
        let rows = notices::rows(&self.listed.0, now());
        let more = notices::more_text(rows.len(), self.listed.1);
        let theme = cx.theme().clone();

        let mut chips = h_flex().gap_1().flex_wrap();
        let filters = std::iter::once((None, desk::ALL_NOTICES)).chain(
            Category::ALL
                .iter()
                .map(|&c| (Some(c), notices::category_name(c))),
        );
        for (i, (filter, name)) in filters.enumerate() {
            chips = chips.child(
                Button::new(("notice-filter", i))
                    .label(name)
                    .xsmall()
                    .ghost()
                    .selected(board.filter == filter)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx))),
            );
        }

        let unread_text = if unread == 0 {
            String::new()
        } else {
            format!(
                "{} {}",
                flinttrade_view::en_in::quantity(i64::try_from(unread).unwrap_or(i64::MAX)),
                desk::UNREAD
            )
        };

        let list = if rows.is_empty() {
            v_flex()
                .id("notice-list")
                .p_4()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(desk::NO_NOTICES),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child(desk::NO_NOTICES_DETAIL),
                )
        } else {
            let mut list = v_flex()
                .id("notice-list")
                .role(Role::List)
                .aria_label(desk::NOTICES)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll);
            for row in rows {
                let selected = board.selected == Some(row.id);
                list = list.child(self.row(row, selected, cx));
            }
            list
        };

        v_flex()
            .id("notice-panel")
            .key_context("Notices")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .role(Role::Dialog)
            .aria_label(desk::NOTICES)
            .aria_description(desk::NOTICES_DETAIL)
            .absolute()
            .top(px(36.))
            .right(px(8.))
            .bottom(px(8.))
            .w(px(WIDTH))
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .text_color(theme.foreground)
            // The drawer takes the clicks and scrolls over it.
            .occlude()
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(desk::NOTICES),
                    )
                    .child(
                        LiveRegion::new("notice-unread", unread_text)
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("notice-read-all")
                            .label(desk::MARK_ALL_READ)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let filter = this.log.read(cx).board.filter;
                                this.log.update(cx, |l, cx| {
                                    l.history.mark_all_read(filter);
                                    cx.notify();
                                });
                            })),
                    )
                    .child(
                        Button::new("notice-clear")
                            .label(desk::CLEAR_NOTICES)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let filter = this.log.read(cx).board.filter;
                                this.log.update(cx, |l, cx| {
                                    l.history.clear(filter);
                                    l.board.selected = None;
                                    cx.notify();
                                });
                            })),
                    )
                    .child(
                        Button::new("notice-close")
                            .label(desk::CLOSE)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
            .child(
                v_flex()
                    .px_3()
                    .py_1p5()
                    .gap_1p5()
                    .child(chips)
                    .child(Input::new(&search).small().cleanable(true)),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().child(list))
            .child(
                v_flex()
                    .px_3()
                    .py_1p5()
                    .gap_0p5()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .when_some(more, |this, more| this.child(more))
                    .when(!saved, |this| {
                        this.child(
                            div()
                                .text_color(theme.warning)
                                .child(desk::NOTICES_NOT_SAVED),
                        )
                    })
                    .child(desk::NOTICES_DETAIL),
            )
    }
}
