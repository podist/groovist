// SPDX-License-Identifier: MIT
//! The two databases: `userdata.db`, what only the user can recreate (playlists, edits, the
//! queue, settings; backed up, BAK-1), and `library.db`, what a scan rebuilds (attached as
//! `library`; not backed up, BAK-2). One connection sees both.
//!
//! Each file carries its schema version in `PRAGMA user_version` and is migrated on open,
//! one step per version. Timestamps are Unix seconds.

use std::path::Path;

use rusqlite::Connection;

/// A database failure. Not expected in normal use (disk full, corrupt file).
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    /// Written by a newer groovist (e.g. a restored backup): this build can't read it.
    #[error("database: {schema} is version {version}, newer than this app knows")]
    TooNew { schema: String, version: i64 },
    /// A checkpoint couldn't finish: another connection held the log.
    #[error("database: checkpoint didn't finish")]
    Busy,
}

/// `userdata.db` migrations: entry `n` takes the file from version `n` to `n + 1`.
const USERDATA: &[&str] = &[include_str!("db/userdata_v1.sql")];

/// `library.db` migrations (table names qualified with `library.`).
const LIBRARY: &[&str] = &[include_str!("db/library_v1.sql")];

/// The app's databases on one connection.
#[derive(Debug)]
pub struct Db {
    conn: Connection,
}

impl Db {
    /// Opens (creating if needed) `userdata.db` in `userdata_dir` and `library.db` in
    /// `library_dir`, and migrates both. On Android, `userdata_dir` is the backed-up files
    /// directory and `library_dir` the no-backup one.
    ///
    /// # Errors
    /// If a file can't be opened or migrated.
    pub fn open(userdata_dir: &Path, library_dir: &Path) -> Result<Self, DbError> {
        let conn = Connection::open(userdata_dir.join("userdata.db"))?;
        conn.execute(
            "ATTACH DATABASE ?1 AS library",
            [library_dir.join("library.db").to_string_lossy()],
        )?;
        // WAL: readers don't block the writer. Ignored for in-memory databases.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(Some("library"), "journal_mode", "WAL")?;
        Self::init(conn)
    }

    /// Both databases in memory, for tests.
    ///
    /// # Errors
    /// Only if SQLite itself fails.
    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        conn.execute("ATTACH DATABASE ':memory:' AS library", [])?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, DbError> {
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&conn, "main", USERDATA)?;
        migrate(&conn, "library", LIBRARY)?;
        Ok(Self { conn })
    }

    /// Moves `userdata.db`'s write-ahead log into the file and empties it, so a backup of
    /// the file alone has everything (BAK-3). Called when the app goes to the background.
    ///
    /// # Errors
    /// If SQLite fails, or another connection kept it from finishing.
    pub fn checkpoint(&mut self) -> Result<(), DbError> {
        let busy: i64 = self
            .conn
            .query_row("PRAGMA main.wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy != 0 {
            return Err(DbError::Busy);
        }
        Ok(())
    }

    /// Reads a setting; `None` if it was never set.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT value FROM setting WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        Ok(match rows.next()? {
            Some(row) => Some(row.get(0)?),
            None => None,
        })
    }

    /// Stores a setting, replacing any earlier value.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO setting (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

/// Runs the steps of `schema` past its `user_version`, each in its own transaction (a
/// failed step rolls back).
fn migrate(conn: &Connection, schema: &str, steps: &[&str]) -> Result<(), DbError> {
    let version: i64 = conn.pragma_query_value(Some(schema), "user_version", |r| r.get(0))?;
    let done = usize::try_from(version)
        .ok()
        .filter(|&v| v <= steps.len())
        .ok_or_else(|| DbError::TooNew {
            schema: schema.to_owned(),
            version,
        })?;
    for (i, step) in steps.iter().enumerate().skip(done) {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(step)?;
        tx.pragma_update(
            Some(schema),
            "user_version",
            i64::try_from(i + 1).unwrap_or(i64::MAX),
        )?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(db: &Db, schema: &str) -> Vec<String> {
        let mut stmt = db
            .conn
            .prepare(&format!(
                "SELECT name FROM {schema}.sqlite_master WHERE type = 'table' ORDER BY name"
            ))
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn version(db: &Db, schema: &str) -> i64 {
        db.conn
            .pragma_query_value(Some(schema), "user_version", |r| r.get(0))
            .unwrap()
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("groovist-db-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_both_schemas() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(
            tables(&db, "main"),
            [
                "edit",
                "folder",
                "playlist",
                "playlist_entry",
                "queue_block",
                "queue_state",
                "queue_track",
                "setting",
                "track_ref"
            ]
        );
        assert_eq!(tables(&db, "library"), ["album", "artist", "tag", "track"]);
        assert_eq!(version(&db, "main"), 1);
        assert_eq!(version(&db, "library"), 1);
    }

    #[test]
    fn userdata_and_library_live_in_their_own_files_and_survive_reopening() {
        let user = temp_dir("user");
        let lib = temp_dir("lib");
        {
            let db = Db::open(&user, &lib).unwrap();
            db.set_setting("accent", "blue").unwrap();
            db.conn
                .execute_batch(
                    "INSERT INTO library.track (folder, rel_path, size, mtime_ms)
                       VALUES ('primary:Music', 'a/01.flac', 1, 2);",
                )
                .unwrap();
        }
        assert!(user.join("userdata.db").exists());
        assert!(!user.join("library.db").exists());
        assert!(lib.join("library.db").exists());
        let db = Db::open(&user, &lib).unwrap();
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("blue"));
        let tracks: i64 = db
            .conn
            .query_row("SELECT count(*) FROM library.track", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tracks, 1);
        // A lost library.db is rebuilt empty; the user's data stays.
        drop(db);
        std::fs::remove_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        let db = Db::open(&user, &lib).unwrap();
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("blue"));
    }

    #[test]
    fn settings_replace_and_default_to_none() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.setting("accent").unwrap(), None);
        db.set_setting("accent", "blue").unwrap();
        db.set_setting("accent", "lime").unwrap();
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("lime"));
    }

    #[test]
    fn checkpoint_empties_the_log() {
        let user = temp_dir("ckpt-user");
        let lib = temp_dir("ckpt-lib");
        let mut db = Db::open(&user, &lib).unwrap();
        db.set_setting("k", "v").unwrap();
        let wal = user.join("userdata.db-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0);
        db.checkpoint().unwrap();
        assert_eq!(std::fs::metadata(&wal).unwrap().len(), 0);
    }

    #[test]
    fn checkpoint_reports_a_busy_log() {
        let user = temp_dir("busy-user");
        let lib = temp_dir("busy-lib");
        let mut db = Db::open(&user, &lib).unwrap();
        db.set_setting("k", "v").unwrap();
        // A reader holding a snapshot keeps the log from being emptied.
        let reader = Connection::open(user.join("userdata.db")).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM setting", [], |r| r.get(0))
            .unwrap();
        db.set_setting("k", "w").unwrap();
        assert!(matches!(db.checkpoint(), Err(DbError::Busy)));
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let user = temp_dir("new-user");
        let lib = temp_dir("new-lib");
        drop(Db::open(&user, &lib).unwrap());
        let conn = Connection::open(user.join("userdata.db")).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        drop(conn);
        let err = Db::open(&user, &lib).unwrap_err();
        assert!(matches!(err, DbError::TooNew { version: 99, .. }), "{err}");
        assert_eq!(
            err.to_string(),
            "database: main is version 99, newer than this app knows"
        );
    }

    #[test]
    fn queue_blocks_must_say_what_they_hold() {
        let db = Db::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO track_ref (id, folder, rel_path) VALUES (1, 'primary:Music', 'a.flac');
                 INSERT INTO playlist (id, name, created_at) VALUES (1, 'p', 0);
                 INSERT INTO queue_block (position, kind, track_ref_id) VALUES (0, 'album', 1);
                 INSERT INTO queue_block (position, kind, playlist_id) VALUES (1, 'playlist', 1);
                 INSERT INTO queue_block (position, kind) VALUES (2, 'shuffle');
                 INSERT INTO queue_track (block, position, track_ref_id) VALUES (2, 0, 1);",
            )
            .unwrap();
        for bad in [
            "INSERT INTO queue_block (position, kind) VALUES (9, 'album')",
            "INSERT INTO queue_block (position, kind, track_ref_id) VALUES (9, 'playlist', 1)",
            "INSERT INTO queue_block (position, kind, track_ref_id) VALUES (9, 'shuffle', 1)",
            "INSERT INTO queue_block (position, kind) VALUES (9, 'song')",
        ] {
            assert!(db.conn.execute(bad, []).is_err(), "{bad}");
        }
        // Deleting a playlist takes its queued block with it; a block's tracks go with it.
        db.conn
            .execute_batch(
                "DELETE FROM playlist WHERE id = 1; DELETE FROM queue_block WHERE position = 2;",
            )
            .unwrap();
        let left: i64 = db
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM queue_block) + (SELECT count(*) FROM queue_track)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 1);
    }

    #[test]
    fn a_referenced_track_ref_cant_be_deleted_but_its_edits_go_with_it() {
        let db = Db::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO track_ref (id, folder, rel_path) VALUES (1, 'f', 'a.flac'), (2, 'f', 'b.flac');
                 INSERT INTO edit (track_ref_id, field, value, original, edited_at)
                   VALUES (1, 'ALBUM', '[\"New\"]', '[\"Old\"]', 0);
                 INSERT INTO playlist (id, name, created_at) VALUES (1, 'p', 0);
                 INSERT INTO playlist_entry (playlist_id, position, kind, track_ref_id, title, artist)
                   VALUES (1, 0, 'track', 2, 'B', 'X');",
            )
            .unwrap();
        db.conn
            .execute("DELETE FROM track_ref WHERE id = 1", [])
            .unwrap();
        let edits: i64 = db
            .conn
            .query_row("SELECT count(*) FROM edit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(edits, 0);
        assert!(
            db.conn
                .execute("DELETE FROM track_ref WHERE id = 2", [])
                .is_err()
        );
    }
}
