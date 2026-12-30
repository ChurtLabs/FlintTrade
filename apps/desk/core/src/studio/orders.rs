//! The decision model's connection for AI's orders. The engine asks the model
//! itself, with an inference-only key the desk has Studio make for it
//! (`FlintTrade orders`), and holds that key in memory only. So the desk
//! hands the connection over after each Connect, after another model is
//! chosen and after the engine started again, and takes it back when the
//! person disconnects Studio.

use flinttrade_view::engine::DecisionLink;
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::words::decision_model as w;

/// The Studio and model a connection is for: the desk's count of Connects,
/// and the model's exact name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct For {
    /// Which Connect it was.
    pub round: u64,
    /// The model.
    pub model: String,
}

/// What the desk does about the engine's connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// It stands as it should.
    Nothing,
    /// Has a key made and hands it over.
    HandOver,
    /// Takes the connection back.
    TakeBack,
}

/// What to do when the engine says `link`, the desk is connected to
/// `studio`, and it last handed over `handed`. `left` says the person
/// disconnected Studio, unlike a Studio that only does not answer now.
///
/// A key Studio refuses is not made again by itself: two computers that
/// share one Studio would each take the other's away without end.
#[must_use]
pub fn act(link: &DecisionLink, studio: Option<&For>, handed: Option<&For>, left: bool) -> Act {
    match studio {
        Some(now) => {
            let stands = link.connected && link.model.as_deref() == Some(now.model.as_str());
            if stands && handed == Some(now) {
                Act::Nothing
            } else {
                Act::HandOver
            }
        }
        None if left && handed.is_some() && link.connected => Act::TakeBack,
        None => Act::Nothing,
    }
}

/// Why the model stopped answering AI's orders between two reads of the
/// same connection; `None` when it did not. A connection the desk replaced
/// or took back is no news.
#[must_use]
pub fn went_down(before: Option<&DecisionLink>, now: &DecisionLink) -> Option<&'static str> {
    let before = before.filter(|link| link.ready())?;
    if now.ready() || (now.connected && now.model != before.model) {
        return None;
    }
    Some(if now.connected {
        w::down_because(now.state.as_deref().unwrap_or_default())
    } else {
        // The engine no longer holds the key.
        w::AI_LOST
    })
}

/// How the last hand-over went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Handing {
    /// None is under way, or the last one went through.
    #[default]
    Done,
    /// Under way.
    Now,
    /// Studio did not make the key.
    NoKey,
    /// The engine did not take it.
    Refused,
}

/// The line that says whether AI's orders can go, for the Decision model
/// tab. `link` is `None` with no engine to ask.
#[must_use]
pub fn line(link: Option<&DecisionLink>, handing: Handing) -> Line {
    let because = |link: &DecisionLink| w::down_because(link.state.as_deref().unwrap_or_default());
    let (value, why, tone) = match (link, handing) {
        (None, _) => (w::AI_NOT_CONNECTED, w::AI_NO_ENGINE, Tone::Warn),
        (Some(_), Handing::Now) => (w::AI_CONNECTING, "", Tone::Plain),
        (Some(_), Handing::NoKey) => (w::AI_NOT_CONNECTED, w::AI_NO_KEY, Tone::Bad),
        (Some(_), Handing::Refused) => (w::AI_NOT_CONNECTED, w::AI_REFUSED, Tone::Bad),
        (Some(link), Handing::Done) if link.ready() => (w::AI_READY, "", Tone::Good),
        (Some(link), Handing::Done) if link.connected => (w::AI_DOWN, because(link), Tone::Bad),
        (Some(_), Handing::Done) => (w::AI_NOT_CONNECTED, w::AI_NO_STUDIO, Tone::Warn),
    };
    Line {
        label: w::AI_ORDERS,
        value: value.to_owned(),
        detail: (!why.is_empty()).then(|| format!("{why} {}", w::AI_MEANS)),
        tone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(model: &str, state: &str) -> DecisionLink {
        DecisionLink {
            connected: true,
            model: Some(model.to_owned()),
            state: Some(state.to_owned()),
        }
    }

    fn at(round: u64, model: &str) -> For {
        For {
            round,
            model: model.to_owned(),
        }
    }

    #[test]
    fn a_connected_studio_is_handed_over_once() {
        let none = DecisionLink::default();
        let laya = at(1, "laya");
        assert_eq!(act(&none, Some(&laya), None, false), Act::HandOver);
        let stands = link("laya", "ready");
        assert_eq!(act(&stands, Some(&laya), Some(&laya), false), Act::Nothing);
        // Still loading, or with a key Studio refuses: not made again.
        for state in ["still_loading", "key_refused"] {
            let slow = link("laya", state);
            assert_eq!(act(&slow, Some(&laya), Some(&laya), false), Act::Nothing);
        }
    }

    #[test]
    fn it_is_handed_over_again_after_a_restart_another_model_or_another_connect() {
        let laya = at(1, "laya");
        let none = DecisionLink::default();
        assert_eq!(act(&none, Some(&laya), Some(&laya), false), Act::HandOver);
        let stands = link("laya", "ready");
        let other = at(1, "jev");
        assert_eq!(
            act(&stands, Some(&other), Some(&laya), false),
            Act::HandOver
        );
        let again = at(2, "laya");
        assert_eq!(
            act(&stands, Some(&again), Some(&laya), false),
            Act::HandOver
        );
    }

    #[test]
    fn it_is_taken_back_only_when_the_person_disconnects() {
        let stands = link("laya", "ready");
        let laya = at(1, "laya");
        assert_eq!(act(&stands, None, Some(&laya), true), Act::TakeBack);
        // Studio does not answer the desk now, or the desk just started.
        assert_eq!(act(&stands, None, Some(&laya), false), Act::Nothing);
        assert_eq!(act(&stands, None, None, true), Act::Nothing);
        let none = DecisionLink::default();
        assert_eq!(act(&none, None, Some(&laya), true), Act::Nothing);
    }

    #[test]
    fn only_a_model_that_was_ready_goes_down() {
        let ready = link("laya", "ready");
        let gone = link("laya", "studio_down");
        assert_eq!(
            went_down(Some(&ready), &gone),
            Some(w::down_because("studio_down"))
        );
        assert_eq!(went_down(Some(&gone), &gone), None);
        assert_eq!(went_down(None, &gone), None);
        assert_eq!(went_down(Some(&ready), &ready), None);
        // Another model was chosen: it warms up first.
        assert_eq!(went_down(Some(&ready), &link("jev", "not_ready")), None);
        assert_eq!(
            went_down(Some(&ready), &DecisionLink::default()),
            Some(w::AI_LOST)
        );
    }

    #[test]
    fn the_line_never_says_ready_unless_the_engine_does() {
        let ready = link("laya", "ready");
        assert_eq!(line(Some(&ready), Handing::Done).value, w::AI_READY);
        assert_eq!(line(Some(&ready), Handing::Done).detail, None);
        assert_eq!(line(None, Handing::Done).value, w::AI_NOT_CONNECTED);
        for handing in [Handing::Now, Handing::NoKey, Handing::Refused] {
            assert_ne!(line(Some(&ready), handing).value, w::AI_READY);
        }
        let odd = link("laya", "something_new");
        let odd = line(Some(&odd), Handing::Done);
        assert_eq!(odd.value, w::AI_DOWN);
        assert!(odd.detail.is_some_and(|d| d.ends_with(w::AI_MEANS)));
        let none = DecisionLink::default();
        assert_eq!(line(Some(&none), Handing::Done).value, w::AI_NOT_CONNECTED);
    }
}
