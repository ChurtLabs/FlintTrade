//! The link colours' shared state as a GPUI model. The instruments, the
//! links and what each widget shows are plain data in the desk's core
//! ([`flinttrade_desk_core::instrument`]), re-exported here.

use std::collections::BTreeSet;

use flinttrade_view::theme::LinkColour;
use gpui_kit::*;

pub use flinttrade_desk_core::instrument::*;

/// The shared links, as a GPUI model every linked widget observes.
#[derive(Default)]
pub struct LinkBus {
    /// The instruments per colour.
    pub links: Links,
    /// What each chart shows.
    pub charted: Charted,
    /// The strikes each option chain and each open interest widget shows.
    pub chains: WidgetShows,
    /// What each Scalper and each straddle draws from past candles.
    pub history: WidgetShows,
    /// What each depth widget shows.
    pub depths: WidgetShows,
    /// Where the pointer is in the charts. A model of its own, as it moves
    /// far more often than anything else here changes; none in a test of the
    /// links alone.
    pub pointing: Option<Entity<Pointing>>,
}

impl LinkBus {
    /// Links that follow nothing yet.
    pub fn new(cx: &mut Context<'_, Self>) -> Self {
        Self {
            pointing: Some(cx.new(|_| Pointing::default())),
            ..Self::default()
        }
    }

    /// Sets what `colour` follows and tells every widget watching.
    pub fn set(&mut self, colour: LinkColour, instrument: Instrument, cx: &mut Context<'_, Self>) {
        if self.links.set(colour, instrument) {
            cx.notify();
        }
    }

    /// Notes the calls and puts option chain `chain` shows (`None` once it has
    /// closed) and tells the live prices when that changes. An open
    /// interest widget notes its strikes here too: it needs the same detail.
    pub fn chain_shows(
        &mut self,
        chain: u64,
        shown: Option<BTreeSet<Instrument>>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.chains.set(chain, shown) {
            cx.notify();
        }
    }

    /// Notes what widget `widget`, a Scalper or a straddle, draws from past
    /// candles (`None` once it has closed), so they are read.
    pub fn past_shows(
        &mut self,
        widget: u64,
        shown: Option<BTreeSet<Instrument>>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.history.set(widget, shown) {
            cx.notify();
        }
    }

    /// Notes what depth widget `depth` shows (`None` once it has closed)
    /// and tells the live prices when that changes.
    pub fn depth_shows(
        &mut self,
        depth: u64,
        shown: Option<Instrument>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.depths.set(depth, shown.map(|i| BTreeSet::from([i]))) {
            cx.notify();
        }
    }

    /// Notes what chart `chart` shows (`None` once it has closed) and tells
    /// the live prices when that changes.
    pub fn chart_shows(
        &mut self,
        chart: u64,
        shown: Option<Instrument>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.charted.set(chart, shown) {
            cx.notify();
        }
    }
}
