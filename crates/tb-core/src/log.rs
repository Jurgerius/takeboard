//! The take log of one Pro Tools session, in SQLite.
//!
//! The file lives in the session folder (`<session>/TakeBoard/takes.sqlite`), so the log
//! travels and is backed up with the session (bible). When the session folder cannot be
//! written, a copy in the app's data folder is used instead. Every change is written at once,
//! so a crash loses nothing.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use watcher::timecode::TcRate;

use crate::{Ms, TakeRecord};

/// Version of the schema below; [`TakeLog::open_at`] migrates older files.
const SCHEMA_VERSION: i32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error("take log: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("take log folder {path}: {source}")]
    Folder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("take log {0} was written by a newer TakeBoard")]
    TooNew(PathBuf),
    #[error("another TakeBoard is already logging this session ({0})")]
    Busy(PathBuf),
}

pub type Result<T> = std::result::Result<T, LogError>;

/// Work / movement / bars of a take (bible: label).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub work: String,
    pub movement: String,
    pub bars: String,
}

/// One row of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoggedTake {
    pub id: i64,
    pub record: TakeRecord,
    pub label: Label,
    /// Hidden from exports (the take number itself can never be edited, bible).
    pub hidden: bool,
    /// Added after a restart from a file whose take the app did not see recorded.
    pub recovered: bool,
    /// TC at the time of logging, as text (session TC rate).
    pub tc_start: Option<String>,
    pub tc_end: Option<String>,
    /// Added to the file's take number for the board (see [`with_offset`]); 0 = none.
    pub offset: i64,
    /// Its files on the reference track are gone (Undo after recording, or deleted).
    pub deleted: bool,
}

impl LoggedTake {
    /// The number on the board and in exports: the file's number plus the offset.
    pub fn board_take(&self) -> Option<u32> {
        self.record.take.and_then(|t| with_offset(t, self.offset))
    }

    /// The file's take number when the board shows a different one (offset), else `None`.
    pub fn file_take(&self) -> Option<u32> {
        self.record.take.filter(|_| self.offset != 0)
    }

    /// Automatic notes shown in the log and written to exports.
    pub fn notes(&self) -> Vec<String> {
        let r = &self.record;
        let mut notes = Vec::new();
        if self.deleted {
            notes.push("file deleted (undo?)".to_string());
        }
        if self.recovered {
            notes.push("recovered after restart".to_string());
        }
        if r.no_file {
            notes.push("no file on reference track".to_string());
        }
        if r.fallback {
            notes.push("number from other tracks".to_string());
        }
        if r.punches > 1 {
            notes.push(format!("{} punch-ins", r.punches));
        }
        if !r.mismatch.is_empty() {
            let m: Vec<String> = r.mismatch.iter().map(|(t, n)| format!("{t} {n}")).collect();
            notes.push(format!("other numbers: {}", m.join(", ")));
        }
        notes
    }
}

/// A file take number moved by the session's offset ("count on from 100" while Pro Tools
/// keeps naming files `_49`). `None` when the result would be below 1.
pub fn with_offset(take: u32, offset: i64) -> Option<u32> {
    u32::try_from(i64::from(take) + offset)
        .ok()
        .filter(|n| *n >= 1)
}

/// Setting keys stored with the session.
pub mod keys {
    pub const REFERENCE: &str = "reference_track";
    pub const WORK: &str = "label_work";
    pub const MOVEMENT: &str = "label_movement";
    pub const BARS: &str = "label_bars";
    pub const PROJECT: &str = "project_name";
    /// When this log file was created (ms): restart recovery only looks at newer files.
    pub const CREATED_AT: &str = "created_at";
    /// Offset added to file take numbers on the board (integer, may be negative).
    pub const TAKE_OFFSET: &str = "take_offset";
}

pub struct TakeLog {
    conn: Connection,
    path: PathBuf,
    in_session: bool,
    /// Held while the log is open: one writer per session (two TakeBoards would log every
    /// take twice).
    _lock: std::fs::File,
}

impl std::fmt::Debug for TakeLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TakeLog").field("path", &self.path).finish()
    }
}

impl TakeLog {
    /// Opens the log of the session whose folder is `session_dir`. Falls back to
    /// `cache_dir/<cache_name>.sqlite` when the session folder cannot be written.
    ///
    /// When the location changes between runs, takes from the other file are merged in, so
    /// nothing recorded, corrected or hidden disappears: a cache log is merged into the
    /// session log (and then renamed `*.merged`), a session log that can still be read is
    /// merged into the cache.
    pub fn open(session_dir: &Path, cache_dir: &Path, cache_name: &str) -> Result<Self> {
        let in_session = session_dir.join("TakeBoard").join("takes.sqlite");
        let cached = cache_dir.join(format!("{cache_name}.sqlite"));
        match Self::open_at(&in_session) {
            Ok(mut log) => {
                log.in_session = true;
                if cached.exists() {
                    log.merge_from(&cached)?;
                    let _ = std::fs::rename(&cached, cached.with_extension("sqlite.merged"));
                }
                Ok(log)
            }
            Err(e @ LogError::Busy(_)) => Err(e),
            Err(_) => {
                let mut log = Self::open_at(&cached)?;
                if in_session.exists() {
                    // Read-only session folder: keep what its log already has.
                    let _ = log.merge_from(&in_session);
                }
                Ok(log)
            }
        }
    }

    /// Adds the takes of the log at `other` that this log does not have (same REC time and
    /// number), with their labels and flags, and settings this log has not set.
    pub fn merge_from(&mut self, other: &Path) -> Result<usize> {
        let conn = Connection::open_with_flags(other, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let theirs = read_takes(&conn)?;
        let ours = self.takes()?;
        let mut added = 0;
        for t in theirs {
            let known = ours.iter().any(|o| {
                o.record.recorded_at == t.record.recorded_at && o.record.take == t.record.take
            });
            if known {
                continue;
            }
            self.insert(&t)?;
            added += 1;
        }
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let settings: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (k, v) in settings {
            if k == keys::CREATED_AT {
                // The older log decides which files recovery may still add.
                let theirs: Ms = v.parse().unwrap_or(Ms::MAX);
                if theirs < self.created_at()? {
                    self.set_setting(&k, &v)?;
                }
            } else if self.setting(&k)?.is_none() {
                self.set_setting(&k, &v)?;
            }
        }
        Ok(added)
    }

    fn insert(&mut self, t: &LoggedTake) -> Result<()> {
        let r = &t.record;
        let mismatch: Vec<String> = r.mismatch.iter().map(|(t, n)| format!("{t}={n}")).collect();
        self.conn.execute(
            "INSERT INTO takes (take, ref_track, tc_start, tc_end, tc_start_samples, sample_rate,
                 frames, rec_ms, punches, recorded_at, fallback, no_file, mismatch, files,
                 work, movement, bars, hidden, recovered, take_offset, deleted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                 ?18, ?19, ?20, ?21)",
            params![
                r.take,
                r.ref_track,
                t.tc_start,
                t.tc_end,
                r.tc_start_samples.map(|v| v as i64),
                r.sample_rate,
                r.frames.map(|v| v as i64),
                r.rec_ms,
                r.punches,
                r.recorded_at,
                r.fallback,
                r.no_file,
                serde_json::to_string(&mismatch).unwrap_or_default(),
                serde_json::to_string(&r.files).unwrap_or_default(),
                t.label.work,
                t.label.movement,
                t.label.bars,
                t.hidden,
                t.recovered,
                t.offset,
                t.deleted,
            ],
        )?;
        Ok(())
    }

    /// Opens or creates the log file at `path` (and its folder).
    pub fn open_at(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| LogError::Folder {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        let lock_path = path.with_extension("lock");
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|source| LogError::Folder {
                path: lock_path.clone(),
                source,
            })?;
        if lock.try_lock().is_err() {
            return Err(LogError::Busy(path.to_path_buf()));
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        let mut log = Self {
            conn,
            path: path.to_path_buf(),
            in_session: false,
            _lock: lock,
        };
        log.migrate()?;
        if log.setting(keys::CREATED_AT)?.is_none() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as Ms);
            log.set_setting(keys::CREATED_AT, &now.to_string())?;
        }
        Ok(log)
    }

    /// Where the log is stored.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `false` when the log had to go to the app's data folder.
    pub fn in_session_folder(&self) -> bool {
        self.in_session
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i32 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(LogError::TooNew(self.path.clone()));
        }
        if version < 1 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE takes (
                     id INTEGER PRIMARY KEY,
                     take INTEGER,
                     ref_track TEXT,
                     tc_start TEXT,
                     tc_end TEXT,
                     tc_start_samples INTEGER,
                     sample_rate INTEGER,
                     frames INTEGER,
                     rec_ms INTEGER NOT NULL,
                     punches INTEGER NOT NULL,
                     recorded_at INTEGER NOT NULL,
                     fallback INTEGER NOT NULL,
                     no_file INTEGER NOT NULL,
                     mismatch TEXT NOT NULL,
                     files TEXT NOT NULL,
                     work TEXT NOT NULL DEFAULT '',
                     movement TEXT NOT NULL DEFAULT '',
                     bars TEXT NOT NULL DEFAULT '',
                     hidden INTEGER NOT NULL DEFAULT 0,
                     recovered INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        if version < 2 {
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE takes ADD COLUMN take_offset INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        if version < 3 {
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE takes ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
        }
        Ok(())
    }

    /// Adds a finalized take with the label and take offset that were current when it was
    /// recorded.
    pub fn add(
        &mut self,
        record: &TakeRecord,
        label: &Label,
        offset: i64,
        tc_rate: TcRate,
        recovered: bool,
    ) -> Result<i64> {
        let mismatch: Vec<String> = record
            .mismatch
            .iter()
            .map(|(t, n)| format!("{t}={n}"))
            .collect();
        self.conn.execute(
            "INSERT INTO takes (take, ref_track, tc_start, tc_end, tc_start_samples, sample_rate,
                 frames, rec_ms, punches, recorded_at, fallback, no_file, mismatch, files,
                 work, movement, bars, recovered, take_offset)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                 ?18, ?19)",
            params![
                record.take,
                record.ref_track,
                record.tc_start(tc_rate).map(|t| t.to_string()),
                record.tc_end(tc_rate).map(|t| t.to_string()),
                record.tc_start_samples.map(|v| v as i64),
                record.sample_rate,
                record.frames.map(|v| v as i64),
                record.rec_ms,
                record.punches,
                record.recorded_at,
                record.fallback,
                record.no_file,
                serde_json::to_string(&mismatch).unwrap_or_default(),
                serde_json::to_string(&record.files).unwrap_or_default(),
                label.work,
                label.movement,
                label.bars,
                recovered,
                offset,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Corrects the label of a take (any time during the day, bible).
    pub fn set_label(&mut self, id: i64, label: &Label) -> Result<()> {
        self.conn.execute(
            "UPDATE takes SET work = ?2, movement = ?3, bars = ?4 WHERE id = ?1",
            params![id, label.work, label.movement, label.bars],
        )?;
        Ok(())
    }

    /// Removes a row. Only for an entry recovery added for a take the agent then logged
    /// itself, so the take is not in the log twice.
    pub fn remove(&mut self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM takes WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// The take's files are gone (Undo after recording): flagged and hidden from exports.
    /// The row stays, so the log still shows that the take happened.
    pub fn set_deleted(&mut self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE takes SET deleted = 1, hidden = 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_hidden(&mut self, id: i64, hidden: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE takes SET hidden = ?2 WHERE id = ?1",
            params![id, hidden],
        )?;
        Ok(())
    }

    /// All takes, oldest first.
    pub fn takes(&self) -> Result<Vec<LoggedTake>> {
        read_takes(&self.conn)
    }

    /// When the log was created (ms since the UNIX epoch).
    pub fn created_at(&self) -> Result<Ms> {
        Ok(self
            .setting(keys::CREATED_AT)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0))
    }

    /// Names of all files listed by logged takes (restart recovery skips them).
    pub fn logged_files(&self) -> Result<std::collections::HashSet<String>> {
        Ok(self
            .takes()?
            .into_iter()
            .flat_map(|t| t.record.files)
            .collect())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// The label for the next take, as last saved.
    pub fn current_label(&self) -> Result<Label> {
        Ok(Label {
            work: self.setting(keys::WORK)?.unwrap_or_default(),
            movement: self.setting(keys::MOVEMENT)?.unwrap_or_default(),
            bars: self.setting(keys::BARS)?.unwrap_or_default(),
        })
    }

    /// Offset for the next takes (0 when never set).
    pub fn take_offset(&self) -> Result<i64> {
        Ok(self
            .setting(keys::TAKE_OFFSET)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0))
    }

    pub fn set_take_offset(&mut self, offset: i64) -> Result<()> {
        self.set_setting(keys::TAKE_OFFSET, &offset.to_string())
    }

    pub fn set_current_label(&mut self, label: &Label) -> Result<()> {
        self.set_setting(keys::WORK, &label.work)?;
        self.set_setting(keys::MOVEMENT, &label.movement)?;
        self.set_setting(keys::BARS, &label.bars)
    }
}

fn read_takes(conn: &Connection) -> Result<Vec<LoggedTake>> {
    let mut stmt = conn.prepare(
        "SELECT id, take, ref_track, tc_start, tc_end, tc_start_samples, sample_rate, frames,
                rec_ms, punches, recorded_at, fallback, no_file, mismatch, files,
                work, movement, bars, hidden, recovered, take_offset, deleted
         FROM takes ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        let mismatch: String = r.get(13)?;
        let files: String = r.get(14)?;
        Ok(LoggedTake {
            id: r.get(0)?,
            record: TakeRecord {
                seq: 0,
                take: r.get(1)?,
                ref_track: r.get(2)?,
                tc_start_samples: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
                sample_rate: r.get(6)?,
                frames: r.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                rec_ms: r.get(8)?,
                punches: r.get(9)?,
                recorded_at: r.get(10)?,
                fallback: r.get(11)?,
                no_file: r.get(12)?,
                mismatch: parse_mismatch(&mismatch),
                files: serde_json::from_str(&files).unwrap_or_default(),
            },
            tc_start: r.get(3)?,
            tc_end: r.get(4)?,
            label: Label {
                work: r.get(15)?,
                movement: r.get(16)?,
                bars: r.get(17)?,
            },
            hidden: r.get(18)?,
            recovered: r.get(19)?,
            offset: r.get(20)?,
            deleted: r.get(21)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn parse_mismatch(json: &str) -> Vec<(String, u32)> {
    let list: Vec<String> = serde_json::from_str(json).unwrap_or_default();
    list.iter()
        .filter_map(|s| {
            let (t, n) = s.rsplit_once('=')?;
            Some((t.to_string(), n.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tb-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn record(take: u32) -> TakeRecord {
        TakeRecord {
            seq: 1,
            take: Some(take),
            ref_track: Some("Decca".into()),
            fallback: false,
            no_file: false,
            tc_start_samples: Some(3_192_000),
            sample_rate: Some(48_000),
            frames: Some(260_781),
            rec_ms: 5430,
            punches: 1,
            recorded_at: 1_000_000 + i64::from(take),
            mismatch: vec![("Vla".into(), 3)],
            files: vec!["Decca_09.wav".into(), "Vla_03.wav".into()],
        }
    }

    #[test]
    fn takes_labels_and_settings_survive_reopening() {
        let dir = temp("reopen");
        let label = Label {
            work: "Dvořák 9".into(),
            movement: "II".into(),
            bars: "45–80".into(),
        };
        {
            let mut log = TakeLog::open(&dir, &dir.join("cache"), "x").unwrap();
            assert!(log.in_session_folder());
            let id = log
                .add(&record(9), &label, 0, TcRate::integer(25), false)
                .unwrap();
            log.add(&record(10), &label, 90, TcRate::integer(25), false)
                .unwrap();
            log.set_take_offset(90).unwrap();
            log.set_hidden(id, true).unwrap();
            log.set_label(
                id,
                &Label {
                    bars: "45–81".into(),
                    ..label.clone()
                },
            )
            .unwrap();
            log.set_current_label(&label).unwrap();
            log.set_setting(keys::REFERENCE, "Decca").unwrap();
        }
        let log = TakeLog::open(&dir, &dir.join("cache"), "x").unwrap();
        let takes = log.takes().unwrap();
        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0].record.take, Some(9));
        assert_eq!(takes[0].board_take(), Some(9));
        assert_eq!(takes[1].record.take, Some(10), "the file number stays");
        assert_eq!(takes[1].board_take(), Some(100));
        assert_eq!(log.take_offset().unwrap(), 90);
        assert!(!takes[1].deleted);
        assert!(takes[0].hidden);
        assert_eq!(takes[0].label.bars, "45–81");
        assert_eq!(takes[0].tc_start.as_deref(), Some("00:01:06:12"));
        assert_eq!(takes[0].record.mismatch, vec![("Vla".to_string(), 3)]);
        assert_eq!(takes[0].record.files.len(), 2);
        assert_eq!(log.current_label().unwrap(), label);
        assert_eq!(
            log.setting(keys::REFERENCE).unwrap().as_deref(),
            Some("Decca")
        );
        assert!(log.logged_files().unwrap().contains("Vla_03.wav"));
        assert!(log.created_at().unwrap() > 0);
        assert!(dir.join("TakeBoard").join("takes.sqlite").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_session_folder_uses_the_cache() {
        let dir = temp("readonly");
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the TakeBoard folder should be makes the session folder unusable.
        std::fs::write(dir.join("TakeBoard"), b"").unwrap();
        let cache = dir.join("cache");
        let log = TakeLog::open(&dir, &cache, "session-1").unwrap();
        assert!(!log.in_session_folder());
        assert_eq!(log.path(), cache.join("session-1.sqlite"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_log_is_merged_back_when_the_session_folder_is_writable_again() {
        let dir = temp("merge");
        let cache = dir.join("cache");
        std::fs::create_dir_all(&dir).unwrap();
        // Run 1: the session folder is not usable, takes go to the cache.
        std::fs::write(dir.join("TakeBoard"), b"").unwrap();
        {
            let mut log = TakeLog::open(&dir, &cache, "s").unwrap();
            assert!(!log.in_session_folder());
            let id = log
                .add(&record(9), &Label::default(), 0, TcRate::integer(25), false)
                .unwrap();
            log.set_hidden(id, true).unwrap();
            log.set_setting(keys::REFERENCE, "Decca").unwrap();
        }
        // Run 2: the folder works again; nothing recorded in run 1 is lost.
        std::fs::remove_file(dir.join("TakeBoard")).unwrap();
        let mut log = TakeLog::open(&dir, &cache, "s").unwrap();
        assert!(log.in_session_folder());
        let takes = log.takes().unwrap();
        assert_eq!(takes.len(), 1);
        assert!(takes[0].hidden);
        assert_eq!(
            log.setting(keys::REFERENCE).unwrap().as_deref(),
            Some("Decca")
        );
        assert!(
            !cache.join("s.sqlite").exists(),
            "cache renamed after the merge"
        );
        // Merging the same takes again adds nothing.
        log.add(
            &record(10),
            &Label::default(),
            0,
            TcRate::integer(25),
            false,
        )
        .unwrap();
        assert_eq!(log.merge_from(&cache.join("s.sqlite.merged")).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_writer_is_refused_until_the_first_closes() {
        let dir = temp("busy");
        let first = TakeLog::open(&dir, &dir.join("cache"), "x").unwrap();
        assert!(matches!(
            TakeLog::open(&dir, &dir.join("cache"), "x"),
            Err(LogError::Busy(_))
        ));
        drop(first);
        assert!(TakeLog::open(&dir, &dir.join("cache"), "x").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_1_log_gets_the_new_columns() {
        let dir = temp("v1");
        let path = dir.join("takes.sqlite");
        std::fs::create_dir_all(&dir).unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE takes (id INTEGER PRIMARY KEY, take INTEGER, ref_track TEXT,
                     tc_start TEXT, tc_end TEXT, tc_start_samples INTEGER, sample_rate INTEGER,
                     frames INTEGER, rec_ms INTEGER NOT NULL, punches INTEGER NOT NULL,
                     recorded_at INTEGER NOT NULL, fallback INTEGER NOT NULL,
                     no_file INTEGER NOT NULL, mismatch TEXT NOT NULL, files TEXT NOT NULL,
                     work TEXT NOT NULL DEFAULT '', movement TEXT NOT NULL DEFAULT '',
                     bars TEXT NOT NULL DEFAULT '', hidden INTEGER NOT NULL DEFAULT 0,
                     recovered INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO takes (take, rec_ms, punches, recorded_at, fallback, no_file,
                     mismatch, files) VALUES (7, 0, 1, 0, 0, 0, '[]', '[]');
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let mut log = TakeLog::open_at(&path).unwrap();
        let takes = log.takes().unwrap();
        assert_eq!((takes[0].offset, takes[0].board_take()), (0, Some(7)));
        assert!(!takes[0].deleted);
        log.set_deleted(takes[0].id).unwrap();
        let t = &log.takes().unwrap()[0];
        assert!(t.deleted && t.hidden);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offset_never_gives_a_number_below_one() {
        assert_eq!(with_offset(49, 51), Some(100));
        assert_eq!(with_offset(49, -48), Some(1));
        assert_eq!(with_offset(49, -49), None);
    }

    #[test]
    fn newer_schema_is_refused() {
        let dir = temp("newer");
        let path = dir.join("takes.sqlite");
        drop(TakeLog::open_at(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(TakeLog::open_at(&path), Err(LogError::TooNew(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
