//! The option-chain widget: the table on the made-up chain, repriced on
//! every tick. In Demo there is one underlying, so the chain reads the same
//! on every link colour; its colour is kept for when there are more.

use flinttrade_core::ist::IstDateTime;
use flinttrade_ui::chain::OptionChain;
use flinttrade_view::{en_in, theme::LinkColour, words::glossary};
use gpui_kit::component::{
    Sizable as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
    table::{DataTable, TableState},
};
use gpui_kit::*;
use serde_json::Value;

use super::SaveRequest;
use crate::{look::Appearance, market::Market};

/// The name the layout knows this panel by.
pub const NAME: &str = "Chain";

/// The option-chain panel.
pub struct ChainPanel {
    table: Entity<TableState<OptionChain>>,
    expiry: IstDateTime,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    link: LinkColour,
    focus: FocusHandle,
    _sub: Subscription,
}

/// The panel's title: `Option chain · Expiry 15 Dec 2026, 15:30 IST`.
#[must_use]
pub fn title(expiry: IstDateTime) -> String {
    format!(
        "{} · {} {}",
        glossary::OPTION_CHAIN,
        glossary::EXPIRY,
        en_in::date_time(expiry)
    )
}

impl ChainPanel {
    /// A chain widget on `market`, restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        save: Entity<SaveRequest>,
        saved: Option<&Value>,
        default_link: LinkColour,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let feed = &market.read(cx).feed;
        let chain = OptionChain::new(feed.chain.clone(), feed.ltp, feed.atm_strike);
        let expiry = feed.expiry;
        let atm_row = chain.atm_row();
        let table = cx.new(|cx| {
            let mut state = TableState::new(chain, window, cx);
            // Open with the at-the-money strike near the top.
            state.scroll_to_row(atm_row.saturating_sub(3), cx);
            state
        });
        let handle = table.clone();
        let _sub = cx.observe(&market, move |this: &mut Self, market, cx| {
            let feed = &market.read(cx).feed;
            let (rows, forward, atm) = (feed.chain.clone(), feed.ltp, feed.atm_strike);
            this.expiry = feed.expiry;
            handle.update(cx, |t, cx| {
                t.delegate_mut().set_rows(rows, forward, atm);
                cx.notify();
            });
        });
        Self {
            table,
            expiry,
            appearance,
            save,
            link: super::saved_link(saved, default_link),
            focus: cx.focus_handle(),
            _sub,
        }
    }
}

impl EventEmitter<PanelEvent> for ChainPanel {}
impl Focusable for ChainPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for ChainPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, self.link));
        state
    }
}
impl Panel for ChainPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(title(self.expiry), self.link, &self.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(glossary::OPTION_CHAIN.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| {
                p.link = link;
                p.save.update(cx, |_, cx| cx.notify());
                cx.notify();
            });
        })
    }
}
impl Render for ChainPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        DataTable::new(&self.table)
            .stripe(true)
            .bordered(true)
            .small()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    #[::core::prelude::v1::test]
    fn the_title_names_the_expiry() {
        let expiry = IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 15).expect("date"),
            Time::from_hms(15, 30, 0).expect("time"),
        );
        assert_eq!(
            title(expiry),
            "Option chain · Expiry 15 Dec 2026, 15:30 IST"
        );
    }
}
