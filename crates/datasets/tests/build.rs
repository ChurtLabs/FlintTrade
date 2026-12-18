//! A trading dataset built from a candle table: the reader, the splits and
//! their purge gap, the manifest's pins and the Parquet round trip.

use std::fs;
use std::path::Path;

use duckdb::{Connection, params};
use flinttrade_datasets::{
    Candle, DatasetError, MANIFEST_FILE, Source, Spec, Split, SplitDates, build, read_candles,
    rows, verify,
};
use flinttrade_models::features::{
    Bar, FEATURE_NAMES, LabelRule, MarketData, WARM_UP, engineer_features, generate_labels,
};
use time::macros::{date, time};
use time::{Duration, PrimitiveDateTime};

/// The Python pipeline's table layout.
const DDL: &str = "CREATE TABLE ohlcv_15m (
    timestamp TIMESTAMP NOT NULL, symbol VARCHAR NOT NULL, exchange VARCHAR NOT NULL,
    open DOUBLE NOT NULL, high DOUBLE NOT NULL, low DOUBLE NOT NULL, close DOUBLE NOT NULL,
    volume BIGINT DEFAULT 0, oi BIGINT DEFAULT 0)";

const DAYS: i64 = 15;
const BARS_A_DAY: i64 = 20;

/// Fifteen weekdays of 15-minute bars from 10:00 IST, a seeded walk.
fn candles() -> Vec<Candle> {
    let mut state: u64 = 0x5eed_1234;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let mut price = 22_450.0_f64;
    let mut out = Vec::new();
    let mut day = date!(2026 - 03 - 02);
    for _ in 0..DAYS {
        while matches!(
            day.weekday(),
            time::Weekday::Saturday | time::Weekday::Sunday
        ) {
            day = day.next_day().expect("day");
        }
        for slot in 0..BARS_A_DAY {
            let at = PrimitiveDateTime::new(day, time!(10:00)) + Duration::minutes(15 * slot);
            let open = price;
            let close = (price * (1.0 + next() * 0.008) * 100.0).round() / 100.0;
            let high = open.max(close) + (next() + 0.5) * 6.0;
            let low = open.min(close) - (next() + 0.5) * 6.0;
            out.push(Candle {
                at,
                open,
                high: (high * 100.0).round() / 100.0,
                low: (low * 100.0).round() / 100.0,
                close,
                volume: 40_000 + ((next() + 0.5) * 20_000.0) as i64,
            });
            price = close;
        }
        day = day.next_day().expect("day");
    }
    out
}

fn source() -> Source {
    Source {
        table: "ohlcv_15m".into(),
        symbol: "NIFTY".into(),
        exchange: "NSE_INDEX".into(),
    }
}

fn spec() -> Spec {
    Spec {
        source: source(),
        labels: LabelRule {
            lookahead: 4,
            threshold_pct: 0.1,
            buy_threshold_pct: None,
            sell_threshold_pct: None,
        },
        splits: SplitDates {
            validation_from: date!(2026 - 03 - 13),
            test_from: date!(2026 - 03 - 18),
        },
    }
}

fn database(path: &Path, candles: &[Candle]) -> Connection {
    let connection = Connection::open(path).expect("duckdb");
    connection.execute_batch(DDL).expect("table");
    // Out of order, with a second instrument, so the reader has to sort and
    // filter.
    for candle in candles.iter().rev() {
        for (symbol, exchange) in [("NIFTY", "NSE_INDEX"), ("BANKNIFTY", "NSE_INDEX")] {
            connection
                .execute(
                    "INSERT INTO ohlcv_15m VALUES (?::TIMESTAMP, ?, ?, ?, ?, ?, ?, ?, 0)",
                    params![
                        candle.at.to_string(),
                        symbol,
                        exchange,
                        candle.open,
                        candle.high,
                        candle.low,
                        candle.close,
                        candle.volume
                    ],
                )
                .expect("insert");
        }
    }
    connection
}

#[test]
fn the_reader_takes_one_instrument_in_time_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let candles = candles();
    let connection = database(&dir.path().join("flint.duckdb"), &candles);
    let read = read_candles(&connection, &source()).expect("read");
    assert_eq!(read, candles);

    let mut other = source();
    other.table = "trades".into();
    assert!(matches!(
        read_candles(&connection, &other),
        Err(DatasetError::UnknownTable(_))
    ));
}

#[test]
fn rows_fall_in_their_dates_split_and_the_label_horizon_is_purged() {
    let candles = candles();
    let spec = spec();
    let rows = rows(&candles, &spec).expect("rows");
    let lookahead = spec.labels.lookahead;
    let split_of = |at: PrimitiveDateTime| Split::of(at.date(), spec.splits);

    let mut expected_purged = 0;
    let labelled = candles.len() - WARM_UP - lookahead;
    for bar in WARM_UP..WARM_UP + labelled {
        if split_of(candles[bar].at) != split_of(candles[bar + lookahead].at) {
            expected_purged += 1;
        }
    }
    // Each split edge loses exactly the lookahead's bars.
    assert_eq!(expected_purged, 2 * lookahead);
    assert_eq!(rows.purged, expected_purged);
    assert_eq!(
        rows.train.len() + rows.validation.len() + rows.test.len() + rows.purged,
        labelled
    );

    let index_of = |at| candles.iter().position(|c| c.at == at).expect("bar");
    for split in Split::ALL {
        let of = rows.of(split);
        assert!(!of.is_empty());
        assert!(of.windows(2).all(|pair| pair[0].at < pair[1].at));
        for row in of {
            assert_eq!(split_of(row.at), split);
            // The bar its label reads is in the same split.
            assert_eq!(split_of(candles[index_of(row.at) + lookahead].at), split);
        }
    }
    let last_train = rows.train.last().expect("train").at;
    assert!(last_train.date() < spec.splits.validation_from);
    assert!(rows.validation[0].at.date() >= spec.splits.validation_from);
    assert!(rows.test[0].at.date() >= spec.splits.test_from);

    // The rows are the trainer's own features and labels for those bars.
    let bars: Vec<Bar> = candles
        .iter()
        .map(|c| Bar {
            open: c.open,
            high: c.high,
            low: c.low,
            close: c.close,
            volume: c.volume as f64,
        })
        .collect();
    let features = engineer_features(&bars, MarketData::default()).expect("features");
    let closes: Vec<f64> = bars.iter().map(|b| b.close).collect();
    let labels = generate_labels(&closes, spec.labels).expect("labels");
    for row in rows.train.iter().chain(&rows.validation).chain(&rows.test) {
        let k = index_of(row.at) - WARM_UP;
        assert_eq!(row.features, features[k]);
        assert_eq!(row.label, labels[k]);
    }
}

#[test]
fn the_files_round_trip_and_hash_to_their_manifest() {
    let candles = candles();
    let spec = spec();
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("nifty-15m");
    let manifest = build(&candles, &spec, &out).expect("build");
    let rows = rows(&candles, &spec).expect("rows");

    assert_eq!(manifest.schema, 1);
    assert_eq!(manifest.bar_length, "15m");
    assert_eq!(manifest.bars, candles.len());
    assert_eq!(manifest.first_bar, "2026-03-02T10:00:00+05:30");
    assert_eq!(manifest.purged_rows, rows.purged);
    assert_eq!(manifest.features, FEATURE_NAMES);
    assert_eq!(manifest.labels.buy_threshold_pct, 0.1);
    assert_eq!(manifest.labels.sell_threshold_pct, -0.1);
    assert_eq!(manifest.splits[0].from, None);
    assert_eq!(manifest.splits[0].until.as_deref(), Some("2026-03-13"));
    assert_eq!(manifest.splits[1].from.as_deref(), Some("2026-03-13"));
    assert_eq!(manifest.splits[2].until, None);
    assert_eq!(verify(&out).expect("verify"), manifest);

    let connection = Connection::open_in_memory().expect("duckdb");
    for (split, file) in Split::ALL.into_iter().zip(&manifest.splits) {
        assert_eq!(file.name, split.name());
        assert_eq!(file.rows, rows.of(split).len());
        let path = out.join(&file.file);
        let mut statement = connection
            .prepare(&format!(
                "SELECT * EXCLUDE (timestamp), epoch_us(timestamp) FROM read_parquet('{}')",
                path.to_str().expect("utf-8")
            ))
            .expect("read back");
        let mut result = statement.query([]).expect("query");
        let columns = result
            .as_ref()
            .map(|statement| statement.column_names())
            .expect("columns");
        assert_eq!(columns[..19], manifest.columns[1..]);
        let mut read = Vec::new();
        while let Some(row) = result.next().expect("row") {
            let features: Vec<f64> = (0..18).map(|i| row.get(i).expect("feature")).collect();
            let label: u8 = row.get(18).expect("label");
            let micros: i64 = row.get(19).expect("time");
            read.push((micros, features, label));
        }
        let want: Vec<_> = rows
            .of(split)
            .iter()
            .map(|row| {
                (
                    (row.at.assume_utc().unix_timestamp_nanos() / 1_000) as i64,
                    row.features.to_vec(),
                    row.label.class(),
                )
            })
            .collect();
        assert_eq!(read, want, "{}", split.name());
    }

    // A changed file no longer verifies.
    let test = out.join("test.parquet");
    let mut bytes = fs::read(&test).expect("read");
    let last = bytes.len() - 9;
    bytes[last] ^= 1;
    fs::write(&test, bytes).expect("write");
    assert!(verify(&out).is_err());
}

#[test]
fn the_same_bars_build_byte_identical_files() {
    let candles = candles();
    let dir = tempfile::tempdir().expect("tempdir");
    let first = build(&candles, &spec(), &dir.path().join("a")).expect("a");
    let second = build(&candles, &spec(), &dir.path().join("b")).expect("b");
    assert_eq!(first, second);
    for name in [
        "train.parquet",
        "validation.parquet",
        "test.parquet",
        MANIFEST_FILE,
    ] {
        assert_eq!(
            fs::read(dir.path().join("a").join(name)).expect("a"),
            fs::read(dir.path().join("b").join(name)).expect("b"),
            "{name}"
        );
    }
}

#[test]
fn bad_input_is_refused() {
    let candles = candles();
    let mut swapped = spec();
    swapped.splits = SplitDates {
        validation_from: date!(2026 - 03 - 18),
        test_from: date!(2026 - 03 - 13),
    };
    assert!(matches!(
        rows(&candles, &swapped),
        Err(DatasetError::SplitDates)
    ));

    let mut late = spec();
    late.splits.test_from = date!(2026 - 04 - 30);
    assert!(matches!(
        rows(&candles, &late),
        Err(DatasetError::EmptySplit("test"))
    ));

    let mut repeated = candles.clone();
    repeated[40].at = repeated[39].at;
    assert!(matches!(
        rows(&repeated, &spec()),
        Err(DatasetError::NotInOrder { index: 40 })
    ));

    let mut zero = candles;
    zero[50].close = 0.0;
    assert!(matches!(
        rows(&zero, &spec()),
        Err(DatasetError::Feature(_))
    ));
}
