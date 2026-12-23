//! The desk as every platform shows it, driven the way a person would: at the
//! size of a window, a tablet and a phone, and in a terminal.

use std::collections::BTreeSet;
use std::time::Duration;

use flinttrade_everywhere::{App, TEMPLATES, Tree, WIDGETS};
use nsh_core::{Size, element::Root, prelude::px};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, Screen};

/// A window, a tablet held upright and a phone.
const SIZES: [(f32, f32); 3] = [(1440.0, 900.0), (768.0, 900.0), (390.0, 844.0)];
/// How far past an edge still counts as on the edge.
const HAIR: f32 = 0.5;

/// Starts the desk in a window of this size.
fn desk(width: f32, height: f32) -> Headless {
    let mut config = EngineConfig::new(Root::of::<App>());
    config.viewport = Size::new(px(width), px(height));
    let mut app = Headless::start(config).expect("the desk starts");
    app.first_render().expect("the desk draws");
    app.wait_for("id:layout-0").expect("a layout is there");
    app
}

/// Where a part is: its left edge, its right edge and its height.
fn across(app: &Headless, selector: &str) -> (f32, f32, f32) {
    let place = app
        .screen()
        .layout(selector)
        .expect("one part has this name")
        .unwrap_or_else(|| panic!("{selector} has no place"));
    let left = place.bounds.origin.x.0;
    (
        left,
        left + place.bounds.size.width.0,
        place.bounds.size.height.0,
    )
}

/// The widgets a ready-made layout asks for.
fn asked_for(tree: &Tree, into: &mut Vec<&'static str>) {
    match tree {
        Tree::Split(_, parts) => parts.iter().for_each(|part| asked_for(part, into)),
        Tree::Pane(_, codes, _) => into.extend(codes.iter()),
    }
}

#[test]
fn every_template_asks_for_widgets_that_exist() {
    let known: BTreeSet<_> = WIDGETS.iter().map(|widget| widget.code).collect();
    assert_eq!(known.len(), WIDGETS.len(), "two widgets share a code");
    for template in &TEMPLATES {
        let mut codes = Vec::new();
        asked_for(&template.tree, &mut codes);
        assert!(!codes.is_empty(), "{} is empty", template.code);
        for code in codes {
            assert!(known.contains(code), "{} wants {code}", template.code);
        }
    }
}

#[test]
fn an_empty_layout_offers_every_template_and_fits() {
    for (width, height) in SIZES {
        let app = desk(width, height);
        let (left, right, bar) = across(&app, "id:top-bar");
        assert!(left.abs() <= HAIR && (right - width).abs() <= HAIR);
        assert!((bar - 48.0).abs() <= HAIR, "the top bar is {bar} high");
        for template in &TEMPLATES {
            let (left, right, _) = across(&app, &format!("id:template-{}", template.code));
            assert!(
                left >= -HAIR && right <= width + HAIR,
                "{} runs from {left} to {right} of {width}",
                template.code
            );
        }
    }
}

#[test]
fn a_template_fills_the_window_with_its_panes() {
    for (width, height) in SIZES {
        for template in &TEMPLATES {
            let mut app = desk(width, height);
            app.press(&format!("id:template-{}", template.code))
                .expect("a card can be pressed");
            app.wait_for("id:tab-w1").expect("the first pane is there");
            app.wait_for_gone("id:picker", Duration::from_secs(2))
                .expect("the picker goes away");
            assert!(app.shows(template.name), "the layout takes its name");
            let (left, right, _) = across(&app, "id:top-bar");
            assert!(left.abs() <= HAIR && (right - width).abs() <= HAIR);
        }
    }
}

#[test]
fn a_widget_from_the_menu_says_that_there_is_no_market_data() {
    let mut app = desk(1440.0, 900.0);
    let chain = WIDGETS
        .iter()
        .find(|widget| widget.name == "Option chain")
        .expect("the option chain is a widget");
    app.press("id:menu-button-widgets").expect("the menu opens");
    let row = format!("id:row-{}", chain.code);
    app.wait_for(&row).expect("the widget is in the menu");
    app.press(&row).expect("the row can be pressed");
    app.wait_for("id:tab-w1").expect("the widget opens");
    assert!(app.shows("No market data. Connect a broker."));
}

#[test]
fn the_light_theme_goes_on_and_is_ticked() {
    let mut app = desk(1440.0, 900.0);
    let before = name_colour(&app);
    app.press("id:menu-button-view").expect("the menu opens");
    app.wait_for("id:row-light")
        .expect("the light theme is there");
    assert_eq!(app.screen().selected("id:row-light"), Ok(false));
    app.press("id:row-light").expect("the row can be pressed");
    app.wait_until(
        "the words take the theme's colour",
        Duration::from_secs(2),
        |screen| name_style(screen) != before,
    )
    .expect("the theme goes on");
    app.wait_for_gone("id:menu-rows-view", Duration::from_secs(2))
        .expect("the menu goes away");
    app.press("id:menu-button-view")
        .expect("the menu opens again");
    app.wait_for("id:row-light")
        .expect("the light theme is still there");
    assert_eq!(app.screen().selected("id:row-light"), Ok(true));
}

/// How a template's name is drawn now: its words carry the theme's colour.
fn name_colour(app: &Headless) -> String {
    name_style(app.screen())
}

/// How a template's name is drawn on this screen.
fn name_style(screen: &Screen) -> String {
    let name = format!("text:{}", TEMPLATES[0].name);
    let style = screen
        .span_style(&name)
        .expect("the template's name is on the picker");
    format!("{style:?}")
}

#[test]
fn layouts_are_added_up_to_five_and_switched() {
    let mut app = desk(1440.0, 900.0);
    app.press("id:template-classic")
        .expect("a card can be pressed");
    app.wait_for("id:tab-w1").expect("the first pane is there");
    for index in 1..5 {
        app.press("id:add-layout").expect("a layout can be added");
        app.wait_for(&format!("id:layout-{index}"))
            .expect("the new layout has a tab");
        app.wait_for("id:picker").expect("the new layout is empty");
    }
    app.press("id:layout-0").expect("the first layout is there");
    app.wait_for("id:tab-w1")
        .expect("its panes are still there");
}

mod in_a_terminal {
    use std::time::{Duration, Instant};

    use flinttrade_everywhere::App;
    use nsh_platform_tui::{AppOptions, AppView, Root};
    use ratatui_core::{backend::TestBackend, terminal::Terminal};

    /// Draws the desk in a terminal until it shows `words`, and gives back
    /// every row as text.
    fn drawn(columns: u16, rows: u16, words: &str) -> Vec<String> {
        let mut view = AppView::new(AppOptions::default());
        let mut terminal =
            Terminal::new(TestBackend::new(columns, rows)).expect("a terminal of this size");
        view.load(nsh_platform_tui::App::Rust(Root::of::<App>()))
            .expect("the desk loads");
        let late = Instant::now() + Duration::from_secs(20);
        loop {
            terminal
                .draw(|frame| view.render(frame, frame.area()))
                .expect("the desk draws");
            let buffer = terminal.backend().buffer();
            let lines: Vec<String> = (0..rows)
                .map(|y| (0..columns).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();
            if lines.iter().any(|line| line.contains(words)) || Instant::now() > late {
                return lines;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_picker_shows_in_a_wide_and_in_a_narrow_terminal() {
        for (columns, rows) in [(160, 48), (48, 40)] {
            let lines = drawn(columns, rows, "Scalper Zone");
            let screen = lines.join("\n");
            assert!(screen.contains("FlintTrade"), "{screen}");
            assert!(screen.contains("Scalper Zone"), "{screen}");
        }
    }
}
