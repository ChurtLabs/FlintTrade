//! The live prices FlintTrade records, one folder a day.
//!
//! `<workspace>/recordings/<IST day>/` holds numbered parts. A part being
//! written is lines of comma-separated text (`000001.csv`): a crash or a
//! power cut can lose only its last, unfinished line. A finished part is
//! packed into a compressed Parquet file (`000001.parquet`), which any
//! Parquet reader opens, and its text is then removed. Packing writes under
//! another name and renames, so a part is always whole in one form or the
//! other.
//!
//! Beside the prices, a part records when each feed connected and closed,
//! when an instrument stopped being watched, and where FlintTrade itself was
//! not recording, so a gap is known to be a gap and is never read as a quiet
//! market.
//!
//! Prices are exact decimals to four places and times are milliseconds since
//! 1970 UTC. Nothing about the user or the account is written: only the
//! broker's name.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, BufWriter, Write as _};
use std::path::{Path, PathBuf};

use duckdb::types::Value;
use duckdb::{Connection, Row};
use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{DepthLevel, Detail, Greeks, InstrumentId, Quote};
use flinttrade_feed::price;
use flinttrade_store::files::{
    SAVING, create_private_folders, private_new_file, remove_if_there, save_whole, sync_folder,
};
use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

/// The folder in the workspace that holds the recorded days. A snapshot
/// leaves it out.
pub const RECORDINGS_DIR: &str = "recordings";

/// The depth levels a row holds.
pub const DEPTH_LEVELS: usize = 5;

const DAY: &[BorrowedFormatItem<'_>] = format_description!("[year]-[month]-[day]");
const WRITTEN: &str = "csv";
const PACKED: &str = "parquet";
const PACKING: &str = "packing";
/// An exchange's contract file in a day's folder: `contracts-NSE.json.gz`.
const LISTING: &str = "contracts-";
const LISTING_ENDING: &str = ".json.gz";

/// One of NSE's daily files on shares, kept in the folder of the day it was
/// made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NseList {
    /// Each share's price band: `nse-bands.csv`.
    Bands,
    /// The surveillance measures on each share: `nse-surveillance.csv`.
    Surveillance,
}

impl NseList {
    const ALL: [Self; 2] = [Self::Bands, Self::Surveillance];

    const fn file_name(self) -> &'static str {
        match self {
            Self::Bands => "nse-bands.csv",
            Self::Surveillance => "nse-surveillance.csv",
        }
    }
}

/// The columns before the depth levels, in order.
const COLUMNS: [(&str, &str); 19] = [
    ("kind", "VARCHAR"),
    ("broker", "VARCHAR"),
    ("feed", "UINTEGER"),
    ("received_ms", "BIGINT"),
    ("exchange", "VARCHAR"),
    ("token", "VARCHAR"),
    ("detail", "VARCHAR"),
    ("last_price", "DECIMAL(18,4)"),
    ("last_quantity", "UBIGINT"),
    ("traded_ms", "BIGINT"),
    ("previous_close", "DECIMAL(18,4)"),
    ("volume", "UBIGINT"),
    ("open_interest", "UBIGINT"),
    ("iv", "DOUBLE"),
    ("delta", "DOUBLE"),
    ("gamma", "DOUBLE"),
    ("theta", "DOUBLE"),
    ("vega", "DOUBLE"),
    ("depth_levels", "UTINYINT"),
];

/// The recordings could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum RecordingsError {
    /// A file system operation failed.
    #[error("{action} {path}: {source}")]
    Io {
        /// What was being done.
        action: &'static str,
        /// The path it was done to.
        path: String,
        /// The operating system's error.
        source: io::Error,
    },
    /// `DuckDB` could not pack or read a part.
    #[error("cannot read or pack a recorded part: {0}")]
    Duckdb(#[from] duckdb::Error),
    /// A packed part holds a value FlintTrade does not write.
    #[error("a recorded part holds an unreadable {0}")]
    Unreadable(&'static str),
    /// The broker's name cannot be written on a line.
    #[error("{0:?} is not a broker's name")]
    Broker(String),
}

type Result<T, E = RecordingsError> = std::result::Result<T, E>;

/// What happened on the feed.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The feed connected.
    Connected,
    /// The feed closed or was lost: its prices are missing from here to its
    /// next [`Event::Connected`].
    Lost,
    /// Prices may be missing on every feed between the line before this one
    /// and the line after it: FlintTrade was not running, was not recording,
    /// or could not keep up. Each run starts with one.
    Missed,
    /// The feed no longer carries this instrument.
    Unsubscribed(InstrumentId),
    /// An instrument's update.
    Quote {
        /// The update.
        quote: Quote,
        /// Whether it is the picture sent on subscribing, not a new trade.
        snapshot: bool,
    },
}

/// One recorded line.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    /// When FlintTrade received it, to the millisecond.
    pub at: IstDateTime,
    /// The broker it came from, such as `upstox`; empty for
    /// [`Event::Missed`].
    pub broker: String,
    /// Which of the run's feeds it came from, counted from 1, as two
    /// accounts have a feed each; 0 for [`Event::Missed`].
    pub feed: u32,
    /// What happened.
    pub event: Event,
}

/// A part after packing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedPart {
    /// The Parquet file.
    pub path: PathBuf,
    /// The lines it holds.
    pub rows: u64,
    /// The lines that could not be read and were left out.
    pub skipped: u64,
}

/// The recordings of one workspace.
#[derive(Debug, Clone)]
pub struct Recordings {
    root: PathBuf,
}

impl Recordings {
    /// The recordings of the workspace at `workspace`. Nothing is created
    /// until the first part.
    #[must_use]
    pub fn of_workspace(workspace: &Path) -> Self {
        Self {
            root: workspace.join(RECORDINGS_DIR),
        }
    }

    /// The folder that holds the days. The user may make it a link to a
    /// larger disk.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Start `day`'s next part.
    ///
    /// # Errors
    ///
    /// When its folder or file cannot be made.
    pub fn begin(&self, day: Date) -> Result<PartWriter> {
        let folder = self.day_folder(day);
        create_private_folders(&folder).map_err(io_at("cannot create", &folder))?;
        let last = parts(&folder)?.last().map_or(0, |part| part.number);
        let path = folder.join(format!("{:06}.{WRITTEN}", last + 1));
        let file = private_new_file(&path).map_err(io_at("cannot create", &path))?;
        Ok(PartWriter {
            path,
            file: BufWriter::new(file),
            line: String::new(),
            bytes: 0,
        })
    }

    /// The written parts that are not packed yet, oldest first. While
    /// nothing is recording, these are what an earlier run left.
    ///
    /// # Errors
    ///
    /// When a folder cannot be read.
    pub fn unpacked(&self) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for day in self.days()? {
            let parts = parts(&self.day_folder(day))?;
            found.extend(
                parts
                    .into_iter()
                    .filter(|part| part.form == Form::Written)
                    .map(|part| part.path),
            );
        }
        Ok(found)
    }

    /// Pack a finished part into Parquet and remove its text. A line that
    /// cannot be read, such as one a crash cut short, is left out and
    /// counted. A part with no readable line leaves nothing, and is `None`.
    ///
    /// # Errors
    ///
    /// When a file cannot be read or written; the text then stays.
    pub fn pack(&self, written: &Path) -> Result<Option<PackedPart>> {
        let path = written.with_extension(PACKED);
        let connection = connect()?;
        let lines = count_lines(written).map_err(io_at("cannot read", written))?;
        if !path.exists() {
            let packing = written.with_extension(PACKING);
            remove_if_there(&packing).map_err(io_at("cannot remove", &packing))?;
            // Made first, so that it is private from the start.
            private_new_file(&packing).map_err(io_at("cannot create", &packing))?;
            connection.execute_batch(&pack_sql(written, &packing))?;
            if count_rows(&connection, &packing)? == 0 {
                for unused in [&packing, written] {
                    fs::remove_file(unused).map_err(io_at("cannot remove", unused))?;
                }
                self.drop_empty_folder(written);
                return Ok(None);
            }
            sync(&packing).map_err(io_at("cannot save", &packing))?;
            fs::rename(&packing, &path).map_err(io_at("cannot save", &path))?;
            sync_folder(&path).map_err(io_at("cannot save", &path))?;
        }
        let rows = count_rows(&connection, &path)?;
        fs::remove_file(written).map_err(io_at("cannot remove", written))?;
        Ok(Some(PackedPart {
            path,
            rows,
            skipped: lines.saturating_sub(rows),
        }))
    }

    /// The days with a recording, oldest first.
    ///
    /// # Errors
    ///
    /// When a folder cannot be read.
    pub fn days(&self) -> Result<Vec<Date>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_at("cannot read", &self.root)(error)),
        };
        let mut days = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_at("cannot read", &self.root))?;
            let name = entry.file_name();
            let Some(day) = name.to_str().and_then(|name| Date::parse(name, DAY).ok()) else {
                continue;
            };
            let folder = entry
                .file_type()
                .map_err(io_at("cannot read", &entry.path()))?;
            if folder.is_dir() && !own_files(&entry.path())?.is_empty() {
                days.push(day);
            }
        }
        days.sort_unstable();
        Ok(days)
    }

    /// The disk space the recordings take, in bytes.
    ///
    /// # Errors
    ///
    /// When a folder cannot be read.
    pub fn bytes(&self) -> Result<u64> {
        self.days()?
            .into_iter()
            .try_fold(0, |sum, day| Ok(sum + self.day_bytes(day)?))
    }

    fn day_bytes(&self, day: Date) -> Result<u64> {
        Ok(own_files(&self.day_folder(day))?
            .iter()
            .map(|(_, bytes)| bytes)
            .sum())
    }

    /// Remove the oldest days until the recordings fit in `limit` bytes.
    /// `today` and later days always stay, so the recording can be over the
    /// limit by up to a day. Only FlintTrade's own files are removed.
    /// Returns the days removed.
    ///
    /// # Errors
    ///
    /// When a folder cannot be read or a part cannot be removed.
    pub fn trim(&self, limit: u64, today: Date) -> Result<Vec<Date>> {
        let mut total = self.bytes()?;
        let mut removed = Vec::new();
        for day in self.days()? {
            if total <= limit || day >= today {
                break;
            }
            let size = self.day_bytes(day)?;
            for (path, _) in own_files(&self.day_folder(day))? {
                remove_if_there(&path).map_err(io_at("cannot remove", &path))?;
            }
            // Stays when the user keeps something of their own in it.
            let _ = fs::remove_dir(self.day_folder(day));
            total = total.saturating_sub(size);
            removed.push(day);
        }
        Ok(removed)
    }

    /// Save the contract file `exchange` had on `day`, as it was downloaded,
    /// beside that day's prices. A token names a contract only while it
    /// lives, so without its own day's file a recording cannot be read
    /// years later. A later file for the day replaces the one there.
    ///
    /// # Errors
    ///
    /// When the disk refuses it; the one there before then stays.
    pub fn save_contracts(&self, day: Date, exchange: &str, packed: &[u8]) -> Result<()> {
        self.save_file(day, &format!("{LISTING}{exchange}{LISTING_ENDING}"), packed)
    }

    /// Save the `list` NSE made on `day`, as it was downloaded.
    ///
    /// # Errors
    ///
    /// When the disk refuses it; the one there before then stays.
    pub fn save_nse_list(&self, day: Date, list: NseList, file: &[u8]) -> Result<()> {
        self.save_file(day, list.file_name(), file)
    }

    fn save_file(&self, day: Date, name: &str, file: &[u8]) -> Result<()> {
        let folder = self.day_folder(day);
        create_private_folders(&folder).map_err(io_at("cannot create", &folder))?;
        let path = folder.join(name);
        save_whole(&path, file).map_err(io_at("cannot save", &path))
    }

    /// The last contract file saved for `exchange`, and its day.
    ///
    /// # Errors
    ///
    /// When it cannot be read.
    pub fn newest_contracts(&self, exchange: &str) -> Result<Option<(Date, Vec<u8>)>> {
        self.newest_file(&format!("{LISTING}{exchange}{LISTING_ENDING}"), Date::MAX)
    }

    /// The last `list` saved that NSE made before `before`, and its day.
    ///
    /// # Errors
    ///
    /// When it cannot be read.
    pub fn newest_nse_list(&self, list: NseList, before: Date) -> Result<Option<(Date, Vec<u8>)>> {
        self.newest_file(list.file_name(), before)
    }

    fn newest_file(&self, name: &str, before: Date) -> Result<Option<(Date, Vec<u8>)>> {
        for day in self.days()?.into_iter().rev().filter(|day| *day < before) {
            let path = self.day_folder(day).join(name);
            match fs::read(&path) {
                Ok(file) => return Ok(Some((day, file))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_at("cannot read", &path)(error)),
            }
        }
        Ok(None)
    }

    /// Read `day`'s packed parts in the order they were recorded, all of
    /// them or one instrument's, with every line that marks a gap.
    /// What is still being written is not read until it is packed.
    ///
    /// # Errors
    ///
    /// When a part cannot be read.
    pub fn replay(
        &self,
        day: Date,
        instrument: Option<&InstrumentId>,
        mut each: impl FnMut(Recorded),
    ) -> Result<()> {
        let folder = self.day_folder(day);
        let connection = connect()?;
        for part in parts(&folder)? {
            if part.form != Form::Packed {
                continue;
            }
            let wanted = instrument.map_or_else(String::new, |instrument| {
                format!(
                    " WHERE exchange IS NULL OR (exchange = {} AND token = {})",
                    literal(instrument.exchange().code()),
                    literal(instrument.token())
                )
            });
            let mut statement = connection.prepare(&format!(
                "SELECT * EXCLUDE (file_row_number) \
                 FROM read_parquet({}, file_row_number = true){wanted} \
                 ORDER BY file_row_number",
                file_literal(&part.path)
            ))?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                each(read_row(row)?);
            }
        }
        Ok(())
    }

    fn day_folder(&self, day: Date) -> PathBuf {
        let (year, month, day) = day.to_calendar_date();
        self.root
            .join(format!("{year:04}-{:02}-{day:02}", u8::from(month)))
    }

    /// Remove a day's folder that holds nothing.
    fn drop_empty_folder(&self, part: &Path) {
        if let Some(folder) = part.parent().filter(|f| f.parent() == Some(&self.root)) {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// A part being written.
#[derive(Debug)]
pub struct PartWriter {
    path: PathBuf,
    file: BufWriter<File>,
    line: String,
    bytes: u64,
}

impl PartWriter {
    /// Add one line. It reaches the file at the next
    /// [`flush`](Self::flush), or sooner.
    ///
    /// # Errors
    ///
    /// When the broker's name cannot be written, or the disk refuses it.
    pub fn write(&mut self, recorded: &Recorded) -> Result<()> {
        self.line.clear();
        write_line(&mut self.line, recorded)?;
        self.file
            .write_all(self.line.as_bytes())
            .map_err(io_at("cannot write", &self.path))?;
        self.bytes += self.line.len() as u64;
        Ok(())
    }

    /// Hand every line so far to the operating system, so that a crash of
    /// FlintTrade loses none of them.
    ///
    /// # Errors
    ///
    /// When the disk refuses them.
    pub fn flush(&mut self) -> Result<()> {
        self.file.flush().map_err(io_at("cannot write", &self.path))
    }

    /// The part's file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The bytes written so far.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Finish the part: every line is on the disk. Returns its path, for
    /// [`Recordings::pack`].
    ///
    /// # Errors
    ///
    /// When the disk refuses it.
    pub fn finish(mut self) -> Result<PathBuf> {
        self.flush()?;
        self.file
            .get_ref()
            .sync_all()
            .map_err(io_at("cannot save", &self.path))?;
        Ok(self.path)
    }
}

fn write_line(line: &mut String, recorded: &Recorded) -> Result<()> {
    let broker = &recorded.broker;
    let nameless = broker.is_empty() && recorded.event != Event::Missed;
    if nameless || broker.contains(|c: char| c == ',' || c.is_control()) {
        return Err(RecordingsError::Broker(broker.clone()));
    }
    let (kind, quote) = match &recorded.event {
        Event::Connected => ("connected", None),
        Event::Lost => ("lost", None),
        Event::Missed => ("missed", None),
        Event::Unsubscribed(_) => ("unsubscribed", None),
        Event::Quote {
            quote,
            snapshot: true,
        } => ("snapshot", Some(quote)),
        Event::Quote { quote, .. } => ("quote", Some(quote)),
    };
    line.push_str(kind);
    field(line, Some(broker));
    field(line, Some(recorded.feed));
    field(line, Some(recorded.at.unix_millis()));
    // An instrument's token never holds a comma or a line break.
    let instrument = match &recorded.event {
        Event::Quote { quote, .. } => Some(&quote.instrument),
        Event::Unsubscribed(instrument) => Some(instrument),
        _ => None,
    };
    field(line, instrument.map(|named| named.exchange().code()));
    field(line, instrument.map(InstrumentId::token));
    if let Some(quote) = quote {
        field(line, quote.detail.map(Detail::code));
        field(line, quote.last_price);
        field(line, quote.last_quantity);
        field(line, quote.last_traded_at.map(IstDateTime::unix_millis));
        field(line, quote.previous_close);
        field(line, quote.volume);
        field(line, quote.open_interest);
        field(line, quote.greeks.map(|g| g.iv));
        field(line, quote.greeks.map(|g| g.delta));
        field(line, quote.greeks.map(|g| g.gamma));
        field(line, quote.greeks.map(|g| g.theta));
        field(line, quote.greeks.map(|g| g.vega));
        field(line, Some(quote.depth.len().min(DEPTH_LEVELS)));
        for level in 0..DEPTH_LEVELS {
            let level = quote.depth.get(level);
            field(line, level.and_then(|l| l.bid_price));
            field(line, level.map(|l| l.bid_quantity));
            field(line, level.and_then(|l| l.ask_price));
            field(line, level.map(|l| l.ask_quantity));
        }
    } else {
        for _ in 6..COLUMNS.len() + DEPTH_LEVELS * 4 {
            line.push(',');
        }
    }
    line.push('\n');
    Ok(())
}

fn field(line: &mut String, value: Option<impl std::fmt::Display>) {
    line.push(',');
    if let Some(value) = value {
        // Writing to a String cannot fail.
        let _ = write!(line, "{value}");
    }
}

fn read_row(row: &Row<'_>) -> Result<Recorded> {
    let at = row
        .get::<_, Option<i64>>("received_ms")?
        .and_then(IstDateTime::from_unix_millis)
        .ok_or(RecordingsError::Unreadable("time"))?;
    let kind: String = row.get("kind")?;
    let event = match kind.as_str() {
        "connected" => Event::Connected,
        "lost" => Event::Lost,
        "missed" => Event::Missed,
        "unsubscribed" => Event::Unsubscribed(read_instrument(row)?),
        "quote" | "snapshot" => Event::Quote {
            quote: read_quote(row)?,
            snapshot: kind == "snapshot",
        },
        _ => return Err(RecordingsError::Unreadable("kind")),
    };
    Ok(Recorded {
        at,
        broker: row.get::<_, Option<String>>("broker")?.unwrap_or_default(),
        feed: row.get("feed")?,
        event,
    })
}

fn read_instrument(row: &Row<'_>) -> Result<InstrumentId> {
    let (exchange, token): (String, String) = (row.get("exchange")?, row.get("token")?);
    format!("{exchange}:{token}")
        .parse()
        .map_err(|_| RecordingsError::Unreadable("instrument"))
}

fn read_quote(row: &Row<'_>) -> Result<Quote> {
    let greeks = match (
        row.get("iv")?,
        row.get("delta")?,
        row.get("gamma")?,
        row.get("theta")?,
        row.get("vega")?,
    ) {
        (Some(iv), Some(delta), Some(gamma), Some(theta), Some(vega)) => Some(Greeks {
            iv,
            delta,
            gamma,
            theta,
            vega,
        }),
        _ => None,
    };
    let levels: u8 = row.get("depth_levels")?;
    let depth = (0..levels)
        .map(|level| {
            Ok(DepthLevel {
                bid_price: price_at(row, &depth_column("bid_price", level.into()))?,
                bid_quantity: row.get(depth_column("bid_quantity", level.into()).as_str())?,
                ask_price: price_at(row, &depth_column("ask_price", level.into()))?,
                ask_quantity: row.get(depth_column("ask_quantity", level.into()).as_str())?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Quote {
        instrument: read_instrument(row)?,
        detail: row
            .get::<_, Option<String>>("detail")?
            .and_then(|code| Detail::from_code(&code)),
        last_price: price_at(row, "last_price")?,
        last_quantity: row.get("last_quantity")?,
        last_traded_at: row
            .get::<_, Option<i64>>("traded_ms")?
            .and_then(IstDateTime::from_unix_millis),
        previous_close: price_at(row, "previous_close")?,
        volume: row.get("volume")?,
        open_interest: row.get("open_interest")?,
        greeks,
        depth,
    })
}

fn price_at(row: &Row<'_>, column: &str) -> Result<Option<Decimal>> {
    match row.get(column)? {
        Value::Null => Ok(None),
        Value::Decimal(value) => value
            .to_string()
            .parse()
            .map(price::tidy)
            .map_err(|_| RecordingsError::Unreadable("price")),
        _ => Err(RecordingsError::Unreadable("price")),
    }
}

fn depth_column(name: &str, level: usize) -> String {
    format!("{name}_{}", level + 1)
}

/// Every column and its type, in the order a line holds them.
fn columns() -> Vec<(String, &'static str)> {
    let mut all: Vec<_> = COLUMNS
        .iter()
        .map(|(name, kind)| ((*name).to_owned(), *kind))
        .collect();
    for level in 0..DEPTH_LEVELS {
        for (name, kind) in [
            ("bid_price", "DECIMAL(18,4)"),
            ("bid_quantity", "UBIGINT"),
            ("ask_price", "DECIMAL(18,4)"),
            ("ask_quantity", "UBIGINT"),
        ] {
            all.push((depth_column(name, level), kind));
        }
    }
    all
}

/// Text to Parquet, in the lines' own order. A line that does not fit the
/// columns, or has no kind or time, is left out.
fn pack_sql(written: &Path, packing: &Path) -> String {
    let columns: Vec<String> = columns()
        .iter()
        .map(|(name, kind)| format!("'{name}': '{kind}'"))
        .collect();
    format!(
        "COPY (SELECT * FROM read_csv({}, columns = {{{}}}, auto_detect = false, \
         header = false, delim = ',', quote = '', escape = '', nullstr = '', \
         ignore_errors = true) \
         WHERE kind IN ('connected', 'lost', 'missed', 'unsubscribed', 'quote', 'snapshot') \
         AND received_ms IS NOT NULL AND feed IS NOT NULL \
         AND (kind IN ('connected', 'lost', 'missed') OR token IS NOT NULL) \
         AND (depth_levels IS NOT NULL) = (kind IN ('quote', 'snapshot'))) \
         TO {} (FORMAT parquet, COMPRESSION zstd, USE_TMP_FILE false)",
        file_literal(written),
        columns.join(", "),
        literal(&packing.to_string_lossy()),
    )
}

/// `DuckDB` in memory, held to a small share of the computer: packing runs
/// beside trading.
fn connect() -> Result<Connection> {
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(
        "SET threads = 1; SET memory_limit = '512MB'; \
         SET autoinstall_known_extensions = false;",
    )?;
    Ok(connection)
}

fn count_rows(connection: &Connection, packed: &Path) -> Result<u64> {
    Ok(connection.query_row(
        &format!(
            "SELECT count(*) FROM read_parquet({})",
            file_literal(packed)
        ),
        [],
        |row| row.get(0),
    )?)
}

fn count_lines(path: &Path) -> io::Result<u64> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut lines = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(lines);
        }
        lines += 1;
    }
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A path for `DuckDB` to read, which would otherwise take `*`, `?` and `[`
/// in a folder's name as a pattern.
fn file_literal(path: &Path) -> String {
    let mut text = String::new();
    for c in path.to_string_lossy().chars() {
        if matches!(c, '*' | '?' | '[') {
            text.extend(['[', c, ']']);
        } else {
            text.push(c);
        }
    }
    literal(&text)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    Packed,
    Written,
    /// Left by a crash while packing: only counted and removed.
    Packing,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Part {
    number: u32,
    form: Form,
    path: PathBuf,
    bytes: u64,
}

/// FlintTrade's own files in a day's folder, in order.
fn parts(folder: &Path) -> Result<Vec<Part>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_at("cannot read", folder)(error)),
    };
    let mut parts = Vec::new();
    for entry in entries {
        let path = entry.map_err(io_at("cannot read", folder))?.path();
        let number = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| stem.len() == 6)
            .and_then(|stem| stem.parse().ok());
        let form = match path.extension().and_then(|ending| ending.to_str()) {
            Some(PACKED) => Form::Packed,
            Some(WRITTEN) => Form::Written,
            Some(PACKING) => Form::Packing,
            _ => continue,
        };
        let Some(number) = number else { continue };
        let bytes = match fs::symlink_metadata(&path) {
            Ok(found) if found.is_file() => found.len(),
            Ok(_) => continue,
            // Packed or removed while the folder was read.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(io_at("cannot read", &path)(error)),
        };
        parts.push(Part {
            number,
            form,
            path,
            bytes,
        });
    }
    parts.sort_unstable();
    Ok(parts)
}

/// Whether `name` is a contract file or one of NSE's lists, or one cut short.
fn is_list(name: &str) -> bool {
    let name = name.strip_suffix(SAVING).unwrap_or(name);
    NseList::ALL.iter().any(|list| list.file_name() == name)
        || name
            .strip_prefix(LISTING)
            .and_then(|rest| rest.strip_suffix(LISTING_ENDING))
            .is_some_and(|code| code.bytes().all(|b| b.is_ascii_uppercase()))
}

/// FlintTrade's own files in a day's folder, with their sizes: the parts,
/// the contract files and NSE's lists.
fn own_files(folder: &Path) -> Result<Vec<(PathBuf, u64)>> {
    let mut files: Vec<_> = parts(folder)?
        .into_iter()
        .map(|part| (part.path, part.bytes))
        .collect();
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(files),
        Err(error) => return Err(io_at("cannot read", folder)(error)),
    };
    for entry in entries {
        let entry = entry.map_err(io_at("cannot read", folder))?;
        if !entry.file_name().to_str().is_some_and(is_list) {
            continue;
        }
        match fs::symlink_metadata(entry.path()) {
            Ok(found) if found.is_file() => files.push((entry.path(), found.len())),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_at("cannot read", &entry.path())(error)),
        }
    }
    Ok(files)
}

fn sync(path: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).open(path)?.sync_all()
}

fn io_at(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> RecordingsError {
    let path = path.display().to_string();
    move |source| RecordingsError::Io {
        action,
        path,
        source,
    }
}
