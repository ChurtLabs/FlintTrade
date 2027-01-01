//! Whether a model fits on the user's computer.
//!
//! An estimate, from the computer's memory and the size in the model's name.
//! The time of one real answer, which the host takes before a model gets a
//! job, is what counts.

use serde::{Deserialize, Serialize};

/// What the computer has, in bytes. `None` for what could not be found out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Computer {
    /// The processor's name.
    pub processor: String,
    /// How many cores it has.
    pub cores: Option<u32>,
    /// Main memory.
    pub memory: Option<u64>,
    /// Free space on the disk the workspace is on.
    pub disk_free: Option<u64>,
    /// The graphics card with the most memory of its own.
    pub card: Option<Card>,
    /// Whether the graphics part shares the main memory, as on Apple's own
    /// processors.
    #[serde(default)]
    pub shared: bool,
}

/// A graphics card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    /// Its name.
    pub name: String,
    /// Its own memory.
    pub memory: u64,
}

/// How a model would run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Wholly on the graphics card.
    Well,
    /// Partly or wholly on the processor.
    Slowly,
    /// There is not enough memory.
    Not,
}

const GIB: u64 = 1 << 30;
/// Kept free for the screen and the system.
const CARD_SPARE: u64 = GIB;

/// Sizes of model the screen shows when it knows of none: what each needs,
/// for a model kept in four bits with room for a question.
pub const SIZES: [(&str, u64); 4] = [
    ("4B", 4 * GIB),
    ("9B", 7 * GIB),
    ("14B", 11 * GIB),
    ("35B", 23 * GIB),
];

impl Computer {
    /// How a model that needs `bytes` would run; `None` when the memory is
    /// not known.
    #[must_use]
    pub fn fit(&self, bytes: u64) -> Option<Fit> {
        let memory = self.memory?;
        // Half is left for the system and the app.
        let main = memory / 2;
        let card = match &self.card {
            Some(card) => card.memory.saturating_sub(CARD_SPARE),
            None if self.shared => memory / 3 * 2,
            None => 0,
        };
        Some(if bytes <= card {
            Fit::Well
        } else if bytes <= main.max(card) || (!self.shared && bytes <= main + card) {
            Fit::Slowly
        } else {
            Fit::Not
        })
    }

    /// Whether the smallest useful model does not run well, so that a cloud
    /// provider or the built-in models suit it better.
    #[must_use]
    pub fn is_weak(&self) -> bool {
        self.fit(SIZES[0].1) != Some(Fit::Well)
    }
}

/// The memory a model needs, from its name: `Qwen3.5-9B-Q4_K_M` has nine
/// billion numbers of four bits. Four bits are meant when the name has none,
/// as the programs that run models at home choose them. `None` when it names
/// no size.
#[must_use]
pub fn need(model: &str) -> Option<u64> {
    let name = model.to_ascii_lowercase();
    let parts: Vec<&str> = name
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .filter(|part| !part.is_empty())
        .collect();
    let billions = parts.iter().find_map(|part| {
        let number = part.strip_suffix('b')?;
        // A mixture of models is named as `8x7b`.
        let (times, number) = number.split_once('x').unwrap_or(("1", number));
        let size = times.parse::<f64>().ok()? * number.parse::<f64>().ok()?;
        (size > 0.0 && size < 5_000.0).then_some(size)
    })?;
    let bits = parts.iter().find_map(|part| match *part {
        "f16" | "fp16" | "bf16" => Some(16.0),
        "fp8" | "int8" | "8bit" => Some(8.0),
        "4bit" | "int4" | "awq" | "gptq" => Some(4.5),
        part => {
            let bits = part.strip_prefix("iq").or_else(|| part.strip_prefix('q'))?;
            let bits = bits.parse::<f64>().ok()?;
            // A little more than its name says: some parts keep more bits.
            (2.0..=8.0).contains(&bits).then_some(bits + 0.5)
        }
    });
    let bytes = billions * 1e9 * bits.unwrap_or(4.5) / 8.0;
    // And room for the question and the answer.
    let whole = bytes * 1.15 + 1e9;
    // Below 2^63 by the bounds above, and never negative.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(whole as u64)
}
