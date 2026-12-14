//! The DuckDB files of a workspace, opened, checked, read and written as the
//! Python stores that own them keep them, and the market data pipeline's
//! Parquet export and import.
//!
//! The Python owners open their files with a plain `duckdb.connect(path)` and
//! set nothing, so [`DuckDatabase::open`] does the same, on the same DuckDB
//! release (2.0.1). A file is refused unless its tables, columns, sequences
//! and indexes are exactly the catalogue's. As with the SQLite files, an
//! older layout is refused and left for its Python owner to upgrade.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use duckdb::types::Value;
use duckdb::{AccessMode, Config, Connection, params_from_iter};

use crate::databases::{
    DatabaseError, DuckdbColumn, DuckdbIndex, DuckdbSchema, DuckdbSequence, Engine, KnownDatabase,
    check_markers, identify,
};
use crate::lease::WorkspaceLease;

type Result<T, E = DatabaseError> = std::result::Result<T, E>;

/// The market data tables the Parquet export and import take, as the Python
/// pipeline's `VALID_TABLES` names them.
pub const OHLCV_TABLES: [&str; 5] = ["ohlcv_15m", "ohlcv_1d", "ohlcv_1h", "ohlcv_1m", "ohlcv_5m"];

/// The columns a Parquet export holds, in order: the ohlcv tables' columns.
const OHLCV_COLUMNS: &str = "timestamp, symbol, exchange, open, high, low, close, volume, oi";

/// One row of a DuckDB table: each column and its value, in table order.
#[derive(Debug, Clone, PartialEq)]
pub struct DuckdbRow {
    /// Each column and its value.
    pub cells: Vec<(String, Value)>,
}

/// Which rows a Parquet export takes: all of them, or those of one symbol,
/// one exchange or both.
#[derive(Debug, Clone, Copy, Default)]
pub struct ParquetFilter<'a> {
    /// Only this symbol.
    pub symbol: Option<&'a str>,
    /// Only this exchange.
    pub exchange: Option<&'a str>,
}

/// A DuckDB database of the workspace, opened as its owner opens it.
pub struct DuckDatabase {
    connection: Connection,
    known: &'static KnownDatabase,
    relative: String,
    read_only: bool,
}

impl fmt::Debug for DuckDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DuckDatabase")
            .field("path", &self.relative)
            .field("owner", &self.known.owner)
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

impl DuckDatabase {
    /// Open the existing DuckDB file at `relative` in the leased workspace
    /// for reading and writing, as its owner does, after checking its schema
    /// against the catalogue. Nothing is created, and a file whose schema
    /// differs is closed unchanged.
    ///
    /// # Errors
    ///
    /// When the path is not in the catalogue, names a SQLite file or a file
    /// that does not exist, a marker is missing, the schema differs, or
    /// DuckDB cannot open it.
    pub fn open(lease: &WorkspaceLease, relative: &str) -> Result<Self> {
        Self::open_at(lease.workspace().root(), relative, false)
    }

    /// [`DuckDatabase::open`] read-only, so that nothing in the file or its
    /// write-ahead log changes: for checking a workspace and for exports.
    ///
    /// # Errors
    ///
    /// As [`DuckDatabase::open`].
    pub fn open_read_only(lease: &WorkspaceLease, relative: &str) -> Result<Self> {
        Self::open_at(lease.workspace().root(), relative, true)
    }

    fn open_at(root: &Path, relative: &str, read_only: bool) -> Result<Self> {
        let known = identify(relative).ok_or_else(|| DatabaseError::Unknown(relative.into()))?;
        if known.engine != Engine::Duckdb {
            return Err(DatabaseError::NotDuckdb(relative.into()));
        }
        let path = root.join(relative);
        if !path.is_file() {
            return Err(DatabaseError::Missing(relative.into()));
        }
        check_markers(root, relative, known)?;
        let mode = if read_only {
            AccessMode::ReadOnly
        } else {
            AccessMode::ReadWrite
        };
        let connection = Connection::open_with_flags(&path, Config::default().access_mode(mode)?)?;
        let database = Self {
            connection,
            known,
            relative: relative.into(),
            read_only,
        };
        let differences = database.differences()?;
        if !differences.is_empty() {
            return Err(DatabaseError::Schema {
                path: relative.into(),
                differences,
            });
        }
        Ok(database)
    }

    /// The catalogue entry this database was opened as.
    #[must_use]
    pub fn known(&self) -> &'static KnownDatabase {
        self.known
    }

    /// The open connection, for callers that read or write with SQL.
    #[must_use]
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// How this database's schema differs from the catalogue's; empty when
    /// it matches exactly.
    ///
    /// # Errors
    ///
    /// When DuckDB cannot read the schema.
    pub fn differences(&self) -> Result<Vec<String>> {
        Ok(differences(&schema(&self.connection)?, &self.known.duckdb))
    }

    /// The names of the tables, ordered by name.
    ///
    /// # Errors
    ///
    /// When DuckDB fails.
    pub fn tables(&self) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT table_name FROM duckdb_tables() \
             WHERE database_name = current_database() AND NOT internal AND NOT temporary \
             ORDER BY table_name",
        )?;
        let names = statement
            .query_map([], |row| row.get(0))?
            .collect::<duckdb::Result<Vec<String>>>()?;
        Ok(names)
    }

    /// Every row of `table`, ordered by all its columns so that two copies of
    /// a table read the same.
    ///
    /// # Errors
    ///
    /// When the table does not exist or DuckDB fails.
    pub fn rows(&self, table: &str) -> Result<Vec<DuckdbRow>> {
        read_rows(&self.connection, &quote(table))
    }

    /// The number of rows in `table`.
    ///
    /// # Errors
    ///
    /// When the table does not exist or DuckDB fails.
    pub fn count(&self, table: &str) -> Result<u64> {
        count(&self.connection, &quote(table))
    }

    /// Insert one row into `table`. The table's defaults and constraints
    /// apply to the columns the row leaves out.
    ///
    /// # Errors
    ///
    /// When a column does not exist, a constraint refuses the row, or DuckDB
    /// fails.
    pub fn insert(&self, table: &str, row: &DuckdbRow) -> Result<()> {
        let columns: Vec<String> = row.cells.iter().map(|(name, _)| quote(name)).collect();
        let placeholders = vec!["?"; columns.len()].join(", ");
        self.connection.execute(
            &format!(
                "INSERT INTO {} ({}) VALUES ({placeholders})",
                quote(table),
                columns.join(", ")
            ),
            params_from_iter(row.cells.iter().map(|(_, value)| value)),
        )?;
        Ok(())
    }

    /// Write a new DuckDB file at `target`, which must not exist, holding
    /// this one's tables, rows, sequences (at their current values), indexes
    /// and views, by DuckDB's own `COPY FROM DATABASE`. Needs the database
    /// open for writing, since the copy is attached to this connection.
    ///
    /// # Errors
    ///
    /// When `target` exists, the database is open read-only, or DuckDB
    /// fails; a partly written target is removed.
    pub fn rebuild_into(&self, target: &Path) -> Result<()> {
        if target.exists() {
            return Err(DatabaseError::Exists(target.display().to_string()));
        }
        if self.read_only {
            return Err(DatabaseError::ReadOnly(self.relative.clone()));
        }
        let source: String = self
            .connection
            .query_row("SELECT current_database()", [], |row| row.get(0))?;
        let copied = self.connection.execute_batch(&format!(
            "ATTACH {} AS flinttrade_rebuild; \
                 COPY FROM DATABASE {} TO flinttrade_rebuild; \
                 DETACH flinttrade_rebuild;",
            literal(&target.to_string_lossy()),
            quote(&source)
        ));
        if let Err(error) = copied {
            // Detaching can fail only when attaching did; neither leaves the
            // source changed.
            let _ = self
                .connection
                .execute_batch("DETACH DATABASE IF EXISTS flinttrade_rebuild");
            for leftover in [target.to_path_buf(), target.with_extension("duckdb.wal")] {
                let _ = fs::remove_file(leftover);
            }
            return Err(error.into());
        }
        Ok(())
    }

    /// Write the rows of `table`, one of the [`OHLCV_TABLES`], to a Parquet
    /// file at `output`, ordered by time, exactly as the Python pipeline's
    /// `export_parquet` does: its nine columns, optionally one symbol or
    /// exchange. The folder is made when missing and an existing file is
    /// replaced. Returns the rows written.
    ///
    /// # Errors
    ///
    /// When `table` is not an ohlcv table, `output` holds a single quote, or
    /// DuckDB fails.
    pub fn export_parquet(
        &self,
        table: &str,
        output: &Path,
        filter: ParquetFilter<'_>,
    ) -> Result<u64> {
        let table = ohlcv_table(table)?;
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)?;
        }
        let output = parquet_path(output)?;
        let mut query = format!("SELECT {OHLCV_COLUMNS} FROM {table}");
        let mut conditions = Vec::new();
        let mut params = Vec::new();
        if let Some(symbol) = filter.symbol.filter(|symbol| !symbol.is_empty()) {
            conditions.push("symbol = ?");
            params.push(symbol);
        }
        if let Some(exchange) = filter.exchange.filter(|exchange| !exchange.is_empty()) {
            conditions.push("exchange = ?");
            params.push(exchange);
        }
        if !conditions.is_empty() {
            query.push_str(" WHERE ");
            query.push_str(&conditions.join(" AND "));
        }
        query.push_str(" ORDER BY timestamp");
        let written = self.connection.execute(
            &format!("COPY ({query}) TO '{output}' (FORMAT PARQUET)"),
            params_from_iter(params),
        )?;
        Ok(u64::try_from(written).unwrap_or_default())
    }

    /// Add the rows of the Parquet file at `path` to `table`, one of the
    /// [`OHLCV_TABLES`], exactly as the Python pipeline's `import_parquet`
    /// does, and return how many rows the table gained.
    ///
    /// # Errors
    ///
    /// When `table` is not an ohlcv table, the file is not Parquet or its
    /// columns do not fit the table, or DuckDB fails; the table is then
    /// unchanged.
    pub fn import_parquet(&self, table: &str, path: &Path) -> Result<u64> {
        let table = ohlcv_table(table)?;
        let path = parquet_path(path)?;
        let before = count(&self.connection, table)?;
        self.connection.execute(
            &format!("INSERT INTO {table} SELECT * FROM read_parquet(?)"),
            [path],
        )?;
        Ok(count(&self.connection, table)?.saturating_sub(before))
    }
}

/// The schema of the database `connection` has open.
///
/// # Errors
///
/// When DuckDB fails.
pub fn schema(connection: &Connection) -> Result<DuckdbSchema> {
    let mut statement = connection.prepare(
        "SELECT c.table_name, c.column_name, c.data_type, c.column_index \
         FROM duckdb_columns() c JOIN duckdb_tables() t ON t.table_oid = c.table_oid \
         WHERE t.database_name = current_database() AND NOT t.internal AND NOT t.temporary \
         ORDER BY c.table_name, c.column_index",
    )?;
    let columns = statement
        .query_map([], |row| {
            Ok(DuckdbColumn {
                table: row.get(0)?,
                name: row.get(1)?,
                data_type: row.get(2)?,
                index: row.get(3)?,
            })
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    let mut statement = connection.prepare(
        "SELECT sequence_name, sql FROM duckdb_sequences() \
         WHERE database_name = current_database() AND NOT temporary ORDER BY sequence_name",
    )?;
    let sequences = statement
        .query_map([], |row| {
            Ok(DuckdbSequence {
                name: row.get(0)?,
                sql: row.get(1)?,
            })
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    let mut statement = connection.prepare(
        "SELECT index_name, table_name, sql FROM duckdb_indexes() \
         WHERE database_name = current_database() ORDER BY index_name",
    )?;
    let indexes = statement
        .query_map([], |row| {
            Ok(DuckdbIndex {
                name: row.get(0)?,
                table: row.get(1)?,
                sql: row.get(2)?,
            })
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    Ok(DuckdbSchema {
        columns,
        sequences,
        indexes,
    })
}

/// How `actual` differs from `expected`, one line for each table, sequence
/// or index that is missing, different or not expected.
fn differences(actual: &DuckdbSchema, expected: &DuckdbSchema) -> Vec<String> {
    let tables = |schema: &DuckdbSchema| -> BTreeMap<String, Vec<(String, String, i64)>> {
        let mut tables: BTreeMap<String, Vec<(String, String, i64)>> = BTreeMap::new();
        for column in &schema.columns {
            tables.entry(column.table.clone()).or_default().push((
                column.name.clone(),
                column.data_type.clone(),
                column.index,
            ));
        }
        tables
    };
    let sequences = |schema: &DuckdbSchema| -> BTreeMap<String, String> {
        schema
            .sequences
            .iter()
            .map(|sequence| (sequence.name.clone(), without_start(&sequence.sql)))
            .collect()
    };
    let indexes = |schema: &DuckdbSchema| -> BTreeMap<String, (String, Option<String>)> {
        schema
            .indexes
            .iter()
            .map(|index| (index.name.clone(), (index.table.clone(), index.sql.clone())))
            .collect()
    };
    let mut found = Vec::new();
    compare("table", &tables(actual), &tables(expected), &mut found);
    compare(
        "sequence",
        &sequences(actual),
        &sequences(expected),
        &mut found,
    );
    compare("index", &indexes(actual), &indexes(expected), &mut found);
    found
}

fn compare<V: PartialEq>(
    kind: &str,
    actual: &BTreeMap<String, V>,
    expected: &BTreeMap<String, V>,
    found: &mut Vec<String>,
) {
    for (name, value) in expected {
        match actual.get(name) {
            None => found.push(format!("{kind} {name} is missing")),
            Some(other) if other != value => found.push(format!("{kind} {name} is different")),
            Some(_) => {}
        }
    }
    for name in actual.keys().filter(|name| !expected.contains_key(*name)) {
        found.push(format!("{kind} {name} is not expected"));
    }
}

/// A sequence's statement without its `START` clause, which DuckDB moves to
/// the sequence's current value as it is used.
fn without_start(sql: &str) -> String {
    match sql.find(" START ") {
        Some(at) => {
            let rest = &sql[at + " START ".len()..];
            let value = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '-'))
                .unwrap_or(rest.len());
            format!("{}{}", &sql[..at], &rest[value..])
        }
        None => sql.to_owned(),
    }
}

fn read_rows(connection: &Connection, table: &str) -> Result<Vec<DuckdbRow>> {
    let mut statement = connection.prepare(&format!("SELECT * FROM {table} ORDER BY ALL"))?;
    let mut rows = statement.query([])?;
    let names: Vec<String> = rows
        .as_ref()
        .map(|statement| statement.column_names())
        .unwrap_or_default();
    let mut read = Vec::new();
    while let Some(row) = rows.next()? {
        let mut cells = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            cells.push((name.clone(), row.get::<_, Value>(index)?));
        }
        read.push(DuckdbRow { cells });
    }
    Ok(read)
}

fn count(connection: &Connection, table: &str) -> Result<u64> {
    let count: i64 = connection.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })?;
    Ok(u64::try_from(count).unwrap_or_default())
}

/// `table` when it is one of the [`OHLCV_TABLES`].
fn ohlcv_table(table: &str) -> Result<&'static str> {
    OHLCV_TABLES
        .iter()
        .copied()
        .find(|known| *known == table)
        .ok_or_else(|| DatabaseError::Parquet(format!("{table} is not an ohlcv table")))
}

/// `path` as text for a DuckDB string literal; a single quote is refused, as
/// the Python pipeline refuses it.
fn parquet_path(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .ok_or_else(|| DatabaseError::Parquet(format!("{} is not UTF-8", path.display())))?;
    if text.contains('\'') {
        return Err(DatabaseError::Parquet(format!(
            "{text} holds a single quote"
        )));
    }
    Ok(text.to_owned())
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sequence_compares_without_its_start() {
        let sql = "CREATE SEQUENCE s INCREMENT BY 1 MINVALUE 1 MAXVALUE 9 START 17 NO CYCLE;";
        assert_eq!(
            without_start(sql),
            "CREATE SEQUENCE s INCREMENT BY 1 MINVALUE 1 MAXVALUE 9 NO CYCLE;"
        );
        assert_eq!(without_start("CREATE SEQUENCE s;"), "CREATE SEQUENCE s;");
    }

    #[test]
    fn only_the_ohlcv_tables_go_to_parquet() {
        assert_eq!(ohlcv_table("ohlcv_5m").ok(), Some("ohlcv_5m"));
        assert!(ohlcv_table("trades").is_err());
        assert!(ohlcv_table("ohlcv_5m; DROP TABLE trades").is_err());
        assert!(parquet_path(Path::new("/tmp/it's.parquet")).is_err());
    }

    #[test]
    fn every_difference_is_named() {
        let column = |table: &str, name: &str| DuckdbColumn {
            table: table.into(),
            name: name.into(),
            data_type: "VARCHAR".into(),
            index: 1,
        };
        let expected = DuckdbSchema {
            columns: vec![column("a", "x"), column("b", "x")],
            ..DuckdbSchema::default()
        };
        let actual = DuckdbSchema {
            columns: vec![column("a", "y"), column("c", "x")],
            ..DuckdbSchema::default()
        };
        assert_eq!(
            differences(&actual, &expected),
            vec![
                "table a is different",
                "table b is missing",
                "table c is not expected"
            ]
        );
        assert!(differences(&expected, &expected).is_empty());
    }
}
