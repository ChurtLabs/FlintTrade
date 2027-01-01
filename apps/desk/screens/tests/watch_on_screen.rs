//! The watchlists and heatmap widgets drawn by NSH's own engine, without a
//! window: the host sends what a widget shows, the screen shows it, a press
//! the host acts on is posted with the widget's key, and a price tick keeps
//! the table it lands in.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    heatmap::{self, Heatmap, Map, Source, Tile},
    options::Choice,
    watchlists::{
        AddMenu, Find, Group, Item, ListMenu, Lists, WatchBody, WatchRow, WatchTable, Watchlists,
    },
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

/// Every act the screen posted, in order.
type Acts = Arc<Mutex<Vec<Act>>>;

fn start(screen: Screen) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, screen);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(720.0), px(420.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, host, acts)
}

fn show(host: &HostChannel, screen: Screen) {
    let shown = Shown {
        key: String::new(),
        screen: Some(screen),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

/// Waits until the screen has posted `n` acts, and returns their actions.
fn acts_after(app: &mut Headless, acts: &Acts, n: usize) -> Vec<Action> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while acts.lock().expect("acts").len() < n && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    acts.lock()
        .expect("acts")
        .iter()
        .map(|a| a.action.clone())
        .collect()
}

fn item(key: &str, label: &str, enabled: bool) -> Item {
    Item {
        key: key.into(),
        label: label.into(),
        enabled,
    }
}

fn row(i: usize, last: &str) -> WatchRow {
    WatchRow {
        key: format!("k{i}"),
        symbol: format!("SYM{i}"),
        name: format!("Company {i}"),
        last: last.into(),
        change: "+1.50".into(),
        change_pct: "+0.25%".into(),
        tone: Tone::Up,
        priced: true,
    }
}

/// A fixed list of `n` symbols, every last price `last`.
fn lists(n: usize, last: &str) -> Lists {
    Lists {
        tabs: vec!["Main".into(), "Banks · Scan".into()],
        open: Some(0),
        menu: ListMenu {
            label: "Watchlist".into(),
            add_list: item("", "Add watchlist", true),
            scans_heading: "Add scan view".into(),
            scans: vec![item("7", "Gap up", true)],
            rename: item("", "Rename", true),
            remove: item("", "Remove watchlist", true),
        },
        renaming: None,
        add: Some(AddMenu {
            label: "Add symbol".into(),
            full: String::new(),
            groups: vec![Group {
                heading: "Stocks".into(),
                items: vec![
                    item("s0", "Amber Ltd", true),
                    item("s1", "Birch Ltd", false),
                ],
            }],
        }),
        find: Some(Find {
            hint: "Find a share".into(),
            ..Find::default()
        }),
        scan: None,
        body: WatchBody::Table(WatchTable {
            columns: vec!["Name".into(), "LTP".into()],
            rows: (0..n).map(|i| row(i, last)).collect(),
            editable: true,
            chosen: None,
            buttons: ["Move up".into(), "Move down".into(), "Remove".into()],
        }),
    }
}

fn watch(l: Lists) -> Screen {
    Screen::Watchlists(Watchlists::Lists(Box::new(l)))
}

#[test]
fn no_market_data_shows_the_empty_state_alone() {
    let screen = Screen::Watchlists(Watchlists::NoData {
        heading: "No market data. Connect a broker.".into(),
        detail: "This widget shows prices from a connected broker.".into(),
    });
    let (mut app, host, _) = start(screen);
    app.wait_for("text:No market data. Connect a broker.")
        .expect("the empty state");
    assert!(!app.screen().matches("id:watch-tabs").unwrap());
    show(&host, watch(lists(2, "100.00")));
    app.wait_for("text:SYM1")
        .expect("the rows once prices come");
    app.wait_for("text:Main").expect("the tabs");
}

#[test]
fn the_rows_show_the_hosts_figures_and_a_press_follows_the_symbol() {
    let (mut app, _, acts) = start(watch(lists(2, "24,012.35")));
    for shown in [
        "Name",
        "LTP",
        "SYM0",
        "Company 1",
        "24,012.35",
        "+1.50 (+0.25%)",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    app.press("text:SYM1").expect("a row");
    assert_eq!(
        acts_after(&mut app, &acts, 1),
        [Action::Follow { key: "k1".into() }]
    );
    app.press("id:watch-down-0").expect("move down");
    app.press("id:watch-remove-1").expect("remove");
    assert_eq!(
        acts_after(&mut app, &acts, 3)[1..],
        [
            Action::MoveSymbol {
                key: "k0".into(),
                up: false
            },
            Action::RemoveSymbol { key: "k1".into() },
        ]
    );
    // A row's buttons do not also follow its symbol.
    app.idle(Duration::from_millis(100)).expect("settle");
    assert_eq!(acts.lock().expect("acts").len(), 3);
    // The first row cannot move up, the last cannot move down.
    assert!(!app.screen().enabled("id:watch-up-0").unwrap());
    assert!(!app.screen().enabled("id:watch-down-1").unwrap());
}

#[test]
fn a_price_tick_keeps_the_table_and_where_it_was_scrolled() {
    let (mut app, host, _) = start(watch(lists(40, "100.00")));
    app.wait_for("text:SYM0").expect("the first rows");
    let table = app.screen().id("id:watch-table").expect("the table");
    app.scroll("id:watch-table", px(1200.0))
        .expect("scroll down");
    app.wait_for("text:SYM30").expect("rows further down");
    app.wait_for_gone("text:SYM0", Duration::from_secs(5))
        .expect("the first row scrolled away");
    let remove = app.screen().id("id:watch-remove-30").expect("its button");
    // A tick: every price moves.
    show(&host, watch(lists(40, "101.25")));
    app.wait_for("text:101.25").expect("the new prices");
    app.idle(Duration::from_millis(100)).expect("settle");
    assert_eq!(
        app.screen().id("id:watch-table").expect("the table"),
        table,
        "a tick keeps the same table"
    );
    assert!(app.screen().shows("SYM30"), "a tick keeps the scroll");
    assert_eq!(
        app.screen().id("id:watch-remove-30"),
        Ok(remove),
        "a tick keeps a row's buttons"
    );
    assert!(
        !app.screen().shows("SYM0"),
        "a tick does not scroll back up"
    );
    assert!(!app.screen().shows("100.00"), "no old price is left");
}

#[test]
fn the_menus_post_what_they_add_and_the_tabs_open_lists() {
    let (mut app, _, acts) = start(watch(lists(1, "100.00")));
    app.wait_for("text:Main").expect("the tabs");
    app.press("text:Banks · Scan").expect("a tab");
    app.press("id:watch-add").expect("open Add symbol");
    app.wait_for("text:Amber Ltd").expect("the Add symbol menu");
    app.press("text:Amber Ltd").expect("a symbol");
    app.press("id:watch-menu").expect("open the watchlist menu");
    app.wait_for("text:Gap up").expect("the watchlist menu");
    app.press("text:Gap up").expect("a scan view");
    app.press("id:watch-menu").expect("open the watchlist menu");
    app.wait_for("text:Rename").expect("the watchlist menu");
    app.press("text:Rename").expect("rename");
    assert_eq!(
        acts_after(&mut app, &acts, 4),
        [
            Action::OpenList { index: 1 },
            Action::AddSymbol { key: "s0".into() },
            Action::AddScanView { key: "7".into() },
            Action::StartRename,
        ]
    );
}

#[test]
fn a_share_is_found_by_typing_and_added_by_a_press() {
    let (mut app, host, acts) = start(watch(lists(1, "100.00")));
    app.wait_for("id:watch-find").expect("the field");
    assert!(!app.screen().matches("id:watch-found").unwrap());
    app.type_text("id:watch-find", "amb").expect("type");
    let typed = acts_after(&mut app, &acts, 1);
    assert!(matches!(typed.last(), Some(Action::FindShare { .. })));
    let find = |note: &str, found: Vec<Item>| Find {
        hint: "Find a share".into(),
        note: note.into(),
        found,
    };
    let mut l = lists(1, "100.00");
    l.find = Some(find("Looking for shares.", Vec::new()));
    show(&host, watch(l.clone()));
    app.wait_for("text:Looking for shares.").expect("the note");
    // A price tick and new strikes in the menu keep the field.
    let field = app.screen().id("id:watch-find").expect("the field");
    l.find = Some(find(
        "",
        vec![
            item("amber", "AMBER  Amber Motors", true),
            item("ambit", "AMBIT  Ambit Mills", false),
        ],
    ));
    if let Some(add) = &mut l.add {
        add.groups[0].items[0].label = "Another strike".into();
    }
    show(&host, watch(l));
    app.wait_for("text:AMBER  Amber Motors").expect("the share");
    assert_eq!(app.screen().id("id:watch-find").expect("the field"), field);
    let before = acts.lock().expect("acts").len();
    app.press("id:watch-found-0").expect("add it");
    let posted = acts_after(&mut app, &acts, before + 2);
    assert_eq!(
        posted[before..],
        [
            Action::AddSymbol {
                key: "amber".into()
            },
            Action::FindShare {
                text: String::new()
            },
        ]
    );
}

#[test]
fn renaming_types_in_the_tab_and_posts_the_name() {
    let mut l = lists(1, "100.00");
    l.renaming = Some("Main".into());
    let (mut app, _, acts) = start(watch(l));
    app.wait_for("id:watch-rename").expect("the name's field");
    app.clear("id:watch-rename").expect("clear the name");
    app.type_text("id:watch-rename", "Banks").expect("type");
    app.submit("id:watch-rename").expect("keep the name");
    let posted = acts_after(&mut app, &acts, 1);
    assert_eq!(
        posted.first(),
        Some(&Action::Rename {
            name: "Banks".into()
        })
    );
}

#[test]
fn a_scan_view_shows_its_conditions_and_no_row_buttons() {
    let mut l = lists(1, "100.00");
    l.add = None;
    l.find = None;
    l.scan = Some("Scan: change above 2%".into());
    if let WatchBody::Table(t) = &mut l.body {
        t.editable = false;
    }
    let (mut app, host, _) = start(watch(l.clone()));
    app.wait_for("text:Scan: change above 2%")
        .expect("the conditions");
    assert!(!app.screen().matches("id:watch-add").unwrap());
    assert!(!app.screen().matches("id:watch-up-0").unwrap());
    l.body = WatchBody::Empty {
        heading: "No symbol matches this scan now.".into(),
        detail: "Matches of every condition.".into(),
    };
    show(&host, watch(l));
    app.wait_for("text:No symbol matches this scan now.")
        .expect("the empty list");
}

fn heat(step: usize, ltp: &str) -> Screen {
    Screen::Heatmap(Heatmap::Map(Box::new(Map {
        source_label: "Symbols".into(),
        source: "Every symbol".into(),
        sources: vec![
            Source {
                label: "Every symbol".into(),
                chosen: true,
                list: false,
            },
            Source {
                label: "Main".into(),
                chosen: false,
                list: true,
            },
        ],
        lists_heading: "Watchlists".into(),
        tiles: vec![
            Tile {
                key: "fut".into(),
                code: "FUT".into(),
                ltp: ltp.into(),
                change_pct: "+0.05%".into(),
                step,
                size: 900,
                ..Tile::default()
            },
            Tile {
                key: "amber".into(),
                code: "AMBER".into(),
                ltp: "\u{2014}".into(),
                change_pct: "\u{2014}".into(),
                step: 3,
                size: 400,
                ..Tile::default()
            },
        ],
        sizes: [("Equal", true), ("By size", false)]
            .map(|(label, chosen)| Choice {
                label: label.into(),
                chosen,
            })
            .into(),
        by_sector_label: "By sector".into(),
        by_sector: false,
        groups: vec![],
        sized: false,
        chosen: None,
        link: None,
        empty: "Nothing to show.".into(),
        legend_label: "Change from previous close".into(),
        legend: (0..heatmap::STEPS).map(|i| format!("step {i}")).collect(),
        detail: "Each tile is one symbol.".into(),
    })))
}

#[test]
fn the_heatmap_shows_its_tiles_legend_and_menu_and_keeps_tiles_on_a_tick() {
    let (mut app, host, acts) = start(heat(4, "24,012.35"));
    for shown in [
        "FUT",
        "24,012.35",
        "AMBER",
        "step 6",
        "Each tile is one symbol.",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    app.wait_for("label:Change from previous close")
        .expect("the legend");
    let tile = app.screen().id("id:heat-tile-FUT").expect("the tile");
    show(&host, heat(6, "24,512.00"));
    app.wait_for("text:24,512.00").expect("the new price");
    assert_eq!(
        app.screen().id("id:heat-tile-FUT").expect("the tile"),
        tile,
        "a tick keeps the tile"
    );
    app.press("text:AMBER").expect("a tile");
    app.press("id:heat-source").expect("open the sources");
    app.wait_for("text:Main").expect("the sources");
    app.press("text:Main").expect("a watchlist");
    assert_eq!(
        acts_after(&mut app, &acts, 2),
        [
            Action::Follow {
                key: "amber".into()
            },
            Action::Source { index: 1 },
        ]
    );
}

#[test]
fn the_heatmap_stands_by_size_and_sector_and_keeps_its_tiles() {
    let (mut app, host, acts) = start(heat(4, "24,012.35"));
    app.wait_for("text:FUT").expect("a tile");
    let tile = app.screen().id("id:heat-tile-FUT").expect("the tile");
    app.press("text:By size").expect("the sizes");
    app.press("id:heat-by-sector").expect("the switch");
    assert_eq!(
        acts_after(&mut app, &acts, 2),
        [
            Action::TileSize { by_size: true },
            Action::BySector { on: true },
        ]
    );
    let Screen::Heatmap(Heatmap::Map(mut map)) = heat(4, "24,012.35") else {
        panic!("a map");
    };
    map.groups = vec!["Banks".into(), "Power".into()];
    map.tiles[1].group = 1;
    map.sized = true;
    show(&host, Screen::Heatmap(Heatmap::Map(map)));
    app.wait_for("text:Power").expect("a sector's name");
    assert_eq!(app.screen().id("id:heat-tile-FUT").expect("the tile"), tile);
}

#[test]
fn a_heatmap_without_prices_shows_the_empty_state() {
    let (mut app, _, _) = start(Screen::Heatmap(Heatmap::NoData {
        heading: "No market data. Connect a broker.".into(),
        detail: "This widget shows prices from a connected broker.".into(),
    }));
    app.wait_for("text:No market data. Connect a broker.")
        .expect("the empty state");
    assert!(!app.screen().matches("id:heat-legend").unwrap());
}
