//! Notices read aloud by the computer's own voice.
//!
//! The desk has no voice of its own and sends nothing anywhere: it hands
//! the words to the system's program, `say` on a Mac, PowerShell's speech
//! on Windows, and the first of `spd-say`, `espeak-ng` or `espeak` on
//! Linux. The words go in on standard input, never on the command line,
//! where another user of the computer could read them.
//!
//! One thing is said at a time. What is new cuts off what is being said,
//! so the voice never runs behind the market; only a safety notice is let
//! finish, and what came last is said after it.

use std::{
    io::Write as _,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::sound::find_on;

/// What the voice reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aloud {
    /// Nothing, until the user turns it on.
    #[default]
    Off,
    /// What shows a notice: orders, safety and the rest.
    Notices,
    /// Those, and what is only kept in the history: saved scans' matches.
    Everything,
}

impl Aloud {
    /// Every choice, in the order Settings lists them.
    pub const ALL: [Self; 3] = [Self::Off, Self::Notices, Self::Everything];
}

/// How often the voice is looked at while it speaks.
const LOOK: Duration = Duration::from_millis(100);

/// The longest one notice is spoken. Past it the program is taken to be stuck,
/// as one is that waits for a sound device the computer does not have.
const LIMIT: Duration = Duration::from_secs(25);

/// The program that speaks, and its arguments; the words follow on its
/// standard input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaker {
    /// The program.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<&'static str>,
}

/// The speaker for this platform found on `path`, if any.
#[must_use]
pub fn find_speaker(path: &std::ffi::OsStr) -> Option<Speaker> {
    let known: &[(&str, &[&'static str])] = if cfg!(target_os = "macos") {
        &[("say", &["-f", "-"])]
    } else if cfg!(target_os = "windows") {
        &[(
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::InputEncoding = [Text.Encoding]::UTF8; \
                 Add-Type -AssemblyName System.Speech; \
                 (New-Object System.Speech.Synthesis.SpeechSynthesizer)\
                 .Speak([Console]::In.ReadToEnd())",
            ],
        )]
    } else {
        // `spd-say` hands the words to the desktop's speech service and
        // waits; the service itself cuts off what it was saying.
        &[
            ("spd-say", &["--wait", "--pipe-mode"]),
            ("espeak-ng", &["--stdin"]),
            ("espeak", &["--stdin"]),
        ]
    };
    known.iter().find_map(|(name, args)| {
        find_on(path, name).map(|program| Speaker {
            program,
            args: args.to_vec(),
        })
    })
}

/// Something to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Say {
    /// The words.
    pub words: String,
    /// A safety notice: nothing else cuts it off.
    pub safety: bool,
    /// How long to wait first, for the notice's own sound to finish.
    pub after: Duration,
}

/// Whose turn it is: what to start now, given what is `speaking` and what
/// is `new`. What is not started waits in `next`.
fn turn(speaking: Option<&Say>, new: Say, next: &mut Option<Say>) -> Option<Say> {
    if speaking.is_some_and(|now| now.safety && !new.safety) {
        *next = Some(new);
        return None;
    }
    if new.safety {
        *next = None;
    }
    Some(new)
}

/// The computer's voice, working on a thread of its own so that no word
/// holds up a frame.
pub struct Voice {
    out: Sender<Say>,
}

impl Voice {
    /// The voice of this computer, if it has one.
    #[must_use]
    pub fn find() -> Option<Self> {
        let speaker = find_speaker(&std::env::var_os("PATH")?)?;
        crate::logbook::note(&format!("voice: {}", speaker.program.display()));
        Some(Self::with(speaker))
    }

    /// A voice that speaks through `speaker`.
    #[must_use]
    pub fn with(speaker: Speaker) -> Self {
        let (out, asked) = mpsc::channel();
        std::thread::spawn(move || run(&speaker, &asked, LIMIT));
        Self { out }
    }

    /// Says `say` in its turn, without waiting for it.
    pub fn say(&self, say: Say) {
        let _ = self.out.send(say);
    }
}

fn run(speaker: &Speaker, asked: &Receiver<Say>, limit: Duration) {
    let mut speaking: Option<(Say, Child, Instant)> = None;
    let mut next = None;
    loop {
        let heard = if speaking.is_some() {
            asked.recv_timeout(LOOK)
        } else {
            asked.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let start = match heard {
            Ok(new) => turn(speaking.as_ref().map(|(say, ..)| say), new, &mut next),
            Err(RecvTimeoutError::Timeout) => {
                let over = speaking.as_mut().is_none_or(|(_, child, since)| {
                    since.elapsed() > limit || !matches!(child.try_wait(), Ok(None))
                });
                if !over {
                    continue;
                }
                hush(&mut speaking);
                next.take()
            }
            // The desk closed: what is being said finishes by itself.
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let Some(say) = start else { continue };
        hush(&mut speaking);
        std::thread::sleep(say.after);
        speaking = speak(speaker, &say.words).map(|child| (say, child, Instant::now()));
    }
}

fn hush(speaking: &mut Option<(Say, Child, Instant)>) {
    if let Some((_, mut child, _)) = speaking.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn speak(speaker: &Speaker, words: &str) -> Option<Child> {
    let started = Command::new(&speaker.program)
        .args(&speaker.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(mut child) => {
            // Closed after the words, which is how the program knows the end.
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(words.as_bytes());
            }
            Some(child)
        }
        Err(e) => {
            crate::logbook::note(&format!(
                "voice: cannot start {} ({e})",
                speaker.program.display()
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(words: &str, safety: bool) -> Say {
        Say {
            words: words.to_owned(),
            safety,
            after: Duration::ZERO,
        }
    }

    #[::core::prelude::v1::test]
    fn the_newest_is_said_and_a_safety_notice_is_let_finish() {
        let (order, halt) = (say("order", false), say("halt", true));
        let mut next = None;
        assert_eq!(turn(None, order.clone(), &mut next), Some(order.clone()));
        let newer = say("newer", false);
        assert_eq!(
            turn(Some(&order), newer.clone(), &mut next),
            Some(newer.clone())
        );
        assert_eq!(
            turn(Some(&order), halt.clone(), &mut next),
            Some(halt.clone())
        );
        assert_eq!(turn(Some(&halt), order, &mut next), None);
        assert_eq!(turn(Some(&halt), newer.clone(), &mut next), None);
        assert_eq!(next, Some(newer), "only the last waits");
        let again = say("again", true);
        assert_eq!(turn(Some(&halt), again.clone(), &mut next), Some(again));
        assert_eq!(next, None);
    }

    #[cfg(unix)]
    #[::core::prelude::v1::test]
    fn a_stuck_program_does_not_silence_what_comes_after() {
        let dir = std::env::temp_dir().join(format!("flinttrade-stuck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let heard = dir.join("heard");
        let _ = std::fs::remove_file(&heard);
        let script: &'static str =
            Box::leak(format!("cat >> '{}'; exec sleep 600", heard.display()).into_boxed_str());
        let speaker = Speaker {
            program: "/bin/sh".into(),
            args: vec!["-c", script],
        };
        let (out, asked) = mpsc::channel();
        std::thread::spawn(move || run(&speaker, &asked, Duration::from_millis(300)));
        out.send(say("halt", true)).expect("sent");
        out.send(say(" order", false)).expect("sent");
        for _ in 0..100 {
            if std::fs::read_to_string(&heard).is_ok_and(|text| text == "halt order") {
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("heard {:?}", std::fs::read_to_string(&heard));
    }

    #[cfg(unix)]
    #[::core::prelude::v1::test]
    fn the_words_go_in_on_standard_input() {
        let dir = std::env::temp_dir().join(format!("flinttrade-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let heard = dir.join("heard");
        let _ = std::fs::remove_file(&heard);
        let script: &'static str =
            Box::leak(format!("cat >> '{}'", heard.display()).into_boxed_str());
        let voice = Voice::with(Speaker {
            program: "/bin/sh".into(),
            args: vec!["-c", script],
        });
        let words = "Buy 65 NIFTY; $(date) 'quoted'";
        voice.say(say(words, true));
        voice.say(say(" then this", false));
        let whole = format!("{words} then this");
        for _ in 0..100 {
            if std::fs::read_to_string(&heard).is_ok_and(|text| text == whole) {
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("heard {:?}", std::fs::read_to_string(&heard));
    }
}
