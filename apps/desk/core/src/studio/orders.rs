//! The decision model's connection for AI's orders. The engine asks the model
//! itself, with an inference-only key the desk has Studio make for it
//! (`FlintTrade orders`), and holds that key in memory only. So the desk
//! hands the connection over after each Connect, after another model is
//! chosen and after the engine started again, and takes it back when the
//! person disconnects Studio.

use std::path::Path;

use flinttrade_core::safety::decision_model::{PINNED_LAYA, PINNED_LAYA_FOLDER};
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
    /// The folder of its files, for the engine to check them.
    pub folder: Option<String>,
}

/// The folder typed, tidied; `None` when it is not the full path of the
/// folder the engine can check.
#[must_use]
pub fn folder(typed: &str) -> Option<String> {
    let path = Path::new(typed.trim());
    let right = path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name == PINNED_LAYA_FOLDER);
    // Its parts put together again, so a separator at the end is gone.
    right
        .then(|| path.components().collect::<std::path::PathBuf>())?
        .to_str()
        .map(str::to_owned)
}

/// The folder to hand over with `model`: the saved one, only for the model
/// whose files the engine knows and a Studio on this computer. The engine
/// takes no other.
#[must_use]
pub fn folder_for(model: &str, saved: &str, here: bool) -> Option<String> {
    (here && model == PINNED_LAYA)
        .then(|| folder(saved))
        .flatten()
}

/// The line on the model's files; `None` for a model whose files FlintTrade
/// can't know, and before the engine has the connection.
#[must_use]
pub fn files_line(link: Option<&DecisionLink>, here: bool) -> Option<Line> {
    let link = link.filter(|link| link.connected && link.model.as_deref() == Some(PINNED_LAYA))?;
    let (value, detail, tone) = match link.files.as_deref()? {
        "pinned" => (
            w::FILES_PINNED,
            Some(w::FILES_PINNED_MEANS.to_owned()),
            Tone::Good,
        ),
        "checking" => (w::FILES_CHECKING, None, Tone::Plain),
        "unchecked" => {
            let why = if here {
                w::FILES_UNCHECKED_MEANS
            } else {
                w::FILES_ELSEWHERE_MEANS
            };
            (w::FILES_UNCHECKED, Some(why.to_owned()), Tone::Warn)
        }
        code => (
            w::FILES_BAD,
            Some(format!("{} {}", w::files_because(code), w::FILES_BAD_MEANS)),
            Tone::Bad,
        ),
    };
    Some(Line {
        label: w::FILES,
        value: value.to_owned(),
        detail,
        tone,
    })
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

/// Why the model does not answer. One whose files are wrong is never asked,
/// so the files are the reason whatever else the engine says.
fn why_down(link: &DecisionLink) -> &'static str {
    let wrong = matches!(
        link.files.as_deref(),
        Some("missing" | "extra" | "wrong" | "changed")
    );
    w::down_because(if wrong {
        "wrong_files"
    } else {
        link.state.as_deref().unwrap_or_default()
    })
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
        why_down(now)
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
    let (value, why, tone) = match (link, handing) {
        (None, _) => (w::AI_NOT_CONNECTED, w::AI_NO_ENGINE, Tone::Warn),
        (Some(_), Handing::Now) => (w::AI_CONNECTING, "", Tone::Plain),
        (Some(_), Handing::NoKey) => (w::AI_NOT_CONNECTED, w::AI_NO_KEY, Tone::Bad),
        (Some(_), Handing::Refused) => (w::AI_NOT_CONNECTED, w::AI_REFUSED, Tone::Bad),
        (Some(link), Handing::Done) if link.ready() => (w::AI_READY, "", Tone::Good),
        (Some(link), Handing::Done) if link.connected => (w::AI_DOWN, why_down(link), Tone::Bad),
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
            files: Some("unchecked".to_owned()),
        }
    }

    fn at(round: u64, model: &str) -> For {
        For {
            round,
            model: model.to_owned(),
            folder: None,
        }
    }

    fn here() -> String {
        let root = if cfg!(windows) {
            "C:\\models"
        } else {
            "/models"
        };
        Path::new(root)
            .join(PINNED_LAYA_FOLDER)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn only_the_full_path_of_the_pinned_folder_is_taken() {
        assert_eq!(folder(&format!(" {} ", here())), Some(here()));
        assert_eq!(folder(&format!("{}/", here())), Some(here()));
        for wrong in ["", PINNED_LAYA_FOLDER, "/models/another"] {
            assert_eq!(folder(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_folder_goes_only_with_its_model_in_a_studio_here() {
        assert_eq!(folder_for(PINNED_LAYA, &here(), true), Some(here()));
        assert_eq!(folder_for(PINNED_LAYA, &here(), false), None);
        assert_eq!(folder_for("laya-english", &here(), true), None);
        assert_eq!(folder_for(PINNED_LAYA, "", true), None);
    }

    #[test]
    fn a_folder_given_later_is_handed_over_too() {
        let stands = link(PINNED_LAYA, "ready");
        let before = at(1, PINNED_LAYA);
        let after = For {
            folder: Some(here()),
            ..before.clone()
        };
        assert_eq!(
            act(&stands, Some(&after), Some(&before), false),
            Act::HandOver
        );
    }

    #[test]
    fn the_files_line_says_checked_only_when_the_engine_does() {
        let files = |code: &str| DecisionLink {
            files: Some(code.to_owned()),
            ..link(PINNED_LAYA, "ready")
        };
        let said = |code: &str| files_line(Some(&files(code)), true).expect("a line");
        assert_eq!(said("pinned").tone, Tone::Good);
        for code in ["unchecked", "checking", "missing", "something_new"] {
            assert_ne!(said(code).value, w::FILES_PINNED, "{code}");
        }
        assert_eq!(said("changed").tone, Tone::Bad);
        // The model is not asked, so the engine still says it has not answered.
        let never = DecisionLink {
            state: Some("not_ready".to_owned()),
            ..files("missing")
        };
        let line = line(Some(&never), Handing::Done);
        let why = w::down_because("wrong_files");
        assert!(line.detail.is_some_and(|said| said.starts_with(why)));
        let away = files_line(Some(&files("unchecked")), false).expect("a line");
        assert_eq!(away.detail.as_deref(), Some(w::FILES_ELSEWHERE_MEANS));
        // Another model, an older engine, no connection.
        assert_eq!(files_line(Some(&link("jev", "ready")), true), None);
        let old = DecisionLink {
            files: None,
            ..files("pinned")
        };
        assert_eq!(files_line(Some(&old), true), None);
        assert_eq!(files_line(None, true), None);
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
