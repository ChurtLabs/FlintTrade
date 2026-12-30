//! The desk's sounds, made in code from tone recipes, not recordings.
//!
//! Each [`Cue`] is a short recipe of sine tones, each with a pitch, a level,
//! a quick rise and an exponential fall, plus an optional breath of noise,
//! mixed, faded out and scaled to a set peak. [`render`] turns a recipe
//! into samples and [`wav`] into a 16-bit mono WAV file.
//!
//! The desk has no audio library. [`SystemPlayer`] writes each cue's WAV
//! once into a folder beside the layout file and asks the computer's own
//! player to play it: `afplay` on a Mac, PowerShell's `SoundPlayer` on
//! Windows, and the first of `paplay`, `pw-play` or `aplay` on Linux. When
//! none is found the desk is silent ([`Silent`]) and Settings says so.
//! Sounds can be turned off in Settings, except the safety alert while
//! Live is on ([`audible`]).

use std::{
    f64::consts::TAU,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use flinttrade_view::words::desk;

/// Samples per second.
pub const RATE: u32 = 44_100;

/// The desk's sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cue {
    /// A soft tap when the layout or a widget tab changes.
    Tab,
    /// A rising chime when the desk opens or unlocks.
    Start,
    /// Four rising notes when an order fills.
    OrderFilled,
    /// A low thud when an order is refused.
    OrderFailed,
    /// A bell, for a timer or an alert.
    Timer,
    /// Three falling two-note calls, for a safety notice: a kill switch, a
    /// tripped breaker, an order a safety check refused.
    Safety,
}

impl Cue {
    /// Every cue, in the order Settings lists them.
    pub const ALL: [Self; 6] = [
        Self::Tab,
        Self::Start,
        Self::OrderFilled,
        Self::OrderFailed,
        Self::Timer,
        Self::Safety,
    ];

    /// The cue's name in Settings.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tab => desk::SOUND_TAB,
            Self::Start => desk::SOUND_START,
            Self::OrderFilled => desk::SOUND_FILLED,
            Self::OrderFailed => desk::SOUND_FAILED,
            Self::Timer => desk::SOUND_TIMER,
            Self::Safety => desk::SOUND_SAFETY,
        }
    }

    /// The cue's file name.
    #[must_use]
    pub const fn file(self) -> &'static str {
        match self {
            Self::Tab => "tab.wav",
            Self::Start => "start.wav",
            Self::OrderFilled => "order-filled.wav",
            Self::OrderFailed => "order-refused.wav",
            Self::Timer => "timer.wav",
            Self::Safety => "safety.wav",
        }
    }
}

/// Whether the sounds switch may silence `cue` while `live_open` says
/// whether Live is on. The safety alert cannot be silenced while Live is
/// on: a missed kill-switch or limit notice can cost money. Live stays
/// locked on this desk, so today every cue can be.
#[must_use]
pub const fn mutable(cue: Cue, live_open: bool) -> bool {
    !(matches!(cue, Cue::Safety) && live_open)
}

/// Whether `cue` plays with the sounds switch `sounds_on` while
/// `live_open` says whether Live is on: always when the switch is on, and
/// otherwise only a cue that cannot be silenced.
#[must_use]
pub const fn audible(cue: Cue, sounds_on: bool, live_open: bool) -> bool {
    sounds_on || !mutable(cue, live_open)
}

/// One sine tone in a recipe. Times are in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// When it starts.
    pub at: f64,
    /// Its pitch, in hertz.
    pub hz: f64,
    /// Its level before the mix is scaled.
    pub gain: f64,
    /// How long it takes to rise to full level.
    pub attack: f64,
    /// The time constant of its fall after the rise.
    pub decay: f64,
}

/// A breath of noise in a recipe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noise {
    /// When it starts.
    pub at: f64,
    /// Its level.
    pub gain: f64,
    /// The time constant of its fall.
    pub decay: f64,
}

/// A sound, as a recipe.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    /// How long it lasts.
    pub length: f64,
    /// The tones.
    pub tones: Vec<Tone>,
    /// A breath of noise, if any.
    pub noise: Option<Noise>,
    /// The fade to silence: from when, to when.
    pub fade: (f64, f64),
    /// The loudest sample after scaling, from 0 to 1.
    pub peak: f64,
}

const fn tone(at: f64, hz: f64, gain: f64, attack: f64, decay: f64) -> Tone {
    Tone {
        at,
        hz,
        gain,
        attack,
        decay,
    }
}

/// A note with two quieter overtones, each fading sooner.
fn note(at: f64, hz: f64, gain: f64, decay: f64, attack: f64) -> [Tone; 3] {
    [
        tone(at, hz, gain, attack, decay),
        tone(at, hz * 2.0, gain * 0.3, attack, decay * 0.6),
        tone(at, hz * 3.0, gain * 0.1, attack, decay * 0.35),
    ]
}

/// The recipe for `cue`.
#[must_use]
pub fn recipe(cue: Cue) -> Recipe {
    match cue {
        // A short, low tap with two faint upper partials and a breath.
        Cue::Tab => Recipe {
            length: 0.085,
            tones: vec![
                tone(0.0, 193.0, 1.0, 0.011, 0.0043),
                tone(0.0, 580.0, 0.35, 0.011, 0.0043),
                tone(0.0, 620.0, 0.25, 0.011, 0.0043),
            ],
            noise: Some(Noise {
                at: 0.0,
                gain: 0.12,
                decay: 0.004,
            }),
            fade: (0.06, 0.085),
            peak: 0.114,
        },
        // A low hum under four rising notes.
        Cue::Start => {
            let mut tones = vec![
                tone(0.0, 196.0, 0.22, 0.25, 1.4),
                tone(0.135, 392.0, 0.08, 0.25, 1.2),
            ];
            for (at, hz, gain, decay) in [
                (0.135, 392.0, 0.42, 0.7),
                (0.45, 493.88, 0.46, 0.7),
                (0.8, 587.33, 0.5, 0.7),
                (1.25, 783.99, 0.7, 0.9),
            ] {
                tones.extend(note(at, hz, gain, decay, 0.006));
            }
            Recipe {
                length: 3.9,
                tones,
                noise: None,
                fade: (3.2, 3.66),
                peak: 0.363,
            }
        }
        // Four quick notes climbing an octave and a fifth.
        Cue::OrderFilled => Recipe {
            length: 0.6,
            tones: [
                (0.025, 220.0, 0.215),
                (0.08, 330.0, 0.28),
                (0.14, 440.0, 0.26),
                (0.19, 661.0, 0.213),
            ]
            .into_iter()
            .map(|(at, hz, gain)| tone(at, hz, gain, 0.004, 0.105))
            .collect(),
            noise: None,
            fade: (0.56, 0.6),
            peak: 0.365,
        },
        // A dull, low knock.
        Cue::OrderFailed => {
            let at = 0.112;
            Recipe {
                length: 0.45,
                tones: [
                    (147.0, 0.3, 0.075),
                    (100.0, 0.13, 0.11),
                    (257.0, 0.11, 0.06),
                    (409.0, 0.18, 0.025),
                    (825.0, 0.05, 0.015),
                ]
                .into_iter()
                .map(|(hz, gain, decay)| tone(at, hz, gain, 0.004, decay))
                .collect(),
                noise: None,
                fade: (at + 0.18, at + 0.22),
                peak: 0.582,
            }
        }
        // Two taps, then a struck bell with a long ring.
        Cue::Timer => {
            let mut tones: Vec<Tone> = [
                (8995.0, 0.02),
                (5488.0, 0.0153),
                (2832.0, 0.01),
                (1046.0, 0.0053),
            ]
            .into_iter()
            .map(|(hz, gain)| tone(0.0, hz, gain, 0.0005, 0.012))
            .collect();
            tones.extend(
                [(1568.0, 0.034), (1046.0, 0.0226)]
                    .into_iter()
                    .map(|(hz, gain)| tone(0.05, hz, gain, 0.0005, 0.02)),
            );
            let bell = 0.117;
            tones.push(tone(bell, 5616.0, 0.5, 0.0003, 0.0016));
            tones.extend(
                [
                    (2093.0, 0.084, 0.27),
                    (524.0, 0.038, 0.12),
                    (1568.0, 0.0135, 0.27),
                    (1046.0, 0.005, 0.27),
                ]
                .into_iter()
                .map(|(hz, gain, decay)| tone(bell, hz, gain, 0.0003, decay)),
            );
            Recipe {
                length: 1.45,
                tones,
                noise: None,
                fade: (1.3, 1.45),
                peak: 0.553,
            }
        }
        // Three calls of a high note falling a fourth, each a little
        // stronger: unlike any other cue, and loud enough to be noticed.
        Cue::Safety => {
            let mut tones = Vec::new();
            for (i, at) in [0.0, 0.34, 0.68].into_iter().enumerate() {
                let gain = 0.5 + 0.1 * i as f64;
                tones.extend(note(at, 988.0, gain, 0.085, 0.005));
                tones.extend(note(at + 0.13, 740.0, gain, 0.1, 0.005));
            }
            Recipe {
                length: 1.2,
                tones,
                noise: None,
                fade: (1.05, 1.15),
                peak: 0.6,
            }
        }
    }
}

/// A tone's level `t` seconds after it starts: a straight rise over the
/// attack, then an exponential fall.
fn envelope(t: f64, attack: f64, decay: f64) -> f64 {
    if t < 0.0 {
        return 0.0;
    }
    if attack > 0.0 && t < attack {
        return t / attack;
    }
    (-(t - attack) / decay.max(1e-6)).exp()
}

/// A fixed sequence of noise, the same on every run.
struct Hiss(u64);

impl Hiss {
    fn next(&mut self) -> f64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let bits = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        (bits as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    }
}

/// The recipe's samples at [`RATE`], from -1 to 1.
#[must_use]
pub fn render_recipe(recipe: &Recipe) -> Vec<f32> {
    let rate = f64::from(RATE);
    let count = (recipe.length * rate).round() as usize;
    let mut hiss = Hiss(0x9E37_79B9_7F4A_7C15);
    let (fade_from, fade_to) = recipe.fade;
    let mut mix: Vec<f64> = (0..count)
        .map(|n| {
            let t = n as f64 / rate;
            let mut v: f64 = recipe
                .tones
                .iter()
                .map(|tone| {
                    let local = t - tone.at;
                    tone.gain
                        * envelope(local, tone.attack, tone.decay)
                        * (TAU * tone.hz * local.max(0.0)).sin()
                })
                .sum();
            if let Some(noise) = recipe.noise {
                let local = t - noise.at;
                // A two-millisecond rise, so it starts from silence too.
                v += noise.gain * envelope(local, 0.002, noise.decay) * hiss.next();
            }
            // The fade, and silence after it.
            let fade = if t <= fade_from {
                1.0
            } else if t >= fade_to {
                0.0
            } else {
                1.0 - (t - fade_from) / (fade_to - fade_from)
            };
            v * fade
        })
        .collect();
    let loudest = mix.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    if loudest > 0.0 {
        let scale = recipe.peak / loudest;
        for v in &mut mix {
            *v *= scale;
        }
    }
    mix.into_iter().map(|v| v as f32).collect()
}

/// The cue's samples at [`RATE`], from -1 to 1.
#[must_use]
pub fn render(cue: Cue) -> Vec<f32> {
    render_recipe(&recipe(cue))
}

/// The samples as a 16-bit mono WAV file at [`RATE`].
#[must_use]
pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data_len = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (f64::from(*s).clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// How long the cue lasts.
#[must_use]
pub fn length(cue: Cue) -> std::time::Duration {
    std::time::Duration::from_secs_f64(recipe(cue).length)
}

/// Something that plays the desk's sounds.
pub trait SoundOut {
    /// Plays `cue` without waiting for it to finish.
    fn play(&self, cue: Cue);
    /// Whether sounds can be heard at all.
    fn available(&self) -> bool;
}

/// Plays nothing, where no player was found.
pub struct Silent;

impl SoundOut for Silent {
    fn play(&self, _: Cue) {}
    fn available(&self) -> bool {
        false
    }
}

/// The computer's own sound player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    /// The program.
    pub program: PathBuf,
    /// Its arguments before the file.
    pub args: Vec<String>,
    /// Whether the file goes inside a PowerShell command instead.
    pub powershell: bool,
}

/// Finds `name` on `path`, the way a shell would.
pub(crate) fn find_on(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// The player for this platform found on `path`, if any.
#[must_use]
pub fn find_player(path: &std::ffi::OsStr) -> Option<Player> {
    if cfg!(target_os = "macos") {
        return find_on(path, "afplay").map(|program| Player {
            program,
            args: Vec::new(),
            powershell: false,
        });
    }
    if cfg!(target_os = "windows") {
        return find_on(path, "powershell.exe").map(|program| Player {
            program,
            args: vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
            ],
            powershell: true,
        });
    }
    [("paplay", None), ("pw-play", None), ("aplay", Some("-q"))]
        .into_iter()
        .find_map(|(name, flag)| {
            find_on(path, name).map(|program| Player {
                program,
                args: flag.map(|f| vec![f.to_owned()]).unwrap_or_default(),
                powershell: false,
            })
        })
}

/// Plays the cues through the computer's own player, from WAV files the
/// desk writes beside its layout.
pub struct SystemPlayer {
    player: Player,
    dir: PathBuf,
}

impl SystemPlayer {
    /// A player writing its files into `dir`, if the computer has a player.
    #[must_use]
    pub fn find(dir: PathBuf) -> Option<Self> {
        let path = std::env::var_os("PATH")?;
        find_player(&path).map(|player| Self { player, dir })
    }

    /// The cue's file, written the first time it is needed.
    fn file(&self, cue: Cue) -> std::io::Result<PathBuf> {
        let file = self.dir.join(cue.file());
        if !file.is_file() {
            std::fs::create_dir_all(&self.dir)?;
            write_atomically(&file, &wav(&render(cue)))?;
        }
        Ok(file)
    }
}

fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

impl SoundOut for SystemPlayer {
    fn play(&self, cue: Cue) {
        let file = match self.file(cue) {
            Ok(f) => f,
            Err(e) => {
                crate::logbook::note(&format!("sound: cannot write {} ({e})", cue.file()));
                return;
            }
        };
        let mut command = Command::new(&self.player.program);
        command.args(&self.player.args);
        if self.player.powershell {
            let quoted = file.display().to_string().replace('\'', "''");
            command.arg(format!(
                "(New-Object Media.SoundPlayer '{quoted}').PlaySync()"
            ));
        } else {
            command.arg(&file);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match command.spawn() {
            // Reaped on its own thread, so a sound never holds up a frame.
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => crate::logbook::note(&format!(
                "sound: cannot start {} ({e})",
                self.player.program.display()
            )),
        }
    }

    fn available(&self) -> bool {
        true
    }
}

/// The best way to play sounds here: the computer's player, or silence.
#[must_use]
pub fn output(dir: PathBuf) -> Box<dyn SoundOut> {
    match SystemPlayer::find(dir) {
        Some(player) => {
            crate::logbook::note(&format!(
                "sound: playing through {}",
                player.player.program.display()
            ));
            Box::new(player)
        }
        None => {
            crate::logbook::note("sound: no player found; the desk is silent");
            Box::new(Silent)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn every_cue_renders_to_its_length_and_peak() {
        for cue in Cue::ALL {
            let r = recipe(cue);
            let samples = render(cue);
            assert_eq!(
                samples.len(),
                (r.length * f64::from(RATE)).round() as usize,
                "{cue:?}"
            );
            let loudest = samples.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
            assert!(
                (f64::from(loudest) - r.peak).abs() < 1e-4,
                "{cue:?} {loudest}"
            );
            // It starts from silence and fades back to it.
            assert!(samples[0].abs() < 1e-3, "{cue:?}");
            assert!(samples.last().expect("sample").abs() < 1e-6, "{cue:?}");
            assert!(samples.iter().all(|v| v.is_finite()));
            assert!(r.fade.0 < r.fade.1 && r.fade.1 <= r.length + 1e-9);
            assert!(!r.tones.is_empty());
        }
    }

    #[::core::prelude::v1::test]
    fn sounds_are_the_same_on_every_run_and_differ_from_each_other() {
        assert_eq!(render(Cue::Tab), render(Cue::Tab));
        let lengths: Vec<usize> = Cue::ALL.iter().map(|&c| render(c).len()).collect();
        assert!(
            lengths
                .iter()
                .enumerate()
                .all(|(i, a)| !lengths[i + 1..].contains(a))
        );
        let names: Vec<&str> = Cue::ALL.iter().map(|c| c.name()).collect();
        let files: Vec<&str> = Cue::ALL.iter().map(|c| c.file()).collect();
        for list in [&names, &files] {
            assert!(
                list.iter()
                    .enumerate()
                    .all(|(i, a)| !list[i + 1..].contains(a))
            );
        }
    }

    #[::core::prelude::v1::test]
    fn the_recipes_keep_their_shape() {
        // The order sound climbs: each note higher and later than the last.
        let filled = recipe(Cue::OrderFilled);
        assert!(
            filled
                .tones
                .windows(2)
                .all(|w| w[0].hz < w[1].hz && w[0].at < w[1].at)
        );
        // The refusal is low: its loudest tone sits under 200 Hz.
        let failed = recipe(Cue::OrderFailed);
        let loudest = failed
            .tones
            .iter()
            .fold(failed.tones[0], |a, &b| if b.gain > a.gain { b } else { a });
        assert!(loudest.hz < 200.0);
        // The start chime ends on its highest note.
        let start = recipe(Cue::Start);
        let last = start.tones.iter().map(|t| t.at).fold(0.0, f64::max);
        assert!((last - 1.25).abs() < 1e-9);
        // The safety alert calls three times, high then low each time.
        let safety = recipe(Cue::Safety);
        let calls: Vec<f64> = safety
            .tones
            .iter()
            .filter(|t| (t.hz - 988.0).abs() < 1e-9)
            .map(|t| t.at)
            .collect();
        assert_eq!(calls.len(), 3);
        assert!(
            safety
                .tones
                .iter()
                .filter(|t| t.hz < 900.0 && t.hz > 700.0)
                .all(|t| calls.iter().any(|c| (t.at - c - 0.13).abs() < 1e-9))
        );
        // Only the tab has a breath of noise.
        assert!(recipe(Cue::Tab).noise.is_some());
        assert!(Cue::ALL[1..].iter().all(|&c| recipe(c).noise.is_none()));
        // The envelope rises, peaks at the attack and falls.
        assert_eq!(envelope(-0.1, 0.01, 0.1), 0.0);
        assert!((envelope(0.005, 0.01, 0.1) - 0.5).abs() < 1e-12);
        assert!((envelope(0.01, 0.01, 0.1) - 1.0).abs() < 1e-12);
        assert!(envelope(0.2, 0.01, 0.1) < envelope(0.1, 0.01, 0.1));
    }

    #[::core::prelude::v1::test]
    fn a_tone_plays_at_its_pitch() {
        // One steady 440 Hz tone crosses zero 880 times a second.
        let r = Recipe {
            length: 1.0,
            tones: vec![tone(0.0, 440.0, 1.0, 0.0, 1e9)],
            noise: None,
            fade: (0.999, 1.0),
            peak: 0.5,
        };
        let samples = render_recipe(&r);
        let crossings = samples
            .windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count();
        assert!((878..=882).contains(&crossings), "{crossings}");
    }

    #[::core::prelude::v1::test]
    fn wav_files_are_16_bit_mono() {
        let bytes = wav(&[0.0, 1.0, -1.0, 2.0]);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().expect("4")),
            36 + 8
        );
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 1);
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 1);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().expect("4")),
            RATE
        );
        assert_eq!(u16::from_le_bytes([bytes[34], bytes[35]]), 16);
        assert_eq!(&bytes[36..40], b"data");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().expect("4")), 8);
        let sample = |i: usize| i16::from_le_bytes([bytes[44 + 2 * i], bytes[45 + 2 * i]]);
        assert_eq!(
            (sample(0), sample(1), sample(2), sample(3)),
            (0, i16::MAX, -i16::MAX, i16::MAX)
        );
        assert_eq!(
            wav(&render(Cue::Tab)).len(),
            44 + 2 * render(Cue::Tab).len()
        );
    }

    #[::core::prelude::v1::test]
    fn the_safety_alert_cannot_be_silenced_while_live_is_on() {
        // Live on: the switch silences everything but the safety alert.
        assert!(!mutable(Cue::Safety, true));
        assert!(audible(Cue::Safety, false, true));
        for cue in Cue::ALL.into_iter().filter(|&c| c != Cue::Safety) {
            assert!(mutable(cue, true), "{cue:?}");
            assert!(!audible(cue, false, true), "{cue:?}");
        }
        // Live off (Practice, or no mode): the switch silences every cue,
        // the safety alert included.
        for cue in Cue::ALL {
            assert!(mutable(cue, false), "{cue:?}");
            assert!(!audible(cue, false, false), "{cue:?}");
        }
        // With the switch on every cue plays, Live on or off.
        for live_open in [true, false] {
            assert!(Cue::ALL.into_iter().all(|c| audible(c, true, live_open)));
        }
        // Live stays locked on this desk, so the rule never holds a sound
        // on yet.
        const { assert!(!crate::LIVE_OPEN) };
    }

    #[::core::prelude::v1::test]
    fn no_player_means_silence() {
        assert_eq!(find_player(std::ffi::OsStr::new("")), None);
        let silent = Silent;
        silent.play(Cue::Start);
        assert!(!silent.available());
    }
}
