//! `emergency_intents.sqlite`: the kill switch's durable latch, and every
//! emergency broker write kept before it is sent.
//!
//! The file is the one Python's `EmergencyIntentJournal` keeps, and both can
//! use it at once: each call opens it, works in one transaction and closes
//! it, and every commit is synced to the disk.
//!
//! - An *episode* is a latch that outlives a restart: `l5` (the kill switch,
//!   on every account, selector `*`) or `mtm` (the daily-loss breaker, on one
//!   account). While one is active no ordinary broker write may start.
//! - An *intent* is one emergency write, reserved before it is sent. A
//!   second try at the same write finds it and is not sent again; one whose
//!   answer was lost stays as `outcome_unknown` until the account has been
//!   read back.
//!
//! An episode ends only when it is as the caller last read it and none of
//! its writes is still open.
//!
//! The file of an older version is upgraded by Python when the backend
//! starts; until then it is refused here, never changed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::types::Value as Sql;
use rusqlite::{
    Connection, OptionalExtension as _, Row, Transaction, TransactionBehavior, params,
    params_from_iter,
};
use sha2::{Digest as _, Sha256};
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use crate::audit_chain::iso;
use crate::databases;
use crate::pyjson::{self, Style, Value};
use crate::sqlite::{self, Durability, OpenOptions};
use crate::vault::files;

/// The file in the workspace.
pub const EMERGENCY_JOURNAL_FILE: &str = "emergency_intents.sqlite";
/// The selector of an episode on every account.
pub const EVERY_ACCOUNT: &str = "*";
/// The session key of an episode the operator started.
pub const MANUAL_SESSION: &str = "manual";

const OPEN: &str = "state IN ('reserved', 'acknowledged', 'outcome_unknown')";

/// Why the journal did not do what was asked. Nothing was then changed.
#[derive(Debug, thiserror::Error)]
pub enum EmergencyJournalError {
    /// The latch or its writes are not as the caller last read them, or a
    /// write is still open.
    #[error("{0}")]
    Conflict(&'static str),
    /// What was given is not in the form the journal keeps.
    #[error("{0}")]
    Invalid(&'static str),
    /// The file is not one this version can use.
    #[error("the emergency journal is not usable: {0}")]
    Unusable(&'static str),
    /// SQLite failed.
    #[error("the emergency journal failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The file could not be made.
    #[error("the emergency journal could not be opened: {0}")]
    Io(#[from] io::Error),
}

type Result<T> = std::result::Result<T, EmergencyJournalError>;
use EmergencyJournalError::{Conflict, Invalid, Unusable};

/// What started an emergency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EmergencySource {
    /// The kill switch, Layer 5.
    L5,
    /// An account's daily-loss breaker.
    Mtm,
    /// A single emergency write with no latch behind it.
    Adhoc,
}

impl EmergencySource {
    /// The journal's word for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::L5 => "l5",
            Self::Mtm => "mtm",
            Self::Adhoc => "adhoc",
        }
    }

    fn from_code(code: &str) -> Result<Self> {
        match code {
            "l5" => Ok(Self::L5),
            "mtm" => Ok(Self::Mtm),
            "adhoc" => Ok(Self::Adhoc),
            _ => Err(Unusable("an unknown source")),
        }
    }
}

/// One active durable latch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    /// Its number.
    pub id: i64,
    /// What latched it.
    pub source: EmergencySource,
    /// The account it is on, or [`EVERY_ACCOUNT`].
    pub selector: String,
    /// The IST day (daily loss) or [`MANUAL_SESSION`].
    pub session_key: String,
    /// Counts its changes.
    pub revision: i64,
    /// The accounts its writes went to, in order.
    pub affected: Vec<String>,
}

/// How far one emergency write got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentState {
    /// Kept, and perhaps sent.
    Reserved,
    /// The broker answered.
    Acknowledged,
    /// Sent, and the answer was lost.
    OutcomeUnknown,
}

/// One emergency write as asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewIntent {
    /// What started it.
    pub source: EmergencySource,
    /// The account.
    pub selector: String,
    /// The policy's verb it is part of, such as `exit_all_positions`.
    pub parent_verb: String,
    /// The write itself, such as `place_reducing_order`.
    pub verb: String,
    /// The write's payload as SHA-256 hex.
    pub payload_hash: String,
    /// What the write protects: two writes on one scope are the same write.
    pub scope: String,
    /// The order it cancels, or empty.
    pub target_order_id: String,
    /// The tag on the exit order it places, or empty.
    pub exit_tag: String,
}

/// One open emergency write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    /// Its number.
    pub id: i64,
    /// The write.
    pub write: NewIntent,
    /// The orders the broker made for it.
    pub broker_order_ids: Vec<String>,
    /// How far it got.
    pub state: IntentState,
    /// Counts its changes.
    pub revision: i64,
    /// The latch it belongs to; `None` for a single write.
    pub episode_id: Option<i64>,
}

/// The emergency journal in one workspace.
#[derive(Debug, Clone)]
pub struct EmergencyJournal {
    path: PathBuf,
}

/// A latch's reason as the journal keeps it: its SHA-256, never the text.
#[must_use]
pub fn reason_hash(reason: &str) -> String {
    Sha256::digest(reason)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn canonical(text: &str) -> bool {
    !text.is_empty() && text.trim() == text
}

fn account(selector: &str) -> bool {
    canonical(selector) && selector.contains(':')
}

fn token(text: &str) -> bool {
    !text
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
}

fn sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn session_day(key: &str) -> Option<Date> {
    Date::parse(key, format_description!("[year]-[month]-[day]")).ok()
}

fn now() -> String {
    iso(OffsetDateTime::now_utc())
}

fn check_order_ids(ids: &[String]) -> Result<()> {
    let known: std::collections::BTreeSet<&String> = ids.iter().collect();
    if known.len() != ids.len() || ids.iter().any(|id| id.is_empty() || !token(id)) {
        return Err(Invalid(
            "the broker's order ids must be canonical and unique",
        ));
    }
    Ok(())
}

fn marks(count: usize) -> String {
    vec!["?"; count].join(",")
}

impl EmergencyJournal {
    /// The journal in the workspace at `root`. Nothing is opened or made
    /// until it is used.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join(EMERGENCY_JOURNAL_FILE),
        }
    }

    fn connect(&self) -> Result<Connection> {
        match self.path.symlink_metadata() {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(Unusable("it is not a plain file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if let Some(folder) = self.path.parent() {
                    fs::create_dir_all(folder)?;
                }
                match files::create_private(&self.path) {
                    Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                        return Err(error.into());
                    }
                    _ => {}
                }
            }
            Err(error) => return Err(error.into()),
        }
        let mut db = sqlite::open(
            &self.path,
            OpenOptions {
                durability: Durability::Full,
                cache_size_kib: 1024,
                strict_existing: true,
            },
        )?;
        if version(&db)? != 2 {
            make_schema(&mut db)?;
        }
        Ok(db)
    }

    /// Checks that the journal can be used and is not damaged.
    ///
    /// # Errors
    ///
    /// When it is not.
    pub fn check(&self) -> Result<()> {
        let found: String = self
            .connect()?
            .query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        if found.eq_ignore_ascii_case("ok") {
            Ok(())
        } else {
            Err(Unusable("it is damaged"))
        }
    }

    /// Latches `source` on `selector` and answers the latch and whether it
    /// is new. One that is active already is kept; a daily-loss latch then
    /// moves on to a later `session_key`.
    ///
    /// # Errors
    ///
    /// When the latch is not one the journal keeps, or it could not be
    /// written: the latch is then not durable.
    pub fn activate(
        &self,
        source: EmergencySource,
        selector: &str,
        session_key: &str,
        reason: &str,
    ) -> Result<(Episode, bool)> {
        let good = match source {
            EmergencySource::L5 => {
                (selector == EVERY_ACCOUNT || account(selector)) && canonical(session_key)
            }
            EmergencySource::Mtm => account(selector) && session_day(session_key).is_some(),
            EmergencySource::Adhoc => false,
        };
        if !good {
            return Err(Invalid("the emergency latch is not canonical"));
        }
        let hash = reason_hash(reason);
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(found) = active_on(&write, source, selector)? {
            let later = source == EmergencySource::Mtm
                && session_day(session_key) > session_day(&found.session_key);
            if later {
                write.execute(
                    "UPDATE emergency_episodes
                     SET session_key = ?1, reason_hash = ?2, revision = revision + 1
                     WHERE episode_id = ?3",
                    params![session_key, hash, found.id],
                )?;
            }
            let kept = active_on(&write, source, selector)?
                .ok_or(Conflict("the emergency latch changed during its renewal"))?;
            write.commit()?;
            return Ok((kept, false));
        }
        write.execute(
            "INSERT INTO emergency_episodes
                 (source, selector, session_key, reason_hash, state, revision, created_at)
             VALUES (?1, ?2, ?3, ?4, 'active', 1, ?5)",
            params![source.code(), selector, session_key, hash, now()],
        )?;
        let made = active_on(&write, source, selector)?
            .ok_or(Unusable("the latch it was given is not there"))?;
        write.commit()?;
        Ok((made, true))
    }

    /// The active latch of `source` on exactly `selector`.
    ///
    /// # Errors
    ///
    /// When it could not be read; it must then be taken as latched.
    pub fn active(&self, source: EmergencySource, selector: &str) -> Result<Option<Episode>> {
        let mut db = self.connect()?;
        active_on(&db.transaction()?, source, selector)
    }

    /// Every active latch, oldest first.
    ///
    /// # Errors
    ///
    /// When they could not be read.
    pub fn all_active(&self) -> Result<Vec<Episode>> {
        let mut db = self.connect()?;
        let read = db.transaction()?;
        let ids: Vec<i64> = read
            .prepare(
                "SELECT episode_id FROM emergency_episodes
                 WHERE state = 'active' ORDER BY episode_id",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.into_iter()
            .filter_map(|id| active_by_id(&read, id).transpose())
            .collect()
    }

    /// Whether a latch of `source` keeps ordinary writes off `selector`:
    /// one on the account itself or on every account.
    ///
    /// # Errors
    ///
    /// When it could not be read; the write must then be refused.
    pub fn blocks(&self, source: EmergencySource, selector: &str) -> Result<bool> {
        Ok(self.connect()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM emergency_episodes
             WHERE state = 'active' AND source = ?1 AND selector IN ('*', ?2))",
            [source.code(), selector],
            |row| row.get(0),
        )?)
    }

    /// The id of the newest latch `source` ever made, ended or not; 0 when it
    /// made none. A different answer later means there was a press since.
    ///
    /// # Errors
    ///
    /// When it could not be read.
    pub fn newest(&self, source: EmergencySource) -> Result<i64> {
        Ok(self.connect()?.query_row(
            "SELECT COALESCE(MAX(episode_id), 0) FROM emergency_episodes WHERE source = ?1",
            [source.code()],
            |row| row.get(0),
        )?)
    }

    /// Adds the accounts the latch's writes go to, before they are sent.
    ///
    /// # Errors
    ///
    /// [`EmergencyJournalError::Conflict`] when the latch is no longer as
    /// `expected`, or when it could not be written.
    pub fn add_targets(&self, expected: &Episode, selectors: &[String]) -> Result<Episode> {
        if !selectors.iter().all(|selector| account(selector)) {
            return Err(Invalid("an emergency target must be an account"));
        }
        let changed = Conflict("the emergency latch changed while its targets were recorded");
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if active_by_id(&write, expected.id)?.as_ref() != Some(expected) {
            return Err(changed);
        }
        let mut added = 0;
        for selector in selectors {
            added += write.execute(
                "INSERT OR IGNORE INTO emergency_episode_targets (episode_id, selector)
                 VALUES (?1, ?2)",
                params![expected.id, selector],
            )?;
        }
        if added > 0 {
            write.execute(
                "UPDATE emergency_episodes SET revision = revision + 1 WHERE episode_id = ?1",
                [expected.id],
            )?;
        }
        let updated = active_by_id(&write, expected.id)?.ok_or(changed)?;
        write.commit()?;
        Ok(updated)
    }

    /// Ends a latch.
    ///
    /// # Errors
    ///
    /// [`EmergencyJournalError::Conflict`] when it is no longer as
    /// `expected` or one of its writes is still open, or when it could not
    /// be written. The latch then stays.
    pub fn deactivate(&self, expected: &Episode) -> Result<()> {
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if active_by_id(&write, expected.id)?.as_ref() != Some(expected) {
            return Err(Conflict("the emergency latch changed during its reset"));
        }
        // The kill switch is on every account, whatever its selector says.
        let open: bool = write.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM emergency_intents
                 WHERE source = ?1 AND (?1 = 'l5' OR selector = ?2) AND {OPEN})"
            ),
            [expected.source.code(), expected.selector.as_str()],
            |row| row.get(0),
        )?;
        if open {
            return Err(Conflict("an emergency broker write is still open"));
        }
        write.execute(
            "UPDATE emergency_episodes
             SET state = 'settled', revision = revision + 1, settled_at = ?1
             WHERE episode_id = ?2",
            params![now(), expected.id],
        )?;
        write.commit()?;
        Ok(())
    }

    /// Keeps one write before it is sent, and answers it and whether it is
    /// new. When the same write is open already, that one is answered and
    /// nothing may be sent.
    ///
    /// # Errors
    ///
    /// When the write is not canonical, no latch of its source is active, or
    /// it could not be kept: nothing may then be sent.
    pub fn reserve(&self, intent: &NewIntent) -> Result<(Intent, bool)> {
        if !account(&intent.selector)
            || !canonical(&intent.parent_verb)
            || !canonical(&intent.verb)
            || !canonical(&intent.scope)
            || !sha256_hex(&intent.payload_hash)
            || !token(&intent.target_order_id)
            || !token(&intent.exit_tag)
        {
            return Err(Invalid("the emergency write is not canonical"));
        }
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let episode: Option<i64> = write
            .query_row(
                "SELECT episode_id FROM emergency_episodes
                 WHERE source = ?1 AND state = 'active' AND selector IN (?2, '*')
                 ORDER BY selector = '*' LIMIT 1",
                [intent.source.code(), intent.selector.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if episode.is_none() && intent.source != EmergencySource::Adhoc {
            return Err(Conflict("an emergency write needs an active latch first"));
        }
        let added = write.execute(
            "INSERT OR IGNORE INTO emergency_intents
                 (source, selector, parent_verb, verb, payload_hash, scope, target_order_id,
                  exit_tag, state, revision, episode_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'reserved', 1, ?9, ?10)",
            params![
                intent.source.code(),
                intent.selector,
                intent.parent_verb,
                intent.verb,
                intent.payload_hash,
                intent.scope,
                intent.target_order_id,
                intent.exit_tag,
                episode,
                now()
            ],
        )?;
        let kept = write.query_row(
            &format!(
                "SELECT * FROM emergency_intents
                 WHERE selector = ?1 AND parent_verb = ?2 AND scope = ?3 AND {OPEN}"
            ),
            [&intent.selector, &intent.parent_verb, &intent.scope],
            |row| Ok(intent_row(row)),
        )??;
        write.commit()?;
        Ok((kept, added == 1))
    }

    /// The open writes on `selector` under any of `parent_verbs`, oldest
    /// first; of one source when given.
    ///
    /// # Errors
    ///
    /// When they could not be read.
    pub fn unresolved(
        &self,
        selector: &str,
        parent_verbs: &[&str],
        source: Option<EmergencySource>,
    ) -> Result<Vec<Intent>> {
        let db = self.connect()?;
        let mut found = db.prepare(&format!(
            "SELECT * FROM emergency_intents
             WHERE selector = ? AND parent_verb IN ({}) AND {OPEN}
             ORDER BY intent_id",
            marks(parent_verbs.len())
        ))?;
        let given = std::iter::once(selector).chain(parent_verbs.iter().copied());
        found
            .query_map(params_from_iter(given), |row| Ok(intent_row(row)))?
            .map(|row| row?)
            .filter(
                |row| !matches!((row, source), (Ok(row), Some(want)) if row.write.source != want),
            )
            .collect()
    }

    /// The broker answered the write with these orders.
    ///
    /// # Errors
    ///
    /// When the write is not open or it could not be written.
    pub fn acknowledge(&self, id: i64, broker_order_ids: &[String]) -> Result<()> {
        check_order_ids(broker_order_ids)?;
        let ids = Value::Array(broker_order_ids.iter().cloned().map(Value::Str).collect());
        let changed = self.connect()?.execute(
            &format!(
                "UPDATE emergency_intents
                 SET broker_order_ids_json = ?1, acknowledged_at = ?2, state = 'acknowledged',
                     revision = revision + 1
                 WHERE intent_id = ?3 AND {OPEN}"
            ),
            params![pyjson::dumps(&ids, Style::COMPACT), now(), id],
        )?;
        one_open(changed)
    }

    /// The write was sent and its answer was lost.
    ///
    /// # Errors
    ///
    /// When the write is not open or it could not be written.
    pub fn mark_unknown(&self, id: i64) -> Result<()> {
        let changed = self.connect()?.execute(
            &format!(
                "UPDATE emergency_intents
                 SET state = 'outcome_unknown', revision = revision + 1
                 WHERE intent_id = ?1 AND {OPEN}"
            ),
            [id],
        )?;
        one_open(changed)
    }

    /// Forgets a write that was kept and certainly never sent. One the
    /// broker answered, or whose answer was lost, stays.
    ///
    /// # Errors
    ///
    /// When it could not be written.
    pub fn release(&self, id: i64) -> Result<()> {
        self.connect()?.execute(
            "DELETE FROM emergency_intents WHERE intent_id = ?1 AND state = 'reserved'",
            [id],
        )?;
        Ok(())
    }

    /// Closes the open writes of `source` on `selector` under
    /// `parent_verbs`, once the account has been read back. Answers `false`,
    /// with nothing changed, when they are not exactly `expected`.
    ///
    /// # Errors
    ///
    /// When it could not be written.
    pub fn settle(
        &self,
        selector: &str,
        parent_verbs: &[&str],
        source: EmergencySource,
        expected: &[i64],
    ) -> Result<bool> {
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let open = format!(
            "source = ? AND selector = ? AND parent_verb IN ({}) AND {OPEN}",
            marks(parent_verbs.len())
        );
        let given: Vec<Sql> = [source.code(), selector]
            .iter()
            .chain(parent_verbs)
            .map(|text| Sql::Text((*text).to_owned()))
            .collect();
        let found: Vec<i64> = write
            .prepare(&format!(
                "SELECT intent_id FROM emergency_intents WHERE {open} ORDER BY intent_id"
            ))?
            .query_map(params_from_iter(&given), |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        if found != expected {
            return Ok(false);
        }
        write.execute(
            &format!(
                "UPDATE emergency_intents
                 SET state = 'settled', revision = revision + 1, settled_at = ?
                 WHERE {open}"
            ),
            params_from_iter(std::iter::once(Sql::Text(now())).chain(given)),
        )?;
        write.commit()?;
        Ok(true)
    }
}

fn one_open(changed: usize) -> Result<()> {
    if changed == 1 {
        Ok(())
    } else {
        Err(Conflict("the emergency write is not open"))
    }
}

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA user_version", [], |row| row.get(0))
}

/// Makes the tables in a new file, as Python makes them. A file that holds
/// anything already is an older version's.
fn make_schema(db: &mut Connection) -> Result<()> {
    let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Python or another thread may have made them while this one waited.
    if version(&write)? == 2 {
        return Ok(());
    }
    let objects: i64 =
        write.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))?;
    if objects != 0 {
        return Err(Unusable("an older version made it; start the backend once"));
    }
    let known =
        databases::identify(EMERGENCY_JOURNAL_FILE).ok_or(Unusable("it is not catalogued"))?;
    for kind in ["table", "index"] {
        for object in known.schema.iter().filter(|object| object.kind == kind) {
            if let Some(sql) = &object.sql
                && !object.name.starts_with("sqlite_")
            {
                write.execute_batch(sql)?;
            }
        }
    }
    write.pragma_update(None, "user_version", 2)?;
    write.commit()?;
    Ok(())
}

fn active_on(
    read: &Transaction<'_>,
    source: EmergencySource,
    selector: &str,
) -> Result<Option<Episode>> {
    let id: Option<i64> = read
        .query_row(
            "SELECT episode_id FROM emergency_episodes
             WHERE source = ?1 AND selector = ?2 AND state = 'active'",
            [source.code(), selector],
            |row| row.get(0),
        )
        .optional()?;
    id.map_or(Ok(None), |id| active_by_id(read, id))
}

fn active_by_id(read: &Transaction<'_>, id: i64) -> Result<Option<Episode>> {
    let found: Option<(String, String, String, i64)> = read
        .query_row(
            "SELECT source, selector, session_key, revision FROM emergency_episodes
             WHERE episode_id = ?1 AND state = 'active'",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((source, selector, session_key, revision)) = found else {
        return Ok(None);
    };
    let affected = read
        .prepare(
            "SELECT selector FROM emergency_episode_targets
             WHERE episode_id = ?1 ORDER BY selector",
        )?
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(Episode {
        id,
        source: EmergencySource::from_code(&source)?,
        selector,
        session_key,
        revision,
        affected,
    }))
}

fn intent_row(row: &Row<'_>) -> Result<Intent> {
    let ids: String = row.get("broker_order_ids_json")?;
    let Ok(Value::Array(ids)) = pyjson::parse(&ids) else {
        return Err(Unusable("a write's order ids are not a list"));
    };
    let broker_order_ids: Vec<String> = ids
        .iter()
        .map(|id| id.as_str().map(str::to_owned))
        .collect::<Option<_>>()
        .ok_or(Unusable("a write's order id is not text"))?;
    check_order_ids(&broker_order_ids)?;
    let state: String = row.get("state")?;
    let source: String = row.get("source")?;
    Ok(Intent {
        id: row.get("intent_id")?,
        write: NewIntent {
            source: EmergencySource::from_code(&source)?,
            selector: row.get("selector")?,
            parent_verb: row.get("parent_verb")?,
            verb: row.get("verb")?,
            payload_hash: row.get("payload_hash")?,
            scope: row.get("scope")?,
            target_order_id: row.get("target_order_id")?,
            exit_tag: row.get("exit_tag")?,
        },
        broker_order_ids,
        state: match state.as_str() {
            "reserved" => IntentState::Reserved,
            "acknowledged" => IntentState::Acknowledged,
            "outcome_unknown" => IntentState::OutcomeUnknown,
            _ => return Err(Unusable("a write's state is unknown")),
        },
        revision: row.get("revision")?,
        episode_id: row.get("episode_id")?,
    })
}
