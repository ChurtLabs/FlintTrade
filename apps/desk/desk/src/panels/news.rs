//! The News widget: stories about the shares held and watched, or about the
//! share on its link colour. They come from Upstox through the engine
//! ([`flinttrade_view::market::News`]), so an account there has to be signed
//! in, and a press opens the article in the browser.
//!
//! A story's words are a stranger's: they are shown as they are, and nothing
//! here acts on them. Its screen is NSH's ([`crate::screen_host`]): a page of
//! blocks.

use std::{collections::BTreeSet, time::Duration};

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::engine::client::PortfolioSnapshot;
use flinttrade_screens::tracking::{
    Action, Screen,
    page::{Look, Page, StoryEntry},
};
use flinttrade_view::engine::route::NEWS_SHARES;
use flinttrade_view::market::{News, Story};
use flinttrade_view::words::news as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WidgetHandles;
use super::asking::{self, Asking, Asks, keep};
use super::company::share_of;
use super::payoff::Following;
use crate::{
    covered_call::owned,
    engine::{
        Reader,
        client::{CompanyRead, LinkError},
        now_ist,
    },
    instrument::Instrument,
    page::{Builder, button, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::{Listed, Share},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "News";

/// The most asks for one look at the news: the engine takes
/// [`NEWS_SHARES`] shares in each.
const ASKS: usize = 4;
/// The most stories shown.
const STORIES: usize = 100;

mod press {
    pub const MINE: &str = "mine";
    pub const THIS: &str = "this";
    pub const AGAIN: &str = "again";
    pub const STORY: &str = "story-";
}

/// Whose news is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Whose {
    /// Shares held and watched.
    #[default]
    Mine,
    /// The share on the link colour.
    This,
}

/// One read.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ask {
    /// The shares held.
    Held,
    /// News of these, by their codes.
    News(Vec<String>),
}

/// What came of it.
pub enum Answer {
    /// Of [`Ask::Held`].
    Held(Box<PortfolioSnapshot>),
    /// Of [`Ask::News`].
    News(CompanyRead<News>),
}

/// The news panel.
pub struct NewsPanel {
    h: WidgetHandles,
    link: LinkColour,
    whose: Whose,
    /// The shares held; `None` until they are read or can't be.
    held: Option<BTreeSet<String>>,
    /// The shares `news` is of.
    of: Vec<String>,
    news: Option<CompanyRead<News>>,
    asking: Asking<Ask>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// What a widget saved of `key`.
fn saved_as<T: for<'a> Deserialize<'a>>(saved: Option<&Value>, key: &str) -> Option<T> {
    serde_json::from_value(saved?.get(key)?.clone()).ok()
}

impl NewsPanel {
    /// A news widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        Following::until_closed(h, cx);
        let asked_again = |this: &mut Self, cx: &mut Context<'_, Self>| {
            asking::ask(this, cx);
            cx.notify();
        };
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            whose: saved_as(saved, "whose").unwrap_or_default(),
            held: None,
            of: Vec::new(),
            news: None,
            asking: Asking::new(&engine, cx),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.links, move |this, _, cx| asked_again(this, cx)),
                cx.observe(&h.watch, move |this, _, cx| asked_again(this, cx)),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            ],
        };
        asking::follow(&mut panel, cx);
        panel
    }

    fn show(&mut self, whose: Whose, cx: &mut Context<'_, Self>) {
        self.whose = whose;
        self.h.save.update(cx, |_, cx| cx.notify());
        asking::ask(self, cx);
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            asking::ask(self, cx);
            cx.notify();
        }
    }

    /// The NSE share on the widget's colour.
    fn linked(&self, cx: &App) -> Option<Share> {
        if self.link == LinkColour::Unlinked {
            return None;
        }
        let links = &self.h.links.read(cx).links;
        share_of(links.follow(self.link, Instrument::NIFTY_FUT))
            .filter(|share| share.exchange == Listed::Nse)
    }

    /// The codes to read news of: those held come first, as only so many are
    /// read.
    fn shares(&self, cx: &App) -> Vec<String> {
        if self.whose == Whose::This {
            let code = self
                .linked(cx)
                .map(|share| share.symbol.as_str().to_owned());
            return code.into_iter().collect();
        }
        let lists = &self.h.watch.read(cx).lists.lists;
        let watched = lists.iter().flat_map(|list| &list.items);
        let watched = watched.filter_map(|item| match item {
            Instrument::Share(share) if share.exchange == Listed::Nse => {
                Some(share.symbol.as_str().to_owned())
            }
            _ => None,
        });
        mine(self.held.as_ref(), watched)
    }
}

/// The shares held and then those watched, each once.
fn mine(held: Option<&BTreeSet<String>>, watched: impl Iterator<Item = String>) -> Vec<String> {
    let mut all: Vec<String> = held.into_iter().flatten().cloned().collect();
    for code in watched {
        if !all.contains(&code) {
            all.push(code);
        }
    }
    all
}

/// Two reads as one: a story on shares of both is given once.
fn together(mut all: News, more: News) -> News {
    for story in more.stories {
        let same = |of: &&mut Story| of.at == story.at && of.title == story.title;
        if let Some(held) = all.stories.iter_mut().find(same) {
            held.symbols.extend(story.symbols);
        } else {
            all.stories.push(story);
        }
    }
    all.from = more.from;
    all.stories.sort_by_key(|story| std::cmp::Reverse(story.at));
    all
}

impl Asks for NewsPanel {
    type Ask = Ask;
    type Answer = Answer;

    fn asking(&mut self) -> &mut Asking<Ask> {
        &mut self.asking
    }

    fn needs(&self, cx: &App) -> Vec<Ask> {
        let mut needs = Vec::new();
        if self.whose == Whose::Mine {
            needs.push(Ask::Held);
            // Asking before they are known would ask twice.
            if self.held.is_none() {
                return needs;
            }
        }
        let mut shares = self.shares(cx);
        shares.truncate(ASKS * NEWS_SHARES);
        if !shares.is_empty() {
            needs.push(Ask::News(shares));
        }
        needs
    }

    fn lasts(ask: &Ask) -> Duration {
        match ask {
            Ask::Held => Duration::from_mins(30),
            Ask::News(_) => Duration::from_mins(5),
        }
    }

    fn read(reader: &Reader, ask: Ask) -> Result<Answer, LinkError> {
        let (client, session) = (&reader.client, &reader.session);
        Ok(match ask {
            Ask::Held => Answer::Held(Box::new(client.portfolio(session, None, now_ist())?)),
            Ask::News(shares) => {
                let mut all = News::default();
                for some in shares.chunks(NEWS_SHARES) {
                    match client.price_news(session, some)? {
                        CompanyRead::Read(news) => all = together(all, news),
                        // A part of the news would look like all of it.
                        other => return Ok(Answer::News(other)),
                    }
                }
                Answer::News(CompanyRead::Read(all))
            }
        })
    }

    fn take(&mut self, ask: &Ask, answer: Option<Answer>) -> bool {
        match (ask, answer) {
            (_, Some(Answer::Held(read))) => {
                let list = read.held.as_ref().and_then(|held| held.holdings.read());
                let held = list.map(|list| {
                    let all = owned(list).into_iter();
                    all.map(|one| one.on.as_str().to_owned()).collect()
                });
                let came = held.is_some();
                // Without an account, those watched still have news.
                if came || self.held.is_none() {
                    self.held = Some(held.unwrap_or_default());
                }
                came
            }
            (Ask::Held, _) => {
                self.held.get_or_insert_default();
                false
            }
            (Ask::News(shares), answer) => {
                if *shares != self.of {
                    self.of.clone_from(shares);
                    self.news = None;
                }
                let read = match answer {
                    Some(Answer::News(read)) => Some(read),
                    _ => None,
                };
                keep(&mut self.news, read)
            }
        }
    }

    fn forget(&mut self) {
        self.held = None;
        self.of.clear();
        self.news = None;
    }
}

/// The widget's page on `today`; `signed_in` is to the engine, `all` counts
/// the shares chosen, and `news` is `None` while it is read.
#[must_use]
pub fn page(
    signed_in: bool,
    whose: Whose,
    all: usize,
    news: Option<&CompanyRead<News>>,
    now: IstDateTime,
) -> Page {
    let mut b = Builder::widget();
    if !signed_in {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    }
    b.place(format!("{whose:?}"));
    b.controls(
        "whose",
        vec![
            tab(press::MINE, w::MINE, whose == Whose::Mine),
            tab(press::THIS, w::THIS, whose == Whose::This),
        ],
    );
    let (heading, detail) = match news {
        _ if all == 0 && whose == Whose::This => (w::NO_SHARE, w::NO_SHARE_DETAIL),
        _ if all == 0 => (w::NO_SHARES, w::NO_SHARES_DETAIL),
        None => (w::READING, ""),
        Some(CompanyRead::Read(news)) if news.stories.is_empty() => (w::NONE, w::NONE_DETAIL),
        Some(CompanyRead::Read(news)) => {
            let shown = news.stories.iter().take(STORIES).enumerate();
            b.story(
                "stories",
                shown.map(|(at, of)| entry(at, of, now)).collect(),
            );
            if all > ASKS * NEWS_SHARES {
                b.quiet("some", w::some_of(ASKS * NEWS_SHARES, all));
            }
            b.quiet("from", w::from(&news.from));
            return b.finish();
        }
        Some(CompanyRead::SignIn) => (w::SIGN_IN, w::SIGN_IN_DETAIL),
        Some(CompanyRead::Later) => (w::LATER, w::LATER_DETAIL),
        Some(CompanyRead::None | CompanyRead::Never) => (w::NEVER, w::NEVER_DETAIL),
    };
    b.empty("why", heading, detail);
    if all > 0 && matches!(news, Some(CompanyRead::SignIn | CompanyRead::Later)) {
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
    b.finish()
}

fn entry(at: usize, story: &Story, now: IstDateTime) -> StoryEntry {
    let time = en_in::time_hm(story.at.time());
    StoryEntry {
        time: if story.at.date() == now.date() {
            time
        } else {
            format!("{}, {time}", en_in::day_month(story.at.date()))
        },
        what: story.title.clone(),
        why: story.text.clone(),
        note: Some(story.symbols.join(", ")).filter(|note| !note.is_empty()),
        press: story.page().map(|_| format!("{}{at}", press::STORY)),
        ..StoryEntry::default()
    }
}

impl ScreenPanel for NewsPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(self.asking.on_show())
    }

    fn screen(&self, cx: &App) -> Screen {
        let shares = self.shares(cx);
        let read = shares.len().min(ASKS * NEWS_SHARES);
        // What was read for other shares is not theirs.
        let news = self.news.as_ref().filter(|_| shares[..read] == self.of);
        let waits = self.whose == Whose::Mine && self.held.is_none();
        Screen::Page(Box::new(page(
            self.asking.signed_in(cx),
            self.whose,
            if waits { 1 } else { shares.len() },
            news,
            now_ist(),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = action else {
            return;
        };
        match id.as_str() {
            press::MINE => self.show(Whose::Mine, cx),
            press::THIS => self.show(Whose::This, cx),
            press::AGAIN => asking::again(self, cx),
            _ => {
                let at = id.strip_prefix(press::STORY).and_then(|at| at.parse().ok());
                if let (Some(at), Some(CompanyRead::Read(news))) = (at, &self.news)
                    && let Some(page) = news.stories.get::<usize>(at).and_then(Story::page)
                {
                    cx.open_url(page);
                }
            }
        }
    }
}

impl EventEmitter<PanelEvent> for NewsPanel {}
impl Focusable for NewsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for NewsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = super::with_link(serde_json::json!({ "whose": self.whose }), self.link);
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for NewsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_NEWS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_NEWS.into())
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

impl Render for NewsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.asking.on_show().drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_NEWS,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_screens::tracking::page::Part as Block;
    use serde_json::json;
    use time::macros::{date, time};

    use super::*;

    fn at(day: u8) -> IstDateTime {
        IstDateTime::new(
            date!(2026 - 12 - 01).replace_day(day).expect("day"),
            time!(9:30),
        )
    }

    /// Placeholder text: no headline is written to read like news.
    fn story(title: &str, day: u8, symbol: &str) -> Story {
        Story {
            at: at(day),
            title: title.into(),
            text: String::new(),
            link: Some("https://example.com/a".into()),
            symbols: vec![symbol.into()],
        }
    }

    fn news(stories: Vec<Story>) -> News {
        News {
            from: "Upstox".into(),
            stories,
        }
    }

    #[::core::prelude::v1::test]
    fn an_older_layout_still_opens() {
        let old = json!({ "link": "blue", "filters": { "topic": "stocks" } });
        assert_eq!(saved_as::<Whose>(Some(&old), "whose"), None);
        let saved = json!({ "whose": "this" });
        assert_eq!(saved_as(Some(&saved), "whose"), Some(Whose::This));
    }

    #[::core::prelude::v1::test]
    fn shares_held_come_first_and_each_is_asked_for_once() {
        let held = BTreeSet::from(["INFY".to_owned()]);
        let watched = ["ABB", "INFY", "ABB"].map(str::to_owned);
        assert_eq!(mine(Some(&held), watched.into_iter()), ["INFY", "ABB"]);
    }

    #[::core::prelude::v1::test]
    fn a_story_of_two_asks_shows_once_and_the_newest_is_first() {
        let all = together(
            news(vec![story("Placeholder 1", 29, "ITC")]),
            news(vec![
                story("Placeholder 2", 30, "TCS"),
                story("Placeholder 1", 29, "TCS"),
            ]),
        );
        let titles: Vec<&str> = all.stories.iter().map(|of| of.title.as_str()).collect();
        assert_eq!(titles, ["Placeholder 2", "Placeholder 1"]);
        assert_eq!(all.stories[1].symbols, ["ITC", "TCS"]);
    }

    #[::core::prelude::v1::test]
    fn a_story_without_a_secure_address_does_not_open() {
        let mut unsafe_one = story("Placeholder 2", 29, "TCS");
        unsafe_one.link = Some("file:///etc/passwd".into());
        let read = CompanyRead::Read(news(vec![story("Placeholder 1", 30, "ITC"), unsafe_one]));
        let page = page(true, Whose::Mine, 2, Some(&read), at(30));
        let entries = page
            .blocks
            .iter()
            .find_map(|block| match &block.part {
                Block::Story { entries } => Some(entries.clone()),
                _ => None,
            })
            .expect("stories");
        assert_eq!(entries[0].time, "09:30");
        assert_eq!(entries[1].time, "29 Dec, 09:30");
        assert_eq!(entries[0].press.as_deref(), Some("story-0"));
        assert_eq!(entries[1].press, None);
    }

    #[::core::prelude::v1::test]
    fn it_says_why_there_is_none() {
        let said = |signed_in, whose, all, news: Option<&CompanyRead<News>>| {
            let page = page(signed_in, whose, all, news, at(30));
            serde_json::to_string(&page).expect("json")
        };
        assert!(said(false, Whose::Mine, 0, None).contains(w::NEEDS_ENGINE));
        assert!(said(true, Whose::Mine, 0, None).contains(w::NO_SHARES));
        assert!(said(true, Whose::This, 0, None).contains(w::NO_SHARE));
        assert!(said(true, Whose::Mine, 1, None).contains(w::READING));
        let sign_in = said(true, Whose::Mine, 1, Some(&CompanyRead::SignIn));
        assert!(sign_in.contains(w::SIGN_IN) && sign_in.contains(press::AGAIN));
    }
}
