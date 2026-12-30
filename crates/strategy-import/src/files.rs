//! Reads the files people have from other platforms into text.
//!
//! Only text is taken out. Compiled programs are refused and macros are
//! never read: a strategy its author closed stays closed.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::{Cursor, Read as _};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use crate::draft::Source;

/// The most that is unpacked of one file, in bytes.
const MOST_UNPACKED: u64 = 16 * 1024 * 1024;
/// The most files looked at in a zip.
const MOST_FILES: usize = 2_000;
/// The rows whose words are kept as headings.
const HEADING_ROWS: u32 = 20;

/// Why a file could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    /// It is a compiled program or a protected file. The user needs the
    /// source, or can describe the strategy in their own words.
    Compiled,
    /// It has no strategy source or formula in it.
    NoCode,
    /// It is too large.
    TooLarge,
    /// It is broken, or of a kind that is not known.
    Unreadable,
}

/// What a file held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its text, with `\n` at the end of each line.
    pub text: String,
    /// The platform, where the file shows it is one an AI drafts from.
    pub source: Option<Source>,
    /// What the user should know was left behind.
    pub notes: Vec<String>,
}

/// Reads the file `name`.
///
/// # Errors
///
/// [`FileError`].
pub fn read(name: &str, bytes: &[u8]) -> Result<Found, FileError> {
    if bytes.len() as u64 > MOST_UNPACKED {
        return Err(FileError::TooLarge);
    }
    let ending = ending(name);
    if matches!(&*ending, "ex4" | "ex5" | "eld" | "dll" | "exe") || bytes.starts_with(b"MZ") {
        return Err(FileError::Compiled);
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return unpacked(bytes);
    }
    let text = decoded(bytes).ok_or(FileError::Unreadable)?;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    Ok(Found {
        source: from_ending(&ending).or_else(|| Source::guess(&text)),
        text,
        notes: Vec::new(),
    })
}

fn ending(name: &str) -> String {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ending.to_ascii_lowercase()
}

fn from_ending(ending: &str) -> Option<Source> {
    match ending {
        "mq4" | "mq5" | "mqh" => Some(Source::MetaTrader),
        _ => None,
    }
}

/// Text in UTF-8, in UTF-16 with its mark, or in Windows' old Latin letters.
fn decoded(bytes: &[u8]) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| {
        let (pairs, []) = bytes[2..].as_chunks() else {
            return None;
        };
        let units = pairs.iter().map(|pair| of(*pair));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    let text = match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes)?,
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes)?,
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.trim_start_matches('\u{feff}').to_owned(),
            Err(_) => bytes.iter().copied().map(char::from).collect(),
        },
    };
    (!text.contains('\0')).then_some(text)
}

/// A zip with only so much still to unpack.
struct Zip<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    left: u64,
}

impl Zip<'_> {
    fn file(&mut self, name: &str) -> Result<Option<Vec<u8>>, FileError> {
        let file = match self.archive.by_name(name) {
            Ok(file) => file,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(FileError::Unreadable),
        };
        let mut bytes = Vec::new();
        file.take(self.left + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| FileError::Unreadable)?;
        self.left = self
            .left
            .checked_sub(bytes.len() as u64)
            .ok_or(FileError::TooLarge)?;
        Ok(Some(bytes))
    }

    fn text(&mut self, name: &str) -> Result<Option<String>, FileError> {
        let Some(bytes) = self.file(name)? else {
            return Ok(None);
        };
        decoded(&bytes).map(Some).ok_or(FileError::Unreadable)
    }
}

fn unpacked(bytes: &[u8]) -> Result<Found, FileError> {
    let archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| FileError::Unreadable)?;
    if archive.len() > MOST_FILES {
        return Err(FileError::TooLarge);
    }
    let names: Vec<String> = archive
        .file_names()
        .map(|name| name.map(Cow::into_owned))
        .collect::<Result<_, _>>()
        .map_err(|_| FileError::Unreadable)?;
    let mut zip = Zip {
        archive,
        left: MOST_UNPACKED,
    };
    if names.iter().any(|name| name == "xl/workbook.xml") {
        return workbook(&mut zip, &names);
    }
    let mut text = String::new();
    let mut source = None;
    for name in &names {
        let found = match &*ending(name) {
            "cs" => Source::NinjaTrader,
            "mq4" | "mq5" | "mqh" => Source::MetaTrader,
            _ => continue,
        };
        source = source.or(Some(found));
        let code = zip.text(name)?.unwrap_or_default().replace("\r\n", "\n");
        let _ = writeln!(text, "// {name}\n{}", code.trim_end());
    }
    if source.is_some() {
        return Ok(Found {
            text,
            source,
            notes: Vec::new(),
        });
    }
    let is_compiled = |name: &String| matches!(&*ending(name), "dll" | "ex4" | "ex5");
    Err(if names.iter().any(is_compiled) {
        FileError::Compiled
    } else {
        FileError::NoCode
    })
}

// ---------------------------------------------------------------------------
// Workbooks
// ---------------------------------------------------------------------------

/// One cell that is not empty.
#[derive(Debug, Default)]
struct Cell {
    column: String,
    row: u32,
    formula: Option<String>,
    /// The group of cells that share one formula.
    shared: Option<String>,
    /// Its value, unless a formula gives it.
    value: String,
    is_text: bool,
}

/// Writes a workbook's formulas as lines, each once for the cells below each
/// other that repeat it, with the headings and the numbers they point at.
/// The other numbers are left out: they are prices or the user's own.
fn workbook(zip: &mut Zip<'_>, names: &[String]) -> Result<Found, FileError> {
    let book = zip.text("xl/workbook.xml")?.unwrap_or_default();
    let links = zip.text("xl/_rels/workbook.xml.rels")?.unwrap_or_default();
    let strings = zip.text("xl/sharedStrings.xml")?.unwrap_or_default();
    let strings = shared_strings(&strings)?;
    let targets = targets(&links)?;
    let (sheets, defined) = sheets(&book)?;

    let mut read = Vec::new();
    for (name, link) in sheets {
        let Some(target) = targets.get(&link) else {
            continue;
        };
        let path = match target.strip_prefix('/') {
            Some(whole) => whole.to_owned(),
            None => format!("xl/{target}"),
        };
        if let Some(sheet) = zip.text(&path)? {
            read.push((name, cells(&sheet, &strings)?));
        }
    }
    let formulas = read.iter().flat_map(|(_, cells)| cells);
    let formulas: Vec<&str> = formulas
        .filter_map(|cell| cell.formula.as_deref())
        .collect();
    if formulas.is_empty() {
        return Err(FileError::NoCode);
    }
    let mut fixed = BTreeSet::new();
    for formula in formulas
        .into_iter()
        .chain(defined.iter().map(|(_, to)| to.as_str()))
    {
        by_reference(formula, |reference| {
            if reference.is_fixed {
                fixed.insert((reference.column.to_owned(), reference.row));
            }
            Cow::Borrowed(reference.text)
        });
    }

    let mut text = String::new();
    for (name, to) in &defined {
        let _ = writeln!(text, "Name {name} is {to}");
    }
    for (name, cells) in &read {
        let _ = writeln!(text, "Sheet \"{name}\"");
        for cell in cells.iter().filter(|cell| cell.formula.is_none()) {
            let Cell {
                column, row, value, ..
            } = cell;
            if cell.shared.is_some() || value.is_empty() {
                continue;
            }
            if cell.is_text && *row <= HEADING_ROWS {
                let _ = writeln!(text, "{column}{row} is \"{}\"", one_line(value));
            } else if fixed.contains(&(column.clone(), *row)) {
                let _ = writeln!(text, "{column}{row} is {}", one_line(value));
            }
        }
        for run in runs(cells) {
            let Run {
                column,
                first,
                last,
                formula,
                ..
            } = run;
            let _ = match last {
                last if last == first => writeln!(text, "{column}{first} = {formula}"),
                last => writeln!(text, "{column}{first} to {column}{last} = {formula}"),
            };
        }
    }
    let mut notes = Vec::new();
    if names.iter().any(|name| name.ends_with("vbaProject.bin")) {
        notes.push("This workbook has macros. They were not read, and never run.".to_owned());
    }
    Ok(Found {
        text,
        source: Some(Source::Excel),
        notes,
    })
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cells below each other with one formula.
struct Run {
    column: String,
    first: u32,
    last: u32,
    /// The first cell's.
    formula: String,
    /// What is the same in all: the formula with its rows counted from its
    /// own, or the group that shares it.
    pattern: String,
}

fn runs(cells: &[Cell]) -> Vec<Run> {
    let mut patterns: HashMap<&str, String> = HashMap::new();
    let mut open: BTreeMap<(usize, &str), Vec<Run>> = BTreeMap::new();
    for cell in cells {
        let pattern = match (&cell.formula, &cell.shared) {
            (Some(formula), group) => {
                let pattern = relative(formula, cell.row);
                if let Some(group) = group {
                    patterns.insert(group, pattern.clone());
                }
                pattern
            }
            (None, Some(group)) => match patterns.get(group.as_str()) {
                Some(pattern) => pattern.clone(),
                None => continue,
            },
            (None, None) => continue,
        };
        // Column AA stands after Z.
        let column = open.entry((cell.column.len(), &cell.column)).or_default();
        match column.last_mut() {
            Some(run) if run.last + 1 == cell.row && run.pattern == pattern => run.last = cell.row,
            _ => {
                if let Some(formula) = &cell.formula {
                    column.push(Run {
                        column: cell.column.clone(),
                        first: cell.row,
                        last: cell.row,
                        formula: one_line(formula),
                        pattern,
                    });
                } else {
                    // A shared formula that goes on after a gap.
                    column.push(Run {
                        column: cell.column.clone(),
                        first: cell.row,
                        last: cell.row,
                        formula: absolute(&pattern, cell.row),
                        pattern,
                    });
                }
            }
        }
    }
    open.into_values().flatten().collect()
}

/// A cell named in a formula.
struct Reference<'a> {
    text: &'a str,
    column: &'a str,
    row: u32,
    /// Whether it stays the same when the formula is copied.
    is_fixed: bool,
    row_is_fixed: bool,
}

/// `formula` with each cell it names changed by `to`.
fn by_reference<'a>(
    formula: &'a str,
    mut to: impl FnMut(&Reference<'a>) -> Cow<'a, str>,
) -> String {
    let mut out = String::with_capacity(formula.len());
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '$' | '_' | '.');
    let mut rest = formula;
    while !rest.is_empty() {
        if rest.starts_with('"') {
            let end = rest[1..].find('"').map_or(rest.len(), |at| at + 2);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        match reference(word).filter(|_| !after.starts_with(['(', '!'])) {
            Some(found) => out.push_str(&to(&found)),
            None => out.push_str(word),
        }
        let next = after.chars().next();
        out.extend(next.filter(|c| *c != '"'));
        rest = &after[next.filter(|c| *c != '"').map_or(0, char::len_utf8)..];
    }
    out
}

fn reference(word: &str) -> Option<Reference<'_>> {
    let (column_is_fixed, name) = match word.strip_prefix('$') {
        Some(name) => (true, name),
        None => (false, word),
    };
    let letters = name.find(|c: char| !c.is_ascii_alphabetic())?;
    let (column, row) = name.split_at(letters);
    let (row_is_fixed, row) = match row.strip_prefix('$') {
        Some(row) => (true, row),
        None => (false, row),
    };
    if !(1..=3).contains(&column.len()) || !row.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Reference {
        text: word,
        column,
        row: row.parse().ok()?,
        is_fixed: column_is_fixed && row_is_fixed,
        row_is_fixed,
    })
}

/// A formula with the rows it names counted from its own `row`, as `B{-1}`.
fn relative(formula: &str, row: u32) -> String {
    by_reference(formula, |found| {
        if found.row_is_fixed {
            return Cow::Borrowed(found.text);
        }
        let column = found.text.trim_end_matches(|c: char| c.is_ascii_digit());
        let away = i64::from(found.row) - i64::from(row);
        Cow::Owned(format!("{column}{{{away}}}"))
    })
}

/// The formula of `row` from its [`relative`] form.
fn absolute(pattern: &str, row: u32) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some((before, after)) = rest.split_once('{') {
        let whole = after
            .split_once('}')
            .and_then(|(away, after)| Some((away.parse::<i64>().ok()?, after)));
        out.push_str(before);
        if let Some((away, after)) = whole {
            let _ = write!(out, "{}", i64::from(row) + away);
            rest = after;
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// The workbook's XML
// ---------------------------------------------------------------------------

/// Reads `xml` part by part. Text comes with its `&amp;` and the like read.
fn walk(xml: &str, mut each: impl FnMut(Part<'_, '_>)) -> Result<(), FileError> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().map_err(|_| FileError::Unreadable)? {
            Event::Start(tag) => each(Part::Start(&tag)),
            Event::Empty(tag) => {
                each(Part::Start(&tag));
                each(Part::End(tag.local_name().as_ref()));
            }
            Event::End(tag) => each(Part::End(tag.local_name().as_ref())),
            Event::Text(text) => {
                each(Part::Text(
                    &text.decode().map_err(|_| FileError::Unreadable)?,
                ));
            }
            Event::CData(text) => {
                each(Part::Text(
                    &text.decode().map_err(|_| FileError::Unreadable)?,
                ));
            }
            Event::GeneralRef(name) => {
                if let Ok(Some(c)) = name.resolve_char_ref() {
                    each(Part::Text(c.encode_utf8(&mut [0; 4])));
                } else {
                    let name = name.decode().map_err(|_| FileError::Unreadable)?;
                    let known = quick_xml::escape::resolve_predefined_entity(&name);
                    each(Part::Text(known.ok_or(FileError::Unreadable)?));
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

enum Part<'a, 'b> {
    Start(&'a BytesStart<'b>),
    End(&'a [u8]),
    Text(&'a str),
}

fn input(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    let found = tag
        .attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name.as_bytes())?;
    let value = found.normalized_value(quick_xml::XmlVersion::Implicit1_0);
    value.ok().map(Cow::into_owned)
}

fn shared_strings(xml: &str) -> Result<Vec<String>, FileError> {
    let mut strings: Vec<String> = Vec::new();
    let mut in_text = false;
    walk(xml, |part| match part {
        Part::Start(tag) => match tag.local_name().as_ref() {
            b"si" => strings.push(String::new()),
            b"t" => in_text = true,
            _ => {}
        },
        Part::End(b"t") => in_text = false,
        Part::Text(text) if in_text => {
            if let Some(last) = strings.last_mut() {
                last.push_str(text);
            }
        }
        _ => {}
    })?;
    Ok(strings)
}

fn targets(xml: &str) -> Result<HashMap<String, String>, FileError> {
    let mut targets = HashMap::new();
    walk(xml, |part| {
        if let Part::Start(tag) = part
            && let (Some(id), Some(target)) = (input(tag, "Id"), input(tag, "Target"))
        {
            targets.insert(id, target);
        }
    })?;
    Ok(targets)
}

type Pairs = Vec<(String, String)>;

/// The sheets with their links, and the names given to cells.
fn sheets(xml: &str) -> Result<(Pairs, Pairs), FileError> {
    let (mut sheets, mut defined) = (Pairs::new(), Pairs::new());
    let mut in_name = false;
    walk(xml, |part| match part {
        Part::Start(tag) => match tag.local_name().as_ref() {
            b"sheet" => sheets.extend(input(tag, "name").zip(input(tag, "r:id"))),
            b"definedName" => {
                in_name = true;
                defined.push((input(tag, "name").unwrap_or_default(), String::new()));
            }
            _ => {}
        },
        Part::End(b"definedName") => in_name = false,
        Part::Text(text) if in_name => {
            if let Some((_, to)) = defined.last_mut() {
                to.push_str(text);
            }
        }
        _ => {}
    })?;
    // Excel's own, such as the print area.
    defined.retain(|(name, _)| !name.starts_with("_xlnm"));
    Ok((sheets, defined))
}

fn cells(xml: &str, strings: &[String]) -> Result<Vec<Cell>, FileError> {
    let mut cells: Vec<Cell> = Vec::new();
    let mut open: Option<Cell> = None;
    let mut kind = String::new();
    let (mut in_formula, mut in_value) = (false, false);
    walk(xml, |part| match part {
        Part::Start(tag) => match tag.local_name().as_ref() {
            b"c" => {
                let place = input(tag, "r").unwrap_or_default();
                let at = place
                    .find(|c: char| c.is_ascii_digit())
                    .unwrap_or(place.len());
                kind = input(tag, "t").unwrap_or_default();
                open = Some(Cell {
                    column: place[..at].to_owned(),
                    row: place[at..].parse().unwrap_or(0),
                    ..Cell::default()
                });
            }
            b"f" => {
                in_formula = true;
                if let Some(cell) = &mut open
                    && input(tag, "t").as_deref() == Some("shared")
                {
                    cell.shared = input(tag, "si");
                }
            }
            b"v" | b"t" => in_value = true,
            _ => {}
        },
        Part::End(b"f") => in_formula = false,
        Part::End(b"v" | b"t") => in_value = false,
        Part::End(b"c") => {
            let Some(mut cell) = open.take() else {
                return;
            };
            cell.is_text = matches!(&*kind, "s" | "str" | "inlineStr");
            if kind == "s" {
                let text = cell.value.trim().parse().ok();
                let text = text.and_then(|index: usize| strings.get(index));
                cell.value = text.cloned().unwrap_or_default();
            }
            let is_empty = cell.formula.is_none() && cell.shared.is_none() && cell.value.is_empty();
            if cell.row > 0 && !is_empty {
                cells.push(cell);
            }
        }
        Part::Text(text) => {
            if let Some(cell) = &mut open {
                if in_formula {
                    cell.formula.get_or_insert_default().push_str(text);
                } else if in_value {
                    cell.value.push_str(text);
                }
            }
        }
        Part::End(_) => {}
    })?;
    Ok(cells)
}
