//! What this host keeps about the desk: the theme, the layouts, and which
//! widget each pane holds.
//!
//! No engine runs here, so nothing on screen can reach a broker. A widget that
//! shows the market says that there is no market data; the others say that
//! they are waiting for the engine. No price, account or order is made up.

use std::collections::BTreeMap;

use flinttrade_screens::{
    chrome::{Brokers, Card, Chrome, Menu, PANEL_MENU_NAME, Pick, Picked, Row, TEMPLATE_MENU},
    look,
    shell::{Action, LayoutChanged, PanelAction, ShellState, ShownLayout},
    tracking::{Art, Board, Screen, Tone, board::Body},
};
use flinttrade_view::{
    theme::{self, DayResult, Palette, ThemeId},
    words::{self as all_words, desk as words},
};
use nsh_base::dock::{DockAreaLayout, DockAreaState, DockLayout, PanelKeys};

use crate::widgets::{self, TEMPLATES, WIDGETS, Widget};

/// The most layouts kept at once, as on the desk.
const MOST_LAYOUTS: usize = 5;
/// The menu that holds the themes.
const VIEW_MENU: &str = "view";
/// The menu that holds the widgets.
const WIDGETS_MENU: &str = "widgets";
/// The row of a pane's menu that fills the window with it.
const ZOOM_ROW: &str = "zoom";
/// The row of a pane's menu that closes it.
const CLOSE_ROW: &str = "close";
/// What a widget says while it has no engine to ask.
const NO_ENGINE: &str = "Waiting for FlintTrade's engine. It isn't connected here.";

/// What has to be drawn again after the person did something.
#[derive(Debug)]
pub(crate) enum Change {
    /// Nothing.
    Nothing,
    /// Every colour, as another theme is on.
    Look,
    /// The whole layout, as another one is on show.
    Layout,
    /// One pane, with what to do to it first.
    Panel(Option<PanelAction>, String),
}

/// One layout: its name, where its panes are, and what they hold.
#[derive(Debug)]
struct Saved {
    name: String,
    state: Option<DockAreaState>,
    widgets: BTreeMap<String, &'static Widget>,
}

impl Saved {
    /// An empty layout, named by its place in the bar.
    fn numbered(number: usize) -> Self {
        Self {
            name: format!("Layout {number}"),
            state: None,
            widgets: BTreeMap::new(),
        }
    }
}

/// The desk as this host keeps it.
#[derive(Debug)]
pub struct Desk {
    theme: ThemeId,
    layouts: Vec<Saved>,
    active: usize,
    /// Goes up with every layout shown, so a late message about an earlier one
    /// is told apart.
    serial: u64,
    /// The number of the next pane. Panes are never numbered twice.
    next: u64,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            theme: ThemeId::default(),
            layouts: vec![Saved::numbered(1)],
            active: 0,
            serial: 1,
            next: 1,
        }
    }
}

impl Desk {
    /// Brings another layout to the front.
    pub(crate) fn switch(&mut self, index: usize) -> Change {
        if index == self.active || index >= self.layouts.len() {
            return Change::Nothing;
        }
        self.active = index;
        self.serial += 1;
        Change::Layout
    }

    /// Adds an empty layout and brings it to the front.
    pub(crate) fn add_layout(&mut self) -> Change {
        if self.layouts.len() >= MOST_LAYOUTS {
            return Change::Nothing;
        }
        self.layouts.push(Saved::numbered(self.layouts.len() + 1));
        self.active = self.layouts.len() - 1;
        self.serial += 1;
        Change::Layout
    }

    /// Keeps where the person dragged the panes, unless another layout is on
    /// show by now.
    pub(crate) fn keep(&mut self, changed: LayoutChanged) -> Change {
        if changed.serial == self.serial {
            let layout = self.front();
            if !layout.widgets.is_empty() {
                layout.state = Some(changed.state);
            }
        }
        Change::Nothing
    }

    /// Forgets a pane that was closed. The shell also says this of a pane that
    /// is only missing from the layout now on show, and that one is kept.
    pub(crate) fn remove(&mut self, key: &str) -> Change {
        let layout = self.front();
        if layout.widgets.remove(key).is_none() {
            return Change::Nothing;
        }
        if layout.widgets.is_empty() {
            layout.state = None;
        }
        Change::Panel(None, key.to_owned())
    }

    /// Does what a row of a menu, or a template's card, says.
    pub(crate) fn choose(&mut self, picked: &Picked) -> Change {
        match (picked.menu.as_str(), picked.panel.as_deref()) {
            (VIEW_MENU, _) => self.wear(&picked.row),
            (WIDGETS_MENU, _) => self.add_widget(&picked.row),
            (TEMPLATE_MENU, _) => self.open_template(&picked.row),
            (PANEL_MENU_NAME, Some(key)) => self.act_on(key, &picked.row),
            _ => Change::Nothing,
        }
    }

    /// Everything the shell draws around the panes.
    pub(crate) fn state(&self) -> ShellState {
        ShellState {
            band: None,
            frame_width: 0.0,
            top_bar_height: look::size::TOP_BAR,
            layouts: self.layouts.iter().map(|one| one.name.clone()).collect(),
            active: self.active,
            can_add: self.layouts.len() < MOST_LAYOUTS,
            add_label: words::ADD_LAYOUT.to_owned(),
            close_label: words::CLOSE.to_owned(),
            expand_label: words::FILL_WINDOW.to_owned(),
            empty: self.on_show().widgets.is_empty(),
            font: theme::type_faces::BARLOW.to_owned(),
            grounds: look::grounds(&self.palette()),
            drawn_here: true,
            chrome: self.chrome(),
        }
    }

    /// The panes of the layout on show.
    pub(crate) fn keys(&self) -> Vec<String> {
        self.on_show().widgets.keys().cloned().collect()
    }

    /// What one pane shows.
    pub(crate) fn screen(&self, key: &str) -> Screen {
        let (heading, detail) = match self.on_show().widgets.get(key) {
            Some(widget) => (widget.name, waiting_for(widget)),
            None => ("", NO_ENGINE),
        };
        Screen::Board(Board {
            heading: None,
            body: Body::Empty {
                heading: heading.to_owned(),
                detail: detail.to_owned(),
                art: Art::Box,
            },
            ..Board::default()
        })
    }

    /// Where the panes of the layout on show are. Nothing while it is empty.
    pub(crate) fn shown(&self) -> Option<ShownLayout> {
        Some(ShownLayout {
            serial: self.serial,
            state: self.on_show().state.clone()?,
        })
    }

    /// Whether the layout on show has this pane.
    pub(crate) fn holds(&self, key: &str) -> bool {
        self.on_show().widgets.contains_key(key)
    }

    /// The theme that is on.
    pub(crate) fn theme(&self) -> ThemeId {
        self.theme
    }

    /// The colours of the theme that is on. The day has no result here.
    pub(crate) fn palette(&self) -> Palette {
        theme::palette(self.theme, DayResult::None)
    }

    fn on_show(&self) -> &Saved {
        &self.layouts[self.active]
    }

    fn front(&mut self) -> &mut Saved {
        &mut self.layouts[self.active]
    }

    /// A key no pane has had before.
    fn new_key(&mut self) -> String {
        let key = format!("w{}", self.next);
        self.next += 1;
        key
    }

    /// Puts another theme on.
    fn wear(&mut self, code: &str) -> Change {
        match ThemeId::from_code(code) {
            Ok(theme) if theme != self.theme => {
                self.theme = theme;
                Change::Look
            }
            _ => Change::Nothing,
        }
    }

    /// Adds a widget. The first one of a layout fills it.
    fn add_widget(&mut self, code: &str) -> Change {
        let Some(widget) = widgets::find(code) else {
            return Change::Nothing;
        };
        let key = self.new_key();
        let layout = self.front();
        let first = layout.widgets.is_empty();
        layout.widgets.insert(key.clone(), widget);
        if first {
            let dock = DockLayout::tabs().panel(key);
            layout.state = Some(DockAreaLayout::new(dock).to_state(&PanelKeys));
            self.serial += 1;
            return Change::Layout;
        }
        let add = PanelAction {
            action: Action::Add,
            panel: key.clone(),
            beside: None,
        };
        Change::Panel(Some(add), key)
    }

    /// Fills the layout on show from a template.
    fn open_template(&mut self, code: &str) -> Change {
        let Some(template) = TEMPLATES.iter().find(|one| one.code == code) else {
            return Change::Nothing;
        };
        let mut held = BTreeMap::new();
        let dock = widgets::dock(&template.tree, true, &mut |widget| {
            let key = self.new_key();
            held.insert(key.clone(), widget);
            key
        });
        let layout = self.front();
        template.name.clone_into(&mut layout.name);
        layout.state = Some(DockAreaLayout::new(dock).to_state(&PanelKeys));
        layout.widgets = held;
        self.serial += 1;
        Change::Layout
    }

    /// Does what a row of a pane's own menu says.
    fn act_on(&self, key: &str, row: &str) -> Change {
        let action = match row {
            ZOOM_ROW => Action::Zoom,
            CLOSE_ROW => Action::Close,
            _ => return Change::Nothing,
        };
        if !self.holds(key) {
            return Change::Nothing;
        }
        let act = PanelAction {
            action,
            panel: key.to_owned(),
            beside: None,
        };
        Change::Panel(Some(act), key.to_owned())
    }

    /// The top bar, the menus and the words of an empty layout.
    fn chrome(&self) -> Chrome {
        let titles = self.layouts.iter().flat_map(|layout| &layout.widgets);
        Chrome {
            app: words::APP_NAME.to_owned(),
            mode: all_words::top_bar::NO_MODE.to_owned(),
            mode_tone: Tone::Muted,
            clock: String::new(),
            brokers: Brokers {
                label: "Brokers".to_owned(),
                none: "No broker accounts".to_owned(),
                rows: Vec::new(),
            },
            menus: vec![self.view_menu()],
            layout_menus: vec![widgets_menu()],
            panel_rows: vec![row(ZOOM_ROW, "Maximise"), row(CLOSE_ROW, words::CLOSE)],
            panel_label: "Pane menu".to_owned(),
            titles: titles
                .map(|(key, widget)| (key.clone(), widget.name.to_owned()))
                .collect(),
            quiet: words::NO_MARKET_DATA.to_owned(),
            pick: pick(),
        }
    }

    /// The themes, with the one that is on ticked.
    fn view_menu(&self) -> Menu {
        let rows = ThemeId::ALL.iter().map(|&theme| Row {
            chosen: theme == self.theme,
            ..row(theme.code(), all_words::theme(theme))
        });
        Menu {
            id: VIEW_MENU.to_owned(),
            label: words::VIEW_MENU.to_owned(),
            heading: Some(words::THEME.to_owned()),
            rows: rows.collect(),
        }
    }
}

/// Every widget, with a line where a new group starts.
fn widgets_menu() -> Menu {
    let mut group = WIDGETS[0].group;
    let rows = WIDGETS.iter().map(|widget| {
        let line = widget.group != group;
        group = widget.group;
        Row {
            line,
            ..row(widget.code, widget.name)
        }
    });
    Menu {
        id: WIDGETS_MENU.to_owned(),
        label: words::WIDGETS.to_owned(),
        heading: None,
        rows: rows.collect(),
    }
}

/// The cards of an empty layout, one for each ready-made layout.
fn pick() -> Pick {
    let cards = TEMPLATES.iter().map(|template| Card {
        id: template.code.to_owned(),
        name: template.name.to_owned(),
        detail: template.detail.to_owned(),
        tree: widgets::thumb(&template.tree),
    });
    Pick {
        heading: words::PICK_LAYOUT.to_owned(),
        note: words::PICK_LAYOUT_DETAIL.to_owned(),
        cards: cards.collect(),
    }
}

/// A plain row of a menu.
fn row(id: &str, label: &str) -> Row {
    Row {
        id: id.to_owned(),
        label: label.to_owned(),
        ..Row::default()
    }
}

/// Why a widget is still empty: no market data, or no engine.
fn waiting_for(widget: &Widget) -> &'static str {
    if widget.group == words::GROUP_TRADING || widget.group == words::GROUP_TRACKING {
        words::NO_MARKET_DATA
    } else {
        NO_ENGINE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(menu: &str, row: &str, panel: Option<&str>) -> Picked {
        Picked {
            menu: menu.to_owned(),
            row: row.to_owned(),
            panel: panel.map(str::to_owned),
        }
    }

    #[test]
    fn every_template_opens_with_all_its_panes() {
        for template in &TEMPLATES {
            let mut desk = Desk::default();
            let change = desk.choose(&picked(TEMPLATE_MENU, template.code, None));
            assert!(matches!(change, Change::Layout), "{}", template.code);
            assert!(!desk.state().empty, "{}", template.code);
            let shown = desk.shown().expect("a layout is on show");
            let mut keys = Vec::new();
            let mut left = vec![shown.state.center];
            while let Some(part) = left.pop() {
                if part.children.is_empty() {
                    keys.extend(part.panel_id().map(|id| id.to_string()));
                }
                left.extend(part.children);
            }
            keys.sort();
            let mut held = desk.keys();
            held.sort();
            assert_eq!(keys, held, "{}", template.code);
        }
    }

    #[test]
    fn layouts_stop_at_five_and_keep_their_own_panes() {
        let mut desk = Desk::default();
        desk.choose(&picked(TEMPLATE_MENU, "classic", None));
        let first = desk.keys();
        for _ in 0..MOST_LAYOUTS {
            desk.add_layout();
        }
        assert_eq!(desk.state().layouts.len(), MOST_LAYOUTS);
        assert!(!desk.state().can_add);
        assert!(desk.keys().is_empty() && desk.shown().is_none());

        // The shell says that the first layout's panes are gone from the
        // screen. They are only out of sight.
        for key in &first {
            assert!(matches!(desk.remove(key), Change::Nothing));
        }
        assert!(matches!(desk.switch(0), Change::Layout));
        assert_eq!(desk.keys(), first);
    }

    #[test]
    fn closing_the_last_pane_brings_the_picker_back() {
        let mut desk = Desk::default();
        let opened = desk.choose(&picked(WIDGETS_MENU, WIDGETS[0].code, None));
        assert!(matches!(opened, Change::Layout));
        let added = desk.choose(&picked(WIDGETS_MENU, WIDGETS[1].code, None));
        assert!(matches!(added, Change::Panel(Some(_), _)));
        assert_eq!(desk.keys(), ["w1", "w2"]);

        let closed = desk.choose(&picked(PANEL_MENU_NAME, CLOSE_ROW, Some("w1")));
        assert!(matches!(closed, Change::Panel(Some(_), _)));
        desk.remove("w1");
        assert!(!desk.state().empty);
        desk.remove("w2");
        assert!(desk.state().empty && desk.shown().is_none());
    }

    #[test]
    fn a_late_word_about_an_earlier_layout_is_ignored() {
        let mut desk = Desk::default();
        desk.choose(&picked(TEMPLATE_MENU, "classic", None));
        let earlier = desk.shown().expect("a layout is on show");
        desk.choose(&picked(TEMPLATE_MENU, "scalper", None));
        let now = desk.shown().expect("a layout is on show");
        desk.keep(LayoutChanged {
            serial: earlier.serial,
            state: earlier.state,
        });
        assert_eq!(desk.shown().map(|one| one.state), Some(now.state));
    }

    #[test]
    fn nothing_is_made_up() {
        let mut desk = Desk::default();
        desk.choose(&picked(TEMPLATE_MENU, "market", None));
        assert!(desk.state().chrome.brokers.rows.is_empty());
        for key in desk.keys() {
            let Screen::Board(board) = desk.screen(&key) else {
                panic!("{key} shows something else than an empty board");
            };
            assert!(matches!(board.body, Body::Empty { .. }), "{key}");
        }
    }
}
