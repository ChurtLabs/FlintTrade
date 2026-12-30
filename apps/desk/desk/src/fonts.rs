//! The typefaces the desk ships: Barlow for interface text and Geist Mono
//! for numbers.
//!
//! The font files sit in `assets/fonts` with their licence (`OFL.txt`) and
//! a list of where each came from (`FONTS.md`). They are built into the
//! binary and [`register`]ed with GPUI before the first window opens, so
//! the desk looks the same whether or not the computer has them installed.
//! The Appearance settings can switch either one to the system's own font.

use std::borrow::Cow;

use flinttrade_view::theme::type_faces;
use gpui_kit::App;

/// One embedded font file.
#[derive(Clone, Copy, Debug)]
pub struct Embedded {
    /// The file's name in `assets/fonts`.
    pub file: &'static str,
    /// The family name the file declares.
    pub family: &'static str,
    /// The weight the file declares (400 regular to 700 bold).
    pub weight: u16,
    /// The file's bytes.
    pub bytes: &'static [u8],
}

macro_rules! embedded {
    ($file:literal, $family:expr, $weight:literal) => {
        Embedded {
            file: $file,
            family: $family,
            weight: $weight,
            bytes: include_bytes!(concat!("../assets/fonts/", $file)),
        }
    };
}

/// Every font file the desk ships.
pub const EMBEDDED: [Embedded; 7] = [
    embedded!("Barlow-Regular.ttf", type_faces::BARLOW, 400),
    embedded!("Barlow-Medium.ttf", type_faces::BARLOW, 500),
    embedded!("Barlow-SemiBold.ttf", type_faces::BARLOW, 600),
    embedded!("Barlow-Bold.ttf", type_faces::BARLOW, 700),
    embedded!("GeistMono-Regular.ttf", type_faces::GEIST_MONO, 400),
    embedded!("GeistMono-Medium.ttf", type_faces::GEIST_MONO, 500),
    embedded!("GeistMono-Bold.ttf", type_faces::GEIST_MONO, 700),
];

/// The face that stands in for a missing one. GPUI ends the program when it
/// is asked for a family the computer lacks and none of its own second
/// choices ([`SECOND_CHOICES`]) is there either, which is how a Linux
/// computer with no fonts installed starts.
pub const STAND_IN: Embedded = embedded!("IBMPlexSans-Regular.ttf", "IBM Plex Sans", 400);

/// The families GPUI tries, in turn, for one the computer lacks. They are
/// GPUI's own list (its `TextSystem::new`): compare the two when GPUI is
/// updated.
pub const SECOND_CHOICES: [&str; 10] = [
    "Lilex",
    STAND_IN.family,
    "Helvetica",
    "Segoe UI",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];

/// Whether a computer with the font families `installed` has none of GPUI's
/// second choices, so [`STAND_IN`] is needed.
#[must_use]
pub fn needs_stand_in<S: AsRef<str>>(installed: &[S]) -> bool {
    !installed
        .iter()
        .any(|name| SECOND_CHOICES.contains(&name.as_ref()))
}

/// Registers [`STAND_IN`] where the computer needs it, and says whether it
/// did. Only Linux can be without every second choice: macOS and Windows
/// ship theirs, and listing their fonts is slow.
///
/// # Errors
///
/// The text system's error, as text, when it cannot take the font.
pub fn register_stand_in(cx: &App) -> Result<bool, String> {
    if !cfg!(target_os = "linux") || !needs_stand_in(&cx.text_system().all_font_names()) {
        return Ok(false);
    }
    cx.text_system()
        .add_fonts(vec![Cow::Borrowed(STAND_IN.bytes)])
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// Hands every embedded font to GPUI's text system. Call once, before the
/// first window opens; the look then names the families.
///
/// # Errors
///
/// The text system's error, as text, when it cannot take the fonts. The
/// desk then draws with the system's fonts.
pub fn register(cx: &App) -> Result<(), String> {
    cx.text_system()
        .add_fonts(EMBEDDED.iter().map(|f| Cow::Borrowed(f.bytes)).collect())
        .map_err(|e| e.to_string())
}

/// The total size of the embedded fonts, in bytes.
#[must_use]
pub fn total_bytes() -> usize {
    EMBEDDED.iter().map(|f| f.bytes.len()).sum()
}

/// One line for the log: each file with its family and weight, and the
/// total size.
#[must_use]
pub fn summary() -> String {
    let files: Vec<String> = EMBEDDED
        .iter()
        .map(|f| format!("{} {} ({})", f.family, f.weight, f.file))
        .collect();
    format!("{}; {} KB in all", files.join(", "), total_bytes() / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest as _, Sha256};
    use skrifa::{
        FontRef, MetadataProvider as _,
        instance::{LocationRef, Size},
        raw::TableProvider as _,
        string::StringId,
    };

    /// `FONTS.md`, whose table gives each file's SHA-256.
    const FONTS_MD: &str = include_str!("../assets/fonts/FONTS.md");
    /// The licence that ships with the files.
    const OFL: &str = include_str!("../assets/fonts/OFL.txt");

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The SHA-256 that `FONTS.md`'s table gives for `file`.
    fn listed_sha256(file: &str) -> Option<String> {
        let cell = format!("| `{file}` |");
        let row = FONTS_MD.lines().find(|line| line.starts_with(&cell))?;
        row.split('`')
            .map(str::trim)
            .find(|part| part.len() == 64 && part.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
    }

    #[::core::prelude::v1::test]
    fn a_computer_with_none_of_the_second_choices_gets_the_stand_in() {
        let none: [&str; 0] = [];
        assert!(needs_stand_in(&none));
        // What the desk itself registers is not one of them.
        assert!(needs_stand_in(&EMBEDDED.map(|f| f.family)));
        assert!(needs_stand_in(&["WenQuanYi Zen Hei", "FreeSans"]));
        for family in SECOND_CHOICES {
            assert!(!needs_stand_in(&["FreeSans", family]), "{family}");
        }
        assert!(!needs_stand_in(&[STAND_IN.family]));
    }

    /// Every file the desk embeds, the stand-in too.
    fn every_file() -> impl Iterator<Item = Embedded> {
        EMBEDDED.into_iter().chain([STAND_IN])
    }

    #[::core::prelude::v1::test]
    fn every_file_is_truetype_and_matches_fonts_md() {
        for f in every_file() {
            // A TrueType outline file starts 00 01 00 00; an OpenType one with
            // CFF outlines starts OTTO. GPUI takes either; WOFF and WOFF2 it
            // does not.
            let tag = f.bytes.get(..4).expect("header");
            assert!(
                tag == [0, 1, 0, 0] || tag == b"OTTO",
                "{}: not a TrueType or OpenType file",
                f.file
            );
            let sum = hex(&Sha256::digest(f.bytes));
            assert_eq!(
                listed_sha256(f.file).as_deref(),
                Some(sum.as_str()),
                "{}: SHA-256 differs from FONTS.md",
                f.file
            );
        }
        // Every row of FONTS.md's table is an embedded file.
        let rows = FONTS_MD
            .lines()
            .filter(|l| l.starts_with("| `") && l.contains(".ttf`"))
            .count();
        assert_eq!(rows, every_file().count());
        // Modest: well under 2 MB in all.
        assert!(total_bytes() < 2 * 1024 * 1024, "{}", total_bytes());
    }

    /// Loads the files into a font database, as GPUI's Linux text system
    /// does with `add_fonts`, and checks each one's family, weight and
    /// style, so the names the look asks for find these faces.
    #[::core::prelude::v1::test]
    fn the_text_system_reads_each_file_as_its_family_and_weight() {
        for f in every_file() {
            let mut db = fontdb::Database::new();
            db.load_font_data(f.bytes.to_vec());
            let faces: Vec<_> = db.faces().collect();
            assert_eq!(faces.len(), 1, "{}", f.file);
            let face = faces[0];
            assert_eq!(face.families[0].0, f.family, "{}", f.file);
            assert_eq!(face.weight.0, f.weight, "{}", f.file);
            assert_eq!(face.style, fontdb::Style::Normal, "{}", f.file);
            assert!(!face.monospaced || f.family == type_faces::GEIST_MONO);
        }
    }

    #[::core::prelude::v1::test]
    fn each_weight_the_desk_draws_finds_its_own_cut() {
        let mut db = fontdb::Database::new();
        for f in EMBEDDED {
            db.load_font_data(f.bytes.to_vec());
        }
        for f in EMBEDDED {
            let query = fontdb::Query {
                families: &[fontdb::Family::Name(f.family)],
                weight: fontdb::Weight(f.weight),
                ..fontdb::Query::default()
            };
            let id = db.query(&query).expect("a face");
            let face = db.face(id).expect("face");
            assert_eq!(face.weight.0, f.weight, "{} {}", f.family, f.weight);
        }
    }

    /// One name-table string of `f`, in English.
    fn name(f: &Embedded, id: StringId) -> String {
        let font = FontRef::new(f.bytes).expect(f.file);
        font.localized_strings(id)
            .english_or_first()
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    #[::core::prelude::v1::test]
    fn the_numbers_face_has_every_character_a_price_needs() {
        let geist = EMBEDDED
            .iter()
            .filter(|f| f.family == type_faces::GEIST_MONO);
        for f in geist {
            let font = FontRef::new(f.bytes).expect(f.file);
            assert_ne!(font.post().expect("post").is_fixed_pitch(), 0, "{}", f.file);
            let charmap = font.charmap();
            let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
            let width = |c: char| {
                let glyph = charmap.map(c);
                assert!(glyph.is_some(), "{}: {c:?}", f.file);
                glyph.and_then(|g| metrics.advance_width(g))
            };
            for c in "0123456789.,-+%₹ LCr".chars() {
                assert!(width(c).is_some(), "{}: {c:?}", f.file);
            }
            // Every digit is as wide as every other, so columns line up.
            assert!("0123456789".chars().all(|c| width(c) == width('0')));
        }
        // Barlow, the default, has them all too; its digits are asked for
        // at one width where they are drawn.
        for f in EMBEDDED.iter().filter(|f| f.family == type_faces::BARLOW) {
            let charmap = FontRef::new(f.bytes).expect(f.file).charmap();
            for c in "0123456789.,-+%₹ LCr".chars() {
                assert!(charmap.map(c).is_some(), "{}: {c:?}", f.file);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn the_log_line_names_every_file() {
        let line = summary();
        for f in EMBEDDED {
            assert!(line.contains(f.file), "{line}");
        }
        assert!(
            line.starts_with("Barlow 400 (Barlow-Regular.ttf), "),
            "{line}"
        );
        assert!(line.ends_with(" KB in all"), "{line}");
    }

    #[::core::prelude::v1::test]
    fn the_licence_names_every_family() {
        assert!(OFL.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(OFL.contains("Copyright 2017 The Barlow Project Authors"));
        assert!(OFL.contains("Copyright 2024 The Geist Project Authors"));
        assert!(OFL.contains("Copyright © 2017 IBM Corp. with Reserved Font Name"));
        // Each file's own copyright notice is in the licence file, and each
        // file says it is under the OFL.
        for f in every_file() {
            let notice = name(&f, StringId::COPYRIGHT_NOTICE);
            let holder = notice.split(" (").next().unwrap_or_default().trim();
            assert!(!holder.is_empty(), "{}", f.file);
            assert!(OFL.contains(holder), "{}: {holder}", f.file);
            let licence = name(&f, StringId::LICENSE_DESCRIPTION);
            assert!(
                licence.contains("SIL Open Font License, Version 1.1"),
                "{}: {licence}",
                f.file
            );
        }
    }
}
