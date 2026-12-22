//! The Studio window's Media tab, in words: the speech models on Unsloth
//! Studio's computer, loading one on the processor, a recorded journal note
//! turned into text, and which image, video and speech models Studio holds.
//!
//! The desk's entity reads Studio and fills [`SpeechModel`], [`Held`] and
//! [`MediaState`]; this module turns them into rows, lines and which
//! buttons are live. A speech model is only ever loaded on the processor,
//! so the graphics card stays with the decision model. Making pictures,
//! video and other audio stays in Studio's own screens. Nothing here places
//! an order.

use flinttrade_core::Decimal;

use crate::en_in;
use crate::system::{Line, Tone};
use crate::words::media as w;

/// One speech model on Studio's computer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpeechModel {
    /// Its engine, as Studio names it (`gguf`, `transformers`, ...).
    pub engine: String,
    /// Its id.
    pub model: String,
    /// It is the one in memory.
    pub loaded: bool,
}

/// What Studio holds in memory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Held {
    /// The speech model, its engine and device; `None` when none.
    pub speech: Option<(String, String, Option<String>)>,
    /// The image model and the MiB it holds; `None` when none.
    pub image: Option<(String, Option<u64>)>,
    /// The video model; `None` when none.
    pub video: Option<String>,
    /// Studio was read since the desk connected.
    pub read: bool,
}

/// Where the tab stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaState {
    /// Whether the desk can reach Studio.
    pub connected: bool,
    /// A read is in flight.
    pub reading: bool,
    /// A load is in flight.
    pub loading: bool,
    /// A transcription is in flight.
    pub transcribing: bool,
}

/// One row of the speech models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechRow {
    /// `engine:model`, for the press.
    pub key: String,
    /// The model.
    pub model: String,
    /// Its engine, in words.
    pub engine: String,
    /// Loaded or downloaded.
    pub state: (&'static str, Tone),
    /// Its Load button is live.
    pub can_load: bool,
}

/// Which of the tab's buttons are live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaButtons {
    /// Refresh.
    pub refresh: bool,
    /// Transcribe, once a recording is named.
    pub transcribe: bool,
}

/// The key a row's press carries: `engine:model`.
#[must_use]
pub fn row_key(engine: &str, model: &str) -> String {
    format!("{engine}:{model}")
}

/// The engine and model a press names, if it is one of `models`.
#[must_use]
pub fn chosen<'a>(models: &'a [SpeechModel], key: &str) -> Option<&'a SpeechModel> {
    let (engine, model) = key.split_once(':')?;
    models
        .iter()
        .find(|m| m.engine == engine && m.model == model)
}

/// The speech models, loaded first.
#[must_use]
pub fn speech_rows(models: &[SpeechModel], state: &MediaState) -> Vec<SpeechRow> {
    let idle = state.connected && !state.reading && !state.loading && !state.transcribing;
    let mut rows: Vec<SpeechRow> = models
        .iter()
        .map(|m| SpeechRow {
            key: row_key(&m.engine, &m.model),
            model: m.model.clone(),
            engine: w::engine(&m.engine).to_owned(),
            state: if m.loaded {
                (w::LOADED, Tone::Good)
            } else {
                (w::ON_DISK, Tone::Plain)
            },
            can_load: idle && !m.loaded,
        })
        .collect();
    rows.sort_by_key(|r| r.state.0 != w::LOADED);
    rows
}

/// What Studio holds: speech, image and video, one line each.
#[must_use]
pub fn held_lines(held: &Held) -> Vec<Line> {
    let line = |label, value: Option<String>| {
        let (value, tone) = match value {
            _ if !held.read => (w::NOT_READ.to_owned(), Tone::Plain),
            Some(value) => (value, Tone::Warn),
            None => (w::NONE_LOADED.to_owned(), Tone::Plain),
        };
        Line {
            label,
            value,
            detail: None,
            tone,
        }
    };
    let speech = held.speech.as_ref().map(|(model, engine, device)| {
        w::speech_loaded(model, w::engine(engine), device.as_deref())
    });
    let mut speech_line = line(w::SPEECH, speech);
    if held
        .speech
        .as_ref()
        .is_some_and(|(_, _, d)| d.as_deref() == Some("cpu"))
    {
        // On the processor it takes nothing from the decision model.
        speech_line.tone = Tone::Good;
    }
    let image = held.image.as_ref().map(|(model, mib)| {
        let gb = mib.map(|mib| en_in::number(Decimal::from(mib) / Decimal::from(1024), 1));
        w::holds(model, gb.as_deref())
    });
    vec![
        speech_line,
        line(w::IMAGE, image),
        line(w::VIDEO, held.video.clone()),
    ]
}

/// Which buttons are live: Transcribe needs a speech model in memory.
#[must_use]
pub fn media_buttons(state: &MediaState, models: &[SpeechModel]) -> MediaButtons {
    let idle = state.connected && !state.reading && !state.loading && !state.transcribing;
    MediaButtons {
        refresh: idle,
        transcribe: idle && models.iter().any(|m| m.loaded),
    }
}

/// The line under the text: how long the speech was and who wrote it.
#[must_use]
pub fn heard(seconds: Option<f64>, model: &str) -> String {
    let seconds = seconds
        .and_then(|s| Decimal::try_from(s).ok())
        .map(|s| en_in::number(s, 1));
    w::heard(seconds.as_deref(), model)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Vec<SpeechModel> {
        vec![
            SpeechModel {
                engine: "transformers".to_owned(),
                model: "openai/whisper-small".to_owned(),
                loaded: false,
            },
            SpeechModel {
                engine: "gguf".to_owned(),
                model: "small.en".to_owned(),
                loaded: true,
            },
        ]
    }

    fn connected() -> MediaState {
        MediaState {
            connected: true,
            ..MediaState::default()
        }
    }

    #[test]
    fn rows_put_the_loaded_model_first_and_offer_load_on_the_rest() {
        let rows = speech_rows(&models(), &connected());
        assert_eq!(rows[0].model, "small.en");
        assert_eq!(rows[0].engine, "whisper.cpp");
        assert_eq!(rows[0].state, (w::LOADED, Tone::Good));
        assert!(!rows[0].can_load);
        assert!(rows[1].can_load);
        assert_eq!(rows[1].key, "transformers:openai/whisper-small");
        let busy = MediaState {
            transcribing: true,
            ..connected()
        };
        assert!(speech_rows(&models(), &busy).iter().all(|r| !r.can_load));
        assert!(
            speech_rows(&models(), &MediaState::default())
                .iter()
                .all(|r| !r.can_load)
        );
    }

    #[test]
    fn a_press_names_one_of_the_models_or_none() {
        let models = models();
        assert_eq!(
            chosen(&models, "gguf:small.en").map(|m| m.model.as_str()),
            Some("small.en")
        );
        assert!(chosen(&models, "gguf:large").is_none());
        assert!(chosen(&models, "small.en").is_none());
    }

    #[test]
    fn transcribe_needs_a_loaded_model_and_an_idle_tab() {
        assert!(media_buttons(&connected(), &models()).transcribe);
        let mut none = models();
        none[1].loaded = false;
        assert!(!media_buttons(&connected(), &none).transcribe);
        let loading = MediaState {
            loading: true,
            ..connected()
        };
        assert_eq!(
            media_buttons(&loading, &models()),
            MediaButtons {
                refresh: false,
                transcribe: false
            }
        );
    }

    #[test]
    fn the_held_lines_say_what_takes_the_graphics_card() {
        let unread = held_lines(&Held::default());
        assert!(unread.iter().all(|l| l.value == w::NOT_READ));
        let held = Held {
            speech: Some((
                "small.en".to_owned(),
                "gguf".to_owned(),
                Some("cpu".to_owned()),
            )),
            image: Some(("unsloth/Z-Image-Turbo-GGUF".to_owned(), Some(5120))),
            video: None,
            read: true,
        };
        let lines = held_lines(&held);
        assert_eq!(lines[0].value, "small.en on whisper.cpp, processor");
        assert_eq!(lines[0].tone, Tone::Good);
        assert_eq!(
            lines[1].value,
            "unsloth/Z-Image-Turbo-GGUF, 5.0 GB of the graphics card"
        );
        assert_eq!(lines[1].tone, Tone::Warn);
        assert_eq!(lines[2].value, w::NONE_LOADED);
    }

    #[test]
    fn the_text_says_how_long_and_who_wrote_it() {
        assert_eq!(
            heard(Some(9.44), "small.en"),
            "9.4 s of speech, written by small.en"
        );
        assert_eq!(heard(None, "small.en"), "Written by small.en");
    }
}
