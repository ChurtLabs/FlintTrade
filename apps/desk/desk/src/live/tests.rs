//! The live prices' GPUI side without a network: what the desk's widgets
//! ask to stream and the notices the prices give. The prices, the thread
//! and the engine reads are tested in the desk's core.

use std::collections::BTreeSet;

use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_view::theme::LinkColour;

use super::book::{IdBook, testing::engine_answer};
use super::source::{Ended, Stage};
use super::{StreamLists, desk_shows, ended_notice, stage_notice};
use crate::instrument::{Instrument, LinkBus};

const INDEX: &str = "NSE_INDEX:Nifty 50";
const FUTURE: &str = "NFO:49229";
const CALL_26000: &str = "NFO:50112";
const PUT_25950: &str = "NFO:50111";

#[test]
fn an_unlinked_charts_own_pick_is_streamed() {
    let mut bus = LinkBus::default();
    let call = Instrument::Call { strike: 26_000 };
    let put = Instrument::Put { strike: 25_950 };
    bus.links.set(LinkColour::Blue, call);
    // A chart on no colour shows the put: no watchlist or colour has it.
    bus.charted.set(1, Some(put));
    let shown = desk_shows([Instrument::Stock { index: 0 }], &bus);
    assert!(shown.all.contains(&put), "{shown:?}");
    // The chart's pick is noted apart too, to be streamed first.
    assert_eq!(shown.charts, BTreeSet::from([put]));
    assert!(shown.all.contains(&call) && shown.all.contains(&Instrument::Future));
    let wanted: Vec<String> = IdBook::from_engine(&engine_answer())
        .wanted(&shown)
        .keys()
        .map(ToString::to_string)
        .collect();
    assert!(wanted.contains(&PUT_25950.to_owned()), "{wanted:?}");
    // Once that chart closes, the put is no longer asked for.
    bus.charted.set(1, None);
    assert!(!desk_shows([], &bus).all.contains(&put));
}

#[test]
fn the_chain_and_the_depth_widget_ask_for_more_detail_while_open() {
    let mut bus = LinkBus::default();
    let call = Instrument::Call { strike: 26_000 };
    let put = Instrument::Put { strike: 26_000 };
    let lower = Instrument::Put { strike: 25_950 };
    bus.chains.set(7, Some(BTreeSet::from([call, put])));
    bus.depths.set(8, Some(BTreeSet::from([lower])));
    let shown = desk_shows([], &bus);
    assert_eq!(shown.greeks, BTreeSet::from([call, put]));
    assert_eq!(shown.depth, BTreeSet::from([lower]));
    assert!(shown.all.is_superset(&BTreeSet::from([call, put, lower])));
    let book = IdBook::from_engine(&engine_answer());
    let wanted = book.wanted(&shown);
    let detail = |id: &str| {
        wanted
            .get(&id.parse::<InstrumentId>().expect("id"))
            .copied()
    };
    assert_eq!(detail(CALL_26000), Some(Detail::Greeks));
    assert_eq!(detail("NFO:50113"), Some(Detail::Greeks));
    assert_eq!(detail(PUT_25950), Some(Detail::Depth));
    assert_eq!(detail(FUTURE), Some(Detail::Last));
    assert_eq!(detail(INDEX), Some(Detail::Last));
    // As the query names them: every one, and those raised.
    let lists = StreamLists::of(&wanted);
    assert_eq!(
        lists.all(),
        [FUTURE, PUT_25950, CALL_26000, "NFO:50113", INDEX]
    );
    assert_eq!(lists.greeks(), [CALL_26000, "NFO:50113"]);
    assert_eq!(lists.depth(), [PUT_25950]);
    // Once both close, everything goes back to the last price.
    bus.chains.set(7, None);
    bus.depths.set(8, None);
    let shown = desk_shows([], &bus);
    assert!(shown.greeks.is_empty() && shown.depth.is_empty());
    assert!(book.wanted(&shown).values().all(|d| *d == Detail::Last));
}

#[test]
fn notices_say_what_to_do_in_plain_words() {
    use flinttrade_view::words::prices as w;
    let other = stage_notice(Some(Stage::Connecting), Stage::OtherBrokerOnly).expect("notice");
    assert_eq!(other.body, w::UPSTOX_ONLY);
    // Said once, not on every look.
    assert!(stage_notice(Some(Stage::OtherBrokerOnly), Stage::OtherBrokerOnly).is_none());
    assert!(stage_notice(Some(Stage::Streaming), Stage::Retrying).is_some());
    assert!(stage_notice(Some(Stage::Connecting), Stage::Retrying).is_none());
    assert_eq!(
        stage_notice(Some(Stage::Streaming), Stage::Closed)
            .expect("notice")
            .body,
        w::MARKET_CLOSED
    );
    assert_eq!(
        ended_notice(Ended::SignInAgain).expect("notice").body,
        w::SIGN_IN_AGAIN
    );
    assert_eq!(
        ended_notice(Ended::NotAllowed).expect("notice").body,
        w::ENGINE_REFUSED
    );
    assert!(ended_notice(Ended::EngineGone).is_none());
}
