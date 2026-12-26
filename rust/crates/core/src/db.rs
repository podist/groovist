// SPDX-License-Identifier: MIT
//! The two databases: `userdata.db`, what only the user can recreate (playlists, edits, the
//! queue, settings; backed up, BAK-1), and `library.db`, what a scan rebuilds (attached as
//! `library`; not backed up, BAK-2). One connection sees both.
//!
//! `userdata.db` keeps SQLite's rollback journal rather than WAL: every committed write is in
//! the file itself, so the copy backup takes is complete whenever it runs, with no log to
//! checkpoint first (BAK-3) and no stale log to replay over a restored file. `library.db`
//! uses WAL, and is deleted and recreated empty if it is unreadable or from a newer version.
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
    /// A file to import that isn't a groovist export.
    #[error("not a groovist library export")]
    NotAnExport,
    /// `library.db` couldn't be removed to be rebuilt.
    #[error("database: couldn't rebuild the library: {0}")]
    Rebuild(#[from] std::io::Error),
}

/// `userdata.db` migrations: entry `n` takes the file from version `n` to `n + 1`.
pub(crate) const USERDATA: &[&str] = &[
    include_str!("db/userdata_v1.sql"),
    include_str!("db/userdata_v2.sql"),
    include_str!("db/userdata_v3.sql"),
    include_str!("db/userdata_v4.sql"),
    include_str!("db/userdata_v5.sql"),
];

/// `library.db` migrations (table names qualified with `library.`).
const LIBRARY: &[&str] = &[
    include_str!("db/library_v1.sql"),
    include_str!("db/library_v2.sql"),
    include_str!("db/library_v3.sql"),
    include_str!("db/library_v4.sql"),
    include_str!("db/library_v5.sql"),
    include_str!("db/library_v6.sql"),
    include_str!("db/library_v7.sql"),
    include_str!("db/library_v8.sql"),
    include_str!("db/library_v9.sql"),
    include_str!("db/library_v10.sql"),
    include_str!("db/library_v11.sql"),
    include_str!("db/library_v12.sql"),
    include_str!("db/library_v13.sql"),
    include_str!("db/library_v14.sql"),
];

/// The app's databases on one connection.
#[derive(Debug)]
pub struct Db {
    pub(crate) conn: Connection,
    /// Search's index, built on demand; a regroup drops it.
    pub(crate) search: Option<crate::library::SearchIndex>,
    /// The queue's first block as last saved or loaded (`None` inside: the queue was empty),
    /// and whether it's saved as the current block; `None` if the saved place is out of date.
    /// A position save checks it to know whether the saved place still holds.
    pub(crate) saved_block: Option<(Option<u64>, bool)>,
    /// The saved `queue_block` row of each queued block (by its id in the queue), as last
    /// saved or loaded: a rescan that gives an album's files new ids finds it again by it.
    pub(crate) saved_rows: std::collections::HashMap<u64, i64>,
}

impl Db {
    /// Opens (creating if needed) `userdata.db` in `userdata_dir` and `library.db` in
    /// `library_dir`, and migrates both. On Android, `userdata_dir` is the backed-up files
    /// directory and `library_dir` the no-backup one.
    ///
    /// # Errors
    /// If `userdata.db` can't be opened or migrated, or `library.db` can't be created.
    pub fn open(userdata_dir: &Path, library_dir: &Path) -> Result<Self, DbError> {
        let conn = Connection::open(userdata_dir.join("userdata.db"))?;
        natural_collation(&conn)?;
        // Set every time: the mode is stored in the file, and a file restored from another
        // build could be in WAL mode. Switching also folds any log into the file.
        conn.pragma_update(None, "journal_mode", "DELETE")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&conn, "main", USERDATA)?;
        let library = library_dir.join("library.db");
        if attach_library(&conn, &library).is_err() {
            // Unreadable, damaged or newer: it only holds what a scan rebuilds.
            let _ = conn.execute("DETACH DATABASE library", []);
            for suffix in ["", "-wal", "-shm"] {
                let mut name = library.clone().into_os_string();
                name.push(suffix);
                match std::fs::remove_file(&name) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            attach_library(&conn, &library)?;
        }
        Ok(Self {
            conn,
            search: None,
            saved_block: None,
            saved_rows: std::collections::HashMap::new(),
        })
    }

    /// Both databases in memory, for tests.
    ///
    /// # Errors
    /// Only if SQLite itself fails.
    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        natural_collation(&conn)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&conn, "main", USERDATA)?;
        conn.execute("ATTACH DATABASE ':memory:' AS library", [])?;
        migrate(&conn, "library", LIBRARY)?;
        Ok(Self {
            conn,
            search: None,
            saved_block: None,
            saved_rows: std::collections::HashMap::new(),
        })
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

/// Attaches `library.db` at `path` as `library`, in WAL mode, and migrates it.
/// `COLLATE natural_order`: numbers in names compare as numbers (`2 Song` before `10 Song`), so
/// unnumbered tracks named by number play in order.
fn natural_collation(conn: &Connection) -> Result<(), DbError> {
    conn.create_collation("natural_order", crate::health::natural)?;
    Ok(())
}

fn attach_library(conn: &Connection, path: &Path) -> Result<(), DbError> {
    conn.execute("ATTACH DATABASE ?1 AS library", [path.to_string_lossy()])?;
    // WAL: the scanner's writes don't block readers. Also the first read of the file, so a
    // damaged one fails here.
    conn.pragma_update(Some("library"), "journal_mode", "WAL")?;
    // A commit doesn't wait for the disk, only a checkpoint does: the scan stores each track
    // in its own transaction, and waiting on each made a 10,000-track first scan take minutes
    // (PRF-1). Still safe from corruption; a power cut can lose the last tracks stored, which
    // the next scan reads again.
    conn.pragma_update(Some("library"), "synchronous", "NORMAL")?;
    migrate(conn, "library", LIBRARY)
}

/// Runs the steps of `schema` past its `user_version`, each in its own transaction (a
/// failed step rolls back).
pub(crate) fn migrate(conn: &Connection, schema: &str, steps: &[&str]) -> Result<(), DbError> {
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

/// For tests: `doc_id` is a picked folder, so a regroup keeps its files.
#[cfg(test)]
impl Db {
    pub(crate) fn picked(&self, doc_id: &str) {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO folder (doc_id, tree_uri, added_at) VALUES (?1, '', 0)",
                [doc_id],
            )
            .unwrap();
    }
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

    fn count(db: &Db, sql: &str) -> i64 {
        db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// A fresh pair of directories: (userdata, library).
    fn dirs(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("groovist-db-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (user, lib) = (root.join("files"), root.join("no_backup"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        (user, lib)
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
                "setting",
                "sqlite_sequence",
                "track_ref"
            ]
        );
        assert_eq!(
            tables(&db, "library"),
            [
                "album",
                "album_artist",
                "artist",
                "artist_photo",
                "cover_image",
                "document",
                "file_tag",
                "image",
                "lyrics_file",
                "net_cache",
                "request_log",
                "tag",
                "track",
                "unreadable"
            ]
        );
        assert_eq!(version(&db, "main"), 5);
        assert_eq!(version(&db, "library"), 14);
    }

    #[test]
    fn userdata_and_library_live_in_their_own_files_and_survive_reopening() {
        let (user, lib) = dirs("files");
        {
            let db = Db::open(&user, &lib).unwrap();
            db.set_setting("accent", "blue").unwrap();
            db.conn
                .execute(
                    "INSERT INTO library.track (folder, rel_path, size, mtime_ms)
                       VALUES ('primary:Music', 'a/01.flac', 1, 2)",
                    [],
                )
                .unwrap();
        }
        assert!(user.join("userdata.db").exists());
        assert!(!user.join("library.db").exists());
        assert!(lib.join("library.db").exists());
        let db = Db::open(&user, &lib).unwrap();
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("blue"));
        assert_eq!(count(&db, "SELECT count(*) FROM library.track"), 1);
    }

    #[test]
    fn userdata_writes_are_in_the_file_itself() {
        let (user, lib) = dirs("journal");
        let db = Db::open(&user, &lib).unwrap();
        db.set_setting("accent", "blue").unwrap();
        let mode: String = db
            .conn
            .pragma_query_value(Some("main"), "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        assert!(!user.join("userdata.db-wal").exists());
        // A copy of the file alone, as backup takes it, has the write.
        let copy = user.join("copy.db");
        std::fs::copy(user.join("userdata.db"), &copy).unwrap();
        let value: String = Connection::open(&copy)
            .unwrap()
            .query_row("SELECT value FROM setting WHERE key = 'accent'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(value, "blue");
        let lib_mode: String = db
            .conn
            .pragma_query_value(Some("library"), "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(lib_mode, "wal");
        // 1 is NORMAL.
        let sync: i64 = db
            .conn
            .pragma_query_value(Some("library"), "synchronous", |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 1);
    }

    #[test]
    fn a_userdata_file_in_wal_mode_is_switched_back_with_its_log_folded_in() {
        let (src, _) = dirs("wal-src");
        let (user, lib) = dirs("from-wal");
        drop(Db::open(&src, &lib).unwrap());
        // A file left in WAL mode with a write still only in its log (as from an older build),
        // copied while the log holds it.
        let conn = Connection::open(src.join("userdata.db")).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
            .unwrap();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        conn.execute("INSERT INTO setting VALUES ('accent', 'red')", [])
            .unwrap();
        for name in ["userdata.db", "userdata.db-wal"] {
            std::fs::copy(src.join(name), user.join(name)).unwrap();
        }
        drop(conn);
        let db = Db::open(&user, &lib).unwrap();
        let mode: String = db
            .conn
            .pragma_query_value(Some("main"), "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("red"));
        assert!(!user.join("userdata.db-wal").exists());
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
    fn a_newer_userdata_is_refused() {
        let (user, lib) = dirs("new-user");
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
    fn a_newer_or_damaged_library_is_rebuilt_and_userdata_kept() {
        let (user, lib) = dirs("rebuild");
        let file = lib.join("library.db");
        {
            let db = Db::open(&user, &lib).unwrap();
            db.set_setting("accent", "blue").unwrap();
            db.conn
                .execute(
                    "INSERT INTO library.track (folder, rel_path, size, mtime_ms) VALUES ('f', 'a', 1, 2)",
                    [],
                )
                .unwrap();
        }
        let conn = Connection::open(&file).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        drop(conn);
        let db = Db::open(&user, &lib).unwrap();
        assert_eq!(version(&db, "library"), 14);
        assert_eq!(count(&db, "SELECT count(*) FROM library.track"), 0);
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("blue"));
        drop(db);

        std::fs::write(&file, b"this is not a database, just bytes, enough of them").unwrap();
        let db = Db::open(&user, &lib).unwrap();
        assert_eq!(
            tables(&db, "library"),
            [
                "album",
                "album_artist",
                "artist",
                "artist_photo",
                "cover_image",
                "document",
                "file_tag",
                "image",
                "lyrics_file",
                "net_cache",
                "request_log",
                "tag",
                "track",
                "unreadable"
            ]
        );
        assert_eq!(db.setting("accent").unwrap().as_deref(), Some("blue"));
    }

    #[test]
    fn a_library_that_cant_be_removed_is_an_error() {
        let (user, lib) = dirs("stuck");
        // A directory where library.db should be: unreadable, and remove_file can't delete it.
        std::fs::create_dir_all(lib.join("library.db")).unwrap();
        let err = Db::open(&user, &lib).unwrap_err();
        assert!(matches!(err, DbError::Rebuild(_)), "{err}");
    }

    #[test]
    fn v4_keeps_the_saved_queue() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&conn, "main", &USERDATA[..3]).unwrap();
        conn.execute_batch(
            "INSERT INTO track_ref (id, folder, rel_path) VALUES (1, 'primary:Music', 'a.flac');
             INSERT INTO queue_block (id, position, kind, track_ref_id, title, artist, mb_release_id)
               VALUES (5, 0, 'album', 1, 'A', 'X', 'MB');
             INSERT INTO queue_block (id, position, kind) VALUES (6, 1, 'shuffle');
             UPDATE queue_state SET block_id = 5, track = 2, position_ms = 70;",
        )
        .unwrap();
        migrate(&conn, "main", USERDATA).unwrap();
        let state: (i64, i64, i64) = conn
            .query_row(
                "SELECT block_id, track, position_ms FROM queue_state",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(state, (5, 2, 70));
        let album: (String, String) = conn
            .query_row(
                "SELECT kind, mb_release_id FROM queue_block WHERE id = 5",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(album, ("album".into(), "MB".into()));
        conn.execute(
            "INSERT INTO queue_block (position, kind, track_ref_id) VALUES (2, 'track', 1)",
            [],
        )
        .unwrap();
        // Still cleared when its block goes.
        conn.execute("DELETE FROM queue_block WHERE id = 5", [])
            .unwrap();
        let cleared: Option<i64> = conn
            .query_row("SELECT block_id FROM queue_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cleared, None);
    }

    #[test]
    fn queue_blocks_must_say_what_they_hold() {
        let db = Db::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO track_ref (id, folder, rel_path) VALUES (1, 'primary:Music', 'a.flac');
                 INSERT INTO playlist (id, name, created_at) VALUES (1, 'p', 0);
                 INSERT INTO queue_block (id, position, kind, track_ref_id, title, artist)
                   VALUES (1, 0, 'album', 1, 'A', 'X');
                 INSERT INTO queue_block (id, position, kind, playlist_id) VALUES (2, 1, 'playlist', 1);
                 INSERT INTO queue_block (id, position, kind) VALUES (3, 2, 'shuffle');
                 INSERT INTO queue_block (id, position, kind, track_ref_id) VALUES (4, 3, 'track', 1);
                 UPDATE queue_state SET block_id = 2;",
            )
            .unwrap();
        for bad in [
            "INSERT INTO queue_block (position, kind) VALUES (9, 'album')",
            "INSERT INTO queue_block (position, kind, track_ref_id) VALUES (9, 'album', 1)",
            "INSERT INTO queue_block (position, kind, track_ref_id, title, artist) VALUES (9, 'playlist', 1, 'A', 'X')",
            "INSERT INTO queue_block (position, kind, track_ref_id, title, artist) VALUES (9, 'shuffle', 1, 'A', 'X')",
            "INSERT INTO queue_block (position, kind) VALUES (9, 'song')",
            "INSERT INTO queue_block (position, kind) VALUES (9, 'track')",
        ] {
            assert!(db.conn.execute(bad, []).is_err(), "{bad}");
        }
        // Deleting a playlist takes its queued block with it (and clears the current block).
        db.conn
            .execute_batch(
                "DELETE FROM playlist WHERE id = 1; DELETE FROM queue_block WHERE id IN (3, 4);",
            )
            .unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM queue_block"), 1);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM queue_state WHERE block_id IS NULL"
            ),
            1
        );
    }

    #[test]
    fn entries_reorder_by_shifting_positions() {
        let db = Db::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO track_ref (id, folder, rel_path) VALUES (1, 'f', 'a.flac');
                 INSERT INTO playlist (id, name, created_at) VALUES (1, 'p', 0);
                 INSERT INTO playlist_entry (playlist_id, position, kind, track_ref_id, title, artist)
                   VALUES (1, 0, 'track', 1, 'a', 'x'), (1, 1, 'track', 1, 'b', 'x'), (1, 2, 'track', 1, 'c', 'x');
                 UPDATE playlist_entry SET position = position + 1 WHERE playlist_id = 1 AND position >= 0;
                 INSERT INTO playlist_entry (playlist_id, position, kind, track_ref_id, title, artist, mb_release_id)
                   VALUES (1, 0, 'album', 1, 'An Album', 'An Artist', 'mbid');",
            )
            .unwrap();
        let titles: Vec<String> = db
            .conn
            .prepare("SELECT title FROM playlist_entry WHERE playlist_id = 1 ORDER BY position")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(titles, ["An Album", "a", "b", "c"]);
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
        assert_eq!(count(&db, "SELECT count(*) FROM edit"), 0);
        assert!(
            db.conn
                .execute("DELETE FROM track_ref WHERE id = 2", [])
                .is_err()
        );
    }
}
