//! FlintTrade's trading datasets.
//!
//! A trading dataset is the signal model's training data for one instrument
//! and one bar length: the 18 features and the SELL, HOLD or BUY label of
//! each bar, made by the Python trainer's own rules as ported to
//! [`flinttrade_models::features`], split into training, validation and test
//! rows by fixed IST dates, and written as three Parquet files with a JSON
//! manifest. The manifest pins each file by its SHA-256, so whoever trains on
//! the dataset (the Studio engine or FlintTrade's own tabular runner) can
//! check it has exactly the rows that were built.
//!
//! - [`read_candles`] reads one instrument's bars from a market data table
//!   (`ohlcv_1m` to `ohlcv_1d`) through a DuckDB connection, such as
//!   `flinttrade_store::DuckDatabase::connection`.
//! - [`build`] turns the bars into rows, splits them and writes the files.
//! - [`train`] trains the signal model on a dataset's training rows with
//!   Perpetual, in Rust, and scores it on the validation and test rows;
//!   [`write_model`] writes the model file and its manifest, which pins the
//!   file by its SHA-256. The model still goes through evaluation and
//!   adoption before anything uses it.
//!
//! **Splits.** A bar belongs to the split its IST date falls in: training
//! before `validation_from`, validation from then until `test_from`, test
//! from `test_from` on. Each label looks `lookahead` bars ahead, so a row
//! whose label would read a bar in a later split is purged: no training
//! label sees a validation or test price, and no validation label sees a
//! test price. Features look only backwards, so they may use bars of an
//! earlier split.
//!
//! **Times.** The candle tables keep each bar's open as a naive IST wall
//! clock time, and so do the Parquet files; the manifest writes the first
//! and last bar with their +05:30 offset.
//!
//! **Numbers.** Prices come in as the tables keep them (DuckDB `DOUBLE`) and
//! only become features, which are ratios and indicator values: model inputs,
//! never money. The put-call ratio, max-pain distance and IV percentile
//! columns are zero until the option-chain history feeds them.
//!
//! **Determinism.** The same bars and the same spec give byte-identical
//! files: one DuckDB thread, rows in time order, no build time recorded.

use std::fs;
use std::path::{Path, PathBuf};

use duckdb::{Connection, params};
use flinttrade_models::features::{
    Bar, FEATURE_NAMES, FeatureError, Label, LabelRule, MarketData, WARM_UP, engineer_features,
    generate_labels,
};
use flinttrade_models::perpetual::{self, MANIFEST_SUFFIX, MODEL_SUFFIX};
use flinttrade_models::{ModelError, TrainConfig, TrainedModel};
use flinttrade_store::duck::OHLCV_TABLES;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use time::macros::{format_description, offset};
use time::{Date, OffsetDateTime, PrimitiveDateTime};

/// The manifest schema this crate writes.
pub const MANIFEST_SCHEMA: u32 = 1;

/// The manifest's file name in a dataset folder.
pub const MANIFEST_FILE: &str = "manifest.json";

/// The class names in label order: 0 SELL, 1 HOLD, 2 BUY.
pub const CLASSES: [&str; 3] = ["SELL", "HOLD", "BUY"];

/// What can stop a dataset from being read or built.
#[derive(Debug, Error)]
pub enum DatasetError {
    /// The table is not one of the market data tables.
    #[error("{0} is not a market data table")]
    UnknownTable(String),
    /// The bars are not in strictly increasing time order.
    #[error("bar {index} is not after the bar before it")]
    NotInOrder {
        /// The bar's index.
        index: usize,
    },
    /// The split dates are not in order.
    #[error("validation must start before the test split")]
    SplitDates,
    /// A split has no rows once purged.
    #[error("the {0} split has no rows")]
    EmptySplit(&'static str),
    /// The features or labels could not be made.
    #[error(transparent)]
    Feature(#[from] FeatureError),
    /// A path DuckDB cannot be given safely.
    #[error("the path {0} cannot hold a single quote and must be UTF-8")]
    Path(PathBuf),
    /// A bar time DuckDB returned that is out of range.
    #[error("bar time {0} is out of range")]
    Time(i64),
    /// DuckDB failed.
    #[error(transparent)]
    Duckdb(#[from] duckdb::Error),
    /// Writing a file failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The manifest could not be written.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The model could not be trained or scored.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// A model file name that is empty or names another folder.
    #[error("{0:?} is not a plain file name")]
    ModelName(String),
}

type Result<T, E = DatasetError> = std::result::Result<T, E>;

/// Which bars to read: one instrument in one market data table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// The table, one of `flinttrade_store::duck::OHLCV_TABLES`.
    pub table: String,
    /// The instrument's symbol.
    pub symbol: String,
    /// The instrument's exchange.
    pub exchange: String,
}

impl Source {
    /// The bar length the table holds, such as `5m` for `ohlcv_5m`.
    #[must_use]
    pub fn bar_length(&self) -> &str {
        self.table.strip_prefix("ohlcv_").unwrap_or(&self.table)
    }
}

/// One bar as the candle tables keep it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candle {
    /// The bar's open, as a naive IST wall clock time.
    pub at: PrimitiveDateTime,
    /// The open.
    pub open: f64,
    /// The high.
    pub high: f64,
    /// The low.
    pub low: f64,
    /// The close.
    pub close: f64,
    /// The traded volume.
    pub volume: i64,
}

impl Candle {
    /// The bar as the feature maths reads it.
    fn bar(&self) -> Bar {
        Bar {
            open: self.open,
            high: self.high,
            low: self.low,
            close: self.close,
            // Python's float(volume); exact below 2^53.
            #[allow(clippy::cast_precision_loss)]
            volume: self.volume as f64,
        }
    }
}

/// Read every bar of `source` in time order, as the Python pipeline's
/// `query_bars` does with no date range.
///
/// # Errors
///
/// When the table is not a market data table, or DuckDB fails.
pub fn read_candles(connection: &Connection, source: &Source) -> Result<Vec<Candle>> {
    let table = OHLCV_TABLES
        .iter()
        .find(|table| **table == source.table)
        .ok_or_else(|| DatasetError::UnknownTable(source.table.clone()))?;
    let mut statement = connection.prepare(&format!(
        "SELECT epoch_us(timestamp), open, high, low, close, COALESCE(volume, 0) \
         FROM {table} WHERE symbol = ? AND exchange = ? ORDER BY timestamp"
    ))?;
    let mut rows = statement.query(params![source.symbol, source.exchange])?;
    let mut candles = Vec::new();
    while let Some(row) = rows.next()? {
        let micros: i64 = row.get(0)?;
        candles.push(Candle {
            at: wall_clock(micros)?,
            open: row.get(1)?,
            high: row.get(2)?,
            low: row.get(3)?,
            close: row.get(4)?,
            volume: row.get(5)?,
        });
    }
    Ok(candles)
}

/// The naive wall clock time `micros` microseconds after 1970-01-01 00:00.
fn wall_clock(micros: i64) -> Result<PrimitiveDateTime> {
    let at = OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1_000)
        .map_err(|_| DatasetError::Time(micros))?;
    Ok(PrimitiveDateTime::new(at.date(), at.time()))
}

/// Microseconds from 1970-01-01 00:00 to the naive wall clock time `at`.
fn micros(at: PrimitiveDateTime) -> i64 {
    // In range for any date the time crate holds.
    #[allow(clippy::cast_possible_truncation)]
    let micros = (at.assume_utc().unix_timestamp_nanos() / 1_000) as i64;
    micros
}

/// The fixed IST dates that split a dataset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitDates {
    /// The first IST date of the validation split; earlier bars train.
    pub validation_from: Date,
    /// The first IST date of the test split.
    pub test_from: Date,
}

/// One of the three splits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Split {
    /// Bars before `validation_from`.
    Train,
    /// Bars from `validation_from` until `test_from`.
    Validation,
    /// Bars from `test_from` on.
    Test,
}

impl Split {
    /// The three splits in order.
    pub const ALL: [Self; 3] = [Self::Train, Self::Validation, Self::Test];

    /// The split's name, which is also its file's stem.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Train => "train",
            Self::Validation => "validation",
            Self::Test => "test",
        }
    }

    /// The split an IST date falls in.
    #[must_use]
    pub fn of(date: Date, dates: SplitDates) -> Self {
        if date < dates.validation_from {
            Self::Train
        } else if date < dates.test_from {
            Self::Validation
        } else {
            Self::Test
        }
    }
}

/// What to build: the bars' source, the label rule and the split dates.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// Where the bars came from; written to the manifest.
    pub source: Source,
    /// How each bar is labelled.
    pub labels: LabelRule,
    /// Where the splits fall.
    pub splits: SplitDates,
}

/// One labelled row: a bar's time, its features and its label.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The bar's open, naive IST.
    pub at: PrimitiveDateTime,
    /// The 18 features in [`FEATURE_NAMES`] order.
    pub features: [f64; 18],
    /// The label.
    pub label: Label,
}

/// The rows of each split, and how many were purged at the split edges.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows {
    /// Training rows, in time order.
    pub train: Vec<Row>,
    /// Validation rows, in time order.
    pub validation: Vec<Row>,
    /// Test rows, in time order.
    pub test: Vec<Row>,
    /// Rows dropped because their label reads a bar in a later split.
    pub purged: usize,
}

impl Rows {
    /// The rows of one split.
    #[must_use]
    pub fn of(&self, split: Split) -> &[Row] {
        match split {
            Split::Train => &self.train,
            Split::Validation => &self.validation,
            Split::Test => &self.test,
        }
    }
}

/// Turn `candles` into labelled rows and split them, without writing.
///
/// # Errors
///
/// When the bars are out of time order, the split dates are not in order,
/// the features or labels cannot be made, or a split is empty.
pub fn rows(candles: &[Candle], spec: &Spec) -> Result<Rows> {
    if spec.splits.validation_from >= spec.splits.test_from {
        return Err(DatasetError::SplitDates);
    }
    if let Some(index) = candles.windows(2).position(|pair| pair[1].at <= pair[0].at) {
        return Err(DatasetError::NotInOrder { index: index + 1 });
    }
    let bars: Vec<Bar> = candles.iter().map(Candle::bar).collect();
    let features = engineer_features(&bars, MarketData::default())?;
    let closes: Vec<f64> = bars.iter().map(|bar| bar.close).collect();
    let labels = generate_labels(&closes, spec.labels)?;

    let mut out = Rows {
        train: Vec::new(),
        validation: Vec::new(),
        test: Vec::new(),
        purged: 0,
    };
    // Feature row k and label k are both for bar WARM_UP + k.
    for (k, (features, label)) in features.iter().zip(&labels).enumerate() {
        let bar = WARM_UP + k;
        let split = Split::of(candles[bar].at.date(), spec.splits);
        let horizon = Split::of(candles[bar + spec.labels.lookahead].at.date(), spec.splits);
        if horizon != split {
            out.purged += 1;
            continue;
        }
        let row = Row {
            at: candles[bar].at,
            features: *features,
            label: *label,
        };
        match split {
            Split::Train => out.train.push(row),
            Split::Validation => out.validation.push(row),
            Split::Test => out.test.push(row),
        }
    }
    for split in Split::ALL {
        if out.of(split).is_empty() {
            return Err(DatasetError::EmptySplit(split.name()));
        }
    }
    Ok(out)
}

/// A dataset's manifest, written beside its Parquet files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// [`MANIFEST_SCHEMA`].
    pub schema: u32,
    /// Always `trading_dataset`.
    pub kind: String,
    /// Where the bars came from.
    pub source: Source,
    /// The bar length, such as `5m`.
    pub bar_length: String,
    /// The time zone of every bar time: `Asia/Kolkata`.
    pub time_zone: String,
    /// The first bar read, with its +05:30 offset.
    pub first_bar: String,
    /// The last bar read, with its +05:30 offset.
    pub last_bar: String,
    /// How many bars were read.
    pub bars: usize,
    /// The label rule.
    pub labels: LabelSpec,
    /// The feature columns, in order.
    pub features: Vec<String>,
    /// Every column of each Parquet file, in order.
    pub columns: Vec<String>,
    /// The three splits.
    pub splits: Vec<SplitFile>,
    /// Rows dropped at the split edges.
    pub purged_rows: usize,
}

/// The label rule as the manifest records it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelSpec {
    /// Bars ahead the return is measured over.
    pub lookahead: usize,
    /// The BUY threshold, in percent.
    pub buy_threshold_pct: f64,
    /// The SELL threshold, in percent (negative).
    pub sell_threshold_pct: f64,
    /// The class names in label order.
    pub classes: Vec<String>,
}

/// One split's file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitFile {
    /// `train`, `validation` or `test`.
    pub name: String,
    /// The first IST date it may hold (YYYY-MM-DD), or none for training.
    pub from: Option<String>,
    /// The first IST date it no longer holds (YYYY-MM-DD), or none for test.
    pub until: Option<String>,
    /// The Parquet file's name in the dataset folder.
    pub file: String,
    /// How many rows it holds.
    pub rows: usize,
    /// The file's SHA-256, lower-case hex.
    pub sha256: String,
}

/// Build the dataset of `candles` into the folder `out`: `train.parquet`,
/// `validation.parquet`, `test.parquet` and [`MANIFEST_FILE`]. The folder is
/// created if needed; files of the same names are replaced.
///
/// # Errors
///
/// As [`rows`], and when `out` holds a single quote or is not UTF-8, there
/// are no bars, or a file cannot be written.
pub fn build(candles: &[Candle], spec: &Spec, out: &Path) -> Result<Manifest> {
    let rows = rows(candles, spec)?;
    // rows() made rows, so there are bars.
    let (Some(first), Some(last)) = (candles.first(), candles.last()) else {
        return Err(DatasetError::EmptySplit(Split::Train.name()));
    };
    fs::create_dir_all(out)?;

    let connection = Connection::open_in_memory()?;
    connection.execute_batch(&format!(
        "SET threads = 1; SET preserve_insertion_order = true; \
         CREATE TABLE dataset_rows (split UTINYINT, bar_us BIGINT, {}, label UTINYINT)",
        FEATURE_NAMES
            .iter()
            .map(|name| format!("{name} DOUBLE"))
            .collect::<Vec<_>>()
            .join(", ")
    ))?;
    {
        let mut appender = connection.appender("dataset_rows")?;
        for (index, split) in Split::ALL.into_iter().enumerate() {
            for row in rows.of(split) {
                let mut values: Vec<duckdb::types::Value> = Vec::with_capacity(21);
                values.push(duckdb::types::Value::UTinyInt(
                    u8::try_from(index).unwrap_or_default(),
                ));
                values.push(duckdb::types::Value::BigInt(micros(row.at)));
                values.extend(
                    row.features
                        .iter()
                        .map(|v| duckdb::types::Value::Double(*v)),
                );
                values.push(duckdb::types::Value::UTinyInt(row.label.class()));
                appender.append_row(duckdb::appender_params_from_iter(values))?;
            }
        }
        appender.flush()?;
    }

    let columns = std::iter::once("timestamp")
        .chain(FEATURE_NAMES)
        .chain(std::iter::once("label"))
        .map(String::from)
        .collect::<Vec<_>>();
    let select = format!(
        "make_timestamp(bar_us) AS timestamp, {}, label",
        FEATURE_NAMES.join(", ")
    );
    let mut files = Vec::with_capacity(3);
    for (index, split) in Split::ALL.into_iter().enumerate() {
        let file = format!("{}.parquet", split.name());
        let path = out.join(&file);
        let quoted = parquet_path(&path)?;
        connection.execute(
            &format!(
                "COPY (SELECT {select} FROM dataset_rows WHERE split = {index} ORDER BY bar_us) \
                 TO '{quoted}' (FORMAT PARQUET)"
            ),
            [],
        )?;
        let bytes = fs::read(&path)?;
        let (from, until) = match split {
            Split::Train => (None, Some(spec.splits.validation_from)),
            Split::Validation => (
                Some(spec.splits.validation_from),
                Some(spec.splits.test_from),
            ),
            Split::Test => (Some(spec.splits.test_from), None),
        };
        files.push(SplitFile {
            name: split.name().into(),
            from: from.map(date_text),
            until: until.map(date_text),
            file,
            rows: rows.of(split).len(),
            sha256: hex(&Sha256::digest(&bytes)),
        });
    }

    let rule = spec.labels;
    let manifest = Manifest {
        schema: MANIFEST_SCHEMA,
        kind: "trading_dataset".into(),
        source: spec.source.clone(),
        bar_length: spec.source.bar_length().into(),
        time_zone: "Asia/Kolkata".into(),
        first_bar: ist_text(first.at)?,
        last_bar: ist_text(last.at)?,
        bars: candles.len(),
        labels: LabelSpec {
            lookahead: rule.lookahead,
            buy_threshold_pct: rule.buy_threshold_pct.unwrap_or(rule.threshold_pct),
            sell_threshold_pct: rule.sell_threshold_pct.unwrap_or(-rule.threshold_pct),
            classes: CLASSES.iter().map(|class| (*class).into()).collect(),
        },
        features: FEATURE_NAMES.iter().map(|name| (*name).into()).collect(),
        columns,
        splits: files,
        purged_rows: rows.purged,
    };
    let mut text = serde_json::to_string_pretty(&manifest)?;
    text.push('\n');
    fs::write(out.join(MANIFEST_FILE), text)?;
    Ok(manifest)
}

/// Check that the files in the dataset folder `folder` still hash to its
/// manifest's pins, and return the manifest.
///
/// # Errors
///
/// When the manifest cannot be read, or a file is missing or differs
/// (reported as an [`std::io::ErrorKind::InvalidData`] error naming it).
pub fn verify(folder: &Path) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_slice(&fs::read(folder.join(MANIFEST_FILE))?)?;
    for split in &manifest.splits {
        let bytes = fs::read(folder.join(&split.file))?;
        if hex(&Sha256::digest(&bytes)) != split.sha256 {
            return Err(DatasetError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} does not match the manifest", split.file),
            )));
        }
    }
    Ok(manifest)
}

/// A signal model trained on a dataset, with how often it picks the right
/// class in each split.
#[derive(Debug, Clone)]
pub struct Trained {
    /// The model text and its manifest.
    pub model: TrainedModel,
    /// The share of training rows it labels right.
    pub train_accuracy: f64,
    /// The share of validation rows it labels right.
    pub validation_accuracy: f64,
    /// The share of test rows it labels right.
    pub test_accuracy: f64,
}

/// Train the signal model called `name` on the training rows with
/// Perpetual, and score it on all three splits. The validation and test
/// rows are never trained on.
///
/// # Errors
///
/// When Perpetual cannot train on the rows, as [`ModelError`].
pub fn train(rows: &Rows, name: &str, config: &TrainConfig) -> Result<Trained> {
    let features: Vec<String> = FEATURE_NAMES.iter().map(|n| (*n).to_owned()).collect();
    let labels: Vec<String> = CLASSES.iter().map(|n| (*n).to_owned()).collect();
    let values: Vec<[f64; 18]> = rows.train.iter().map(|row| row.features).collect();
    let classes: Vec<usize> = rows
        .train
        .iter()
        .map(|row| usize::from(row.label.class()))
        .collect();
    let model = perpetual::train(name, &features, &labels, &values, &classes, config)?;
    let accuracy = |split: &[Row]| -> Result<f64> {
        let values: Vec<[f64; 18]> = split.iter().map(|row| row.features).collect();
        let scored = model.model().score(&values)?;
        let right = scored
            .iter()
            .zip(split)
            .filter(|(scored, row)| scored.best == usize::from(row.label.class()))
            .count();
        #[allow(clippy::cast_precision_loss)]
        Ok(if split.is_empty() {
            0.0
        } else {
            right as f64 / split.len() as f64
        })
    };
    Ok(Trained {
        train_accuracy: accuracy(&rows.train)?,
        validation_accuracy: accuracy(&rows.validation)?,
        test_accuracy: accuracy(&rows.test)?,
        model,
    })
}

/// Write `model` into `folder` as `<stem>.perpetual.json` and
/// `<stem>.manifest.json`, and return both paths. The old manifest goes
/// first and the new one lands last, each through a temporary file and a
/// rename, so no reader pairs a manifest with a model it does not pin.
///
/// # Errors
///
/// When `stem` is not a plain file name, or a file cannot be written.
pub fn write_model(model: &TrainedModel, folder: &Path, stem: &str) -> Result<(PathBuf, PathBuf)> {
    let plain = !stem.is_empty()
        && stem != "."
        && stem != ".."
        && !stem.contains(['/', '\\', '\0'])
        && !stem.starts_with('.');
    if !plain {
        return Err(DatasetError::ModelName(stem.to_owned()));
    }
    fs::create_dir_all(folder)?;
    let model_path = folder.join(format!("{stem}{MODEL_SUFFIX}"));
    let manifest_path = folder.join(format!("{stem}{MANIFEST_SUFFIX}"));
    match fs::remove_file(&manifest_path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    write_atomic(&model_path, model.model_json.as_bytes())?;
    write_atomic(&manifest_path, model.manifest.to_json()?.as_bytes())?;
    Ok((model_path, manifest_path))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DatasetError::Path(path.to_path_buf()))?;
    let temporary = path.with_file_name(format!(".{name}.tmp"));
    let written = (|| {
        let mut file = fs::File::create(&temporary)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(written?)
}

/// `at`, a naive IST time, as ISO 8601 text with its +05:30 offset.
fn ist_text(at: PrimitiveDateTime) -> Result<String> {
    at.assume_offset(offset!(+05:30))
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second][offset_hour sign:mandatory]:[offset_minute]"
        ))
        .map_err(|_| DatasetError::Time(micros(at)))
}

/// `date` as YYYY-MM-DD.
fn date_text(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

/// `path` as text DuckDB can take between single quotes.
fn parquet_path(path: &Path) -> Result<String> {
    match path.to_str() {
        Some(text) if !text.contains('\'') => Ok(text.to_owned()),
        _ => Err(DatasetError::Path(path.to_path_buf())),
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    #[test]
    fn a_date_falls_in_one_split() {
        let dates = SplitDates {
            validation_from: date!(2026 - 03 - 02),
            test_from: date!(2026 - 04 - 01),
        };
        assert_eq!(Split::of(date!(2026 - 03 - 01), dates), Split::Train);
        assert_eq!(Split::of(date!(2026 - 03 - 02), dates), Split::Validation);
        assert_eq!(Split::of(date!(2026 - 03 - 31), dates), Split::Validation);
        assert_eq!(Split::of(date!(2026 - 04 - 01), dates), Split::Test);
    }

    #[test]
    fn times_round_trip_through_microseconds_and_print_with_their_offset() {
        let at = datetime!(2026-03-02 10:20:00);
        assert_eq!(wall_clock(micros(at)).expect("time"), at);
        assert_eq!(ist_text(at).expect("text"), "2026-03-02T10:20:00+05:30");
    }

    #[test]
    fn the_bar_length_comes_from_the_table() {
        let source = Source {
            table: "ohlcv_15m".into(),
            symbol: "NIFTY".into(),
            exchange: "NSE_INDEX".into(),
        };
        assert_eq!(source.bar_length(), "15m");
    }

    #[test]
    fn quoted_paths_are_refused() {
        assert!(parquet_path(Path::new("/tmp/it's.parquet")).is_err());
    }
}
