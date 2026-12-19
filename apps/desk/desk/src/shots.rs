//! Screenshot harness, on a throwaway branch only: picks the layout, puts
//! the test market from `feed.rs` behind the widgets and opens a window, all
//! from environment variables. Never merged.

use flinttrade_view::theme::LinkColour;
use gpui_kit::Context;
use time::{Date, Month};

use crate::{
    app::Desk,
    feed::Feed,
    layouts::{self, LayoutSet, SavedLayout, Template},
    market::Market,
    settings_panel::Section,
    widgets::WidgetKind,
};

/// The test market when `FLINT_SHOT_SAMPLE` is set, else none.
pub fn market() -> Market {
    if std::env::var_os("FLINT_SHOT_SAMPLE").is_none() {
        return Market::empty();
    }
    let today = Date::from_calendar_date(2026, Month::December, 18).unwrap_or(Date::MIN);
    Market {
        feed: Some(Feed::test_market(42, today)),
    }
}

/// The layout named by `FLINT_SHOT_TEMPLATE` or `FLINT_SHOT_WIDGET`.
pub fn layouts(link: LinkColour) -> Option<LayoutSet> {
    if let Ok(name) = std::env::var("FLINT_SHOT_TEMPLATE") {
        let template = match name.as_str() {
            "scalper" => Template::Scalper,
            "volatility" => Template::Volatility,
            "classic" => Template::Classic,
            "watchlist" => Template::Watchlist,
            "market" => Template::Market,
            _ => return None,
        };
        return Some(LayoutSet::from_template(template, link));
    }
    if let Ok(name) = std::env::var("FLINT_SHOT_WIDGET") {
        let kind: WidgetKind = serde_json::from_value(serde_json::Value::String(name.clone())).ok()?;
        let mut set = LayoutSet::from_template(Template::Scalper, link);
        set.layouts[0] = SavedLayout {
            name,
            dock: layouts::single_widget_state(kind, link),
        };
        return Some(set);
    }
    None
}

/// Opens the window named by `FLINT_SHOT_WINDOW`.
pub fn open_windows(d: &mut Desk, cx: &mut Context<'_, Desk>) {
    let Ok(which) = std::env::var("FLINT_SHOT_WINDOW") else {
        return;
    };
    match which.as_str() {
        "settings" => {
            let n: usize = std::env::var("FLINT_SHOT_SECTION")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let section = Section::ALL.get(n).copied().unwrap_or(Section::FIRST);
            d.open_settings_at(section, cx);
        }
        "journal" => d.open_journal(cx),
        "automation" => d.open_automation(cx),
        "evaluation" => d.open_evaluation(cx),
        "studio" => d.open_studio(cx),
        "notices" => {
            d.notices.update(cx, |log, cx| {
                log.board.open = true;
                cx.notify();
            });
        }
        _ => {}
    }
}
