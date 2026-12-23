// SPDX-License-Identifier: MIT
//! After a restore (BAK-4, BAK-5): the backed-up `userdata.db` comes back without the
//! library, and the user picks the music folders again. Once they're scanned, every saved
//! track reference is matched to the library by path, else by content hash (a moved or
//! renamed file, or a folder picked from a new place), and moved references are rewritten
//! so later lookups find them by path. The report says how much was found.
//!
//! Export and import (BAK-6) carry the same data in a file the user keeps: an export is a
//! copy of `userdata.db`; an import replaces the playlists, edits and settings with the
//! file's, then rematches as after a restore. The folders stay as they are, and so does the
//! queue, except that a queued playlist plays on unsaved, as a deleted one does.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};

use crate::db::{Db, DbError, USERDATA, migrate};
use crate::playlist::{Found, LAST_ID};
use crate::queue_store::drop_unreferenced;

/// What the rematch found (BAK-5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchReport {
    /// Playlist entries, and how many were found.
    pub entries: u32,
    pub matched_entries: u32,
    /// Tag edits, and how many were found.
    pub edits: u32,
    pub matched_edits: u32,
    /// The playlist entries not found, in playlist and entry order.
    pub missing: Vec<MissingEntry>,
}

/// A playlist entry that wasn't found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingEntry {
    pub playlist: String,
    pub is_album: bool,
    pub title: String,
    pub artist: String,
}

impl Db {
    /// Matches every saved track reference to the library (BAK-4): one found by its content
    /// hash at another path is moved there (merged into the reference already there, if
    /// any). Then reports how many playlist entries and edits were found (BAK-5).
    ///
    /// # Errors
    /// If SQLite fails (nothing is rewritten).
    pub fn rematch(&mut self) -> Result<MatchReport, DbError> {
        let tx = self.conn.transaction()?;
        let moved: Vec<(i64, String, String)> = {
            // References not at a library track's path whose hash is a track's.
            let mut stmt = tx.prepare(
                "SELECT r.id, t.folder, t.rel_path
                 FROM track_ref r
                 JOIN library.track t ON t.id = (
                   SELECT id FROM library.track WHERE content_hash = r.content_hash
                   ORDER BY id LIMIT 1)
                 WHERE r.content_hash IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM library.track
                                   WHERE folder = r.folder AND rel_path = r.rel_path)",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?
        };
        for (id, folder, path) in moved {
            let there: Option<i64> = tx
                .query_row(
                    "SELECT id FROM track_ref WHERE folder = ?1 AND rel_path = ?2",
                    params![folder, path],
                    |r| r.get(0),
                )
                .ok();
            match there {
                Some(other) if other != id => {
                    // Two references to one file now: everything points at the one there.
                    for table in ["playlist_entry", "queue_block", "queue_state"] {
                        tx.execute(
                            &format!(
                                "UPDATE {table} SET track_ref_id = ?2 WHERE track_ref_id = ?1"
                            ),
                            params![id, other],
                        )?;
                    }
                    // An edit of the same field on both: the one already there stays.
                    tx.execute(
                        "UPDATE OR IGNORE edit SET track_ref_id = ?2 WHERE track_ref_id = ?1",
                        params![id, other],
                    )?;
                    tx.execute("DELETE FROM edit WHERE track_ref_id = ?1", [id])?;
                    tx.execute("DELETE FROM track_ref WHERE id = ?1", [id])?;
                }
                _ => {
                    tx.execute(
                        "UPDATE track_ref SET folder = ?2, rel_path = ?3 WHERE id = ?1",
                        params![id, folder, path],
                    )?;
                }
            }
        }
        tx.commit()?;
        self.report()
    }

    /// Writes the user's data to `path`, a new file (BAK-6).
    ///
    /// # Errors
    /// If SQLite fails, or `path` exists.
    pub fn export_userdata(&self, path: &Path) -> Result<(), DbError> {
        self.conn
            .execute("VACUUM main INTO ?1", [path.to_string_lossy()])?;
        Ok(())
    }

    /// Replaces the playlists, edits and settings with those of the export at `path`
    /// (BAK-6), which is migrated in place: pass a copy. Its playlists get new ids, so a
    /// queued playlist doesn't turn into another.
    ///
    /// # Errors
    /// [`DbError::NotAnExport`] if `path` isn't one; [`DbError::TooNew`] if a newer
    /// groovist wrote it; else if SQLite fails (nothing is changed).
    pub fn import_userdata(&mut self, path: &Path) -> Result<(), DbError> {
        {
            let file = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let tables: i64 = file
                .query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE type = 'table'
                     AND name IN ('playlist', 'playlist_entry', 'track_ref', 'edit', 'setting')",
                    [],
                    |r| r.get(0),
                )
                .map_err(|_| DbError::NotAnExport)?;
            if tables != 5 {
                return Err(DbError::NotAnExport);
            }
            migrate(&file, "main", USERDATA)?;
        }
        self.conn
            .execute("ATTACH DATABASE ?1 AS import", [path.to_string_lossy()])?;
        let imported = self.import_attached();
        self.conn.execute("DETACH DATABASE import", [])?;
        imported
    }

    fn import_attached(&mut self) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        // New ids above every one used here (as `create_playlist` gives them).
        let base: i64 = tx.query_row(
            "SELECT max(coalesce((SELECT max(id) FROM playlist), 0),
                        coalesce((SELECT CAST(value AS INTEGER) FROM setting WHERE key = ?1), 0))",
            [LAST_ID],
            |r| r.get(0),
        )?;
        tx.execute_batch(
            "DELETE FROM playlist;
             DELETE FROM edit;
             INSERT INTO track_ref (folder, rel_path, content_hash)
             SELECT folder, rel_path, content_hash FROM import.track_ref
             WHERE id IN (SELECT track_ref_id FROM import.playlist_entry
                          UNION SELECT track_ref_id FROM import.edit)
             ON CONFLICT (folder, rel_path)
             DO UPDATE SET content_hash = coalesce(track_ref.content_hash, excluded.content_hash);",
        )?;
        tx.execute(
            "INSERT INTO playlist (id, name, created_at)
             SELECT ?1 + id, name, created_at FROM import.playlist",
            [base],
        )?;
        tx.execute(
            "INSERT INTO playlist_entry
               (playlist_id, position, kind, track_ref_id, title, artist, mb_release_id)
             SELECT ?1 + e.playlist_id, e.position, e.kind, l.id, e.title, e.artist,
                    e.mb_release_id
             FROM import.playlist_entry e
             JOIN import.track_ref r ON r.id = e.track_ref_id
             JOIN track_ref l ON l.folder = r.folder AND l.rel_path = r.rel_path",
            [base],
        )?;
        tx.execute_batch(
            "INSERT INTO edit (track_ref_id, field, value, original, written, edited_at)
             SELECT l.id, e.field, e.value, e.original, e.written, e.edited_at
             FROM import.edit e
             JOIN import.track_ref r ON r.id = e.track_ref_id
             JOIN track_ref l ON l.folder = r.folder AND l.rel_path = r.rel_path;",
        )?;
        tx.execute("DELETE FROM setting WHERE key <> ?1", [LAST_ID])?;
        tx.execute(
            "INSERT INTO setting (key, value)
             SELECT key, value FROM import.setting WHERE key <> ?1",
            [LAST_ID],
        )?;
        tx.execute(
            "INSERT INTO setting (key, value)
             SELECT ?1, ?2 + max(id) FROM import.playlist HAVING count(*) > 0
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![LAST_ID, base],
        )?;
        drop_unreferenced(&tx)?;
        // The old playlists' saved queue blocks went with them: a queued one plays on
        // unsaved, as a deleted one does.
        tx.commit()?;
        Ok(())
    }

    /// How many playlist entries and edits the library has now.
    fn report(&self) -> Result<MatchReport, DbError> {
        let mut report = MatchReport {
            entries: 0,
            matched_entries: 0,
            edits: 0,
            matched_edits: 0,
            missing: Vec::new(),
        };
        let playlists: Vec<(i64, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, name FROM playlist ORDER BY name COLLATE NOCASE, id")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (id, name) in playlists {
            for saved in self.saved_entries(id)? {
                report.entries += 1;
                if matches!(self.find(&saved)?, Found::Missing) {
                    report.missing.push(MissingEntry {
                        playlist: name.clone(),
                        is_album: saved.is_album,
                        title: saved.key.title.unwrap_or_default(),
                        artist: saved.key.artist.unwrap_or_default(),
                    });
                } else {
                    report.matched_entries += 1;
                }
            }
        }
        let (edits, matched): (u32, u32) = self.conn.query_row(
            "SELECT count(*), coalesce(sum(EXISTS (
                 SELECT 1 FROM library.track t
                 WHERE (t.folder = r.folder AND t.rel_path = r.rel_path)
                    OR t.content_hash = r.content_hash)), 0)
             FROM edit e JOIN track_ref r ON r.id = e.track_ref_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        report.edits = edits;
        report.matched_edits = matched;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::Item;
    use crate::scan::{Entry, Track};

    fn store(db: &mut Db, folder: &str, path: &str, hash: &str, tags: &[(&str, &str)]) {
        let t = Track {
            codec: "flac".into(),
            duration_ms: 1000,
            sample_rate: Some(44_100),
            bit_depth: Some(16),
            channels: Some(2),
            bitrate: None,
            tags: tags
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            content_hash: hash.as_bytes().to_vec(),
            picture: None,
            cover: None,
        };
        let e = Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked(folder);
        db.store_track(folder, &e, &t).unwrap();
    }

    fn track(db: &Db, path: &str) -> i64 {
        db.conn
            .query_row(
                "SELECT id FROM library.track WHERE rel_path = ?1",
                [path],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Album "One" (a/1, a/2) and a single "Solo" (s/1), in folder `folder` under `prefix`.
    fn library(db: &mut Db, folder: &str, prefix: &str) {
        for n in ["1", "2"] {
            store(
                db,
                folder,
                &format!("{prefix}a/{n}.flac"),
                &format!("a{n}"),
                &[
                    ("ALBUM", "One"),
                    ("ALBUMARTIST", "Band"),
                    ("TRACKNUMBER", n),
                    ("TITLE", n),
                ],
            );
        }
        store(
            db,
            folder,
            &format!("{prefix}s/1.flac"),
            "s1",
            &[
                ("ALBUM", "Solo"),
                ("ALBUMARTIST", "Other"),
                ("TITLE", "solo"),
            ],
        );
        db.regroup().unwrap();
    }

    /// The library is lost (as after a restore): `library.db` isn't backed up.
    fn lose_library(db: &Db) {
        db.conn.execute("DELETE FROM library.track", []).unwrap();
        db.conn.execute("DELETE FROM library.album", []).unwrap();
    }

    #[test]
    fn a_moved_folder_is_found_by_hash_and_rewritten() {
        let mut db = Db::open_in_memory().unwrap();
        library(&mut db, "old", "");
        let p = db.create_playlist("p", 1).unwrap();
        let one: i64 = db
            .conn
            .query_row(
                "SELECT id FROM library.album WHERE title = 'One'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.add_to_playlist(p, &[Item::Album(one), Item::Track(track(&db, "s/1.flac"))])
            .unwrap();
        lose_library(&db);
        // Nothing scanned yet: nothing found.
        let r = db.rematch().unwrap();
        assert_eq!((r.entries, r.matched_entries), (2, 0));
        assert_eq!(
            r.missing,
            [
                MissingEntry {
                    playlist: "p".into(),
                    is_album: true,
                    title: "One".into(),
                    artist: "Band".into()
                },
                MissingEntry {
                    playlist: "p".into(),
                    is_album: false,
                    title: "solo".into(),
                    artist: "Other".into()
                },
            ]
        );
        // The music picked from another place, one level down.
        library(&mut db, "new", "Music/");
        let r = db.rematch().unwrap();
        assert_eq!((r.entries, r.matched_entries, r.missing.len()), (2, 2, 0));
        let refs: Vec<(String, String)> = {
            let mut stmt = db
                .conn
                .prepare("SELECT folder, rel_path FROM track_ref ORDER BY rel_path")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(
            refs,
            [
                ("new".to_owned(), "Music/a/1.flac".to_owned()),
                ("new".to_owned(), "Music/s/1.flac".to_owned())
            ]
        );
    }

    #[test]
    fn references_to_one_file_merge() {
        let mut db = Db::open_in_memory().unwrap();
        library(&mut db, "old", "");
        let p = db.create_playlist("p", 1).unwrap();
        db.add_to_playlist(p, &[Item::Track(track(&db, "s/1.flac"))])
            .unwrap();
        // An edit on the old reference, and a second reference already at the new path.
        db.conn
            .execute(
                "INSERT INTO edit (track_ref_id, field, value, edited_at)
                 SELECT id, 'TITLE', '[\"x\"]', 0 FROM track_ref",
                [],
            )
            .unwrap();
        db.conn
            .execute("INSERT INTO track_ref (folder, rel_path, content_hash) VALUES ('new', 's/1.flac', NULL)", [])
            .unwrap();
        lose_library(&db);
        library(&mut db, "new", "");
        let r = db.rematch().unwrap();
        assert_eq!(
            (r.entries, r.matched_entries, r.edits, r.matched_edits),
            (1, 1, 1, 1)
        );
        let n: i64 = db
            .conn
            .query_row("SELECT count(*) FROM track_ref", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    /// BAK-2: 500 playlists of 30 tracks each (a reference each: no sharing), and an edit
    /// on 2,000 of them, stay well under 5 MB.
    #[test]
    fn userdata_stays_small() {
        let db = Db::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 15000)
                 INSERT INTO track_ref (folder, rel_path, content_hash)
                 SELECT 'primary:Music', printf('Some Artist Name %d/Some Album Title %d/%02d Some Track Title.flac', i / 300, i / 12, i % 12), randomblob(32) FROM n;
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
                 INSERT INTO playlist (name, created_at) SELECT printf('playlist %d', i), 0 FROM n;
                 INSERT INTO playlist_entry (playlist_id, position, kind, track_ref_id, title, artist)
                 SELECT (id - 1) / 30 + 1, (id - 1) % 30, 'track', id, 'Some Track Title', 'Some Artist Name'
                 FROM track_ref;
                 INSERT INTO edit (track_ref_id, field, value, original, edited_at)
                 SELECT id, 'GENRE', '[\"Post-hardcore\"]', '[\"Rock\"]', 0 FROM track_ref WHERE id <= 2000;
                 VACUUM;",
            )
            .unwrap();
        let bytes: i64 = db
            .conn
            .query_row(
                "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(bytes < 5_000_000, "{bytes} bytes");
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("groovist-restore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(db: &Db) -> Vec<(i64, String)> {
        db.playlists()
            .unwrap()
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect()
    }

    #[test]
    fn an_export_imports_into_another_install() {
        let dir = temp("export");
        // The old phone: a playlist with an album and a track, an edit and a setting.
        let mut old = Db::open_in_memory().unwrap();
        library(&mut old, "old", "");
        let p = old.create_playlist("trip", 1).unwrap();
        let one: i64 = old
            .conn
            .query_row(
                "SELECT id FROM library.album WHERE title = 'One'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        old.add_to_playlist(p, &[Item::Album(one), Item::Track(track(&old, "s/1.flac"))])
            .unwrap();
        old.conn
            .execute(
                "INSERT INTO edit (track_ref_id, field, value, edited_at)
                 SELECT id, 'GENRE', '[\"x\"]', 0 FROM track_ref WHERE rel_path = 's/1.flac'",
                [],
            )
            .unwrap();
        old.set_setting("accent", "lime").unwrap();
        let file = dir.join("groovist.db");
        old.export_userdata(&file).unwrap();
        // Not over a file that's there.
        assert!(old.export_userdata(&file).is_err());

        // The new phone: its music elsewhere, a playlist of its own (made and deleted, so
        // ids 1 and 2 are spent), and a setting of its own.
        let mut new = Db::open_in_memory().unwrap();
        library(&mut new, "new", "Music/");
        let mine = new.create_playlist("mine", 1).unwrap();
        new.delete_playlist(mine).unwrap();
        new.create_playlist("mine too", 1).unwrap();
        new.set_setting("album_sort", "year").unwrap();
        new.import_userdata(&file).unwrap();
        assert_eq!(names(&new), [(3, "trip".to_owned())]);
        assert_eq!(new.setting("accent").unwrap().as_deref(), Some("lime"));
        assert_eq!(new.setting("album_sort").unwrap(), None);
        // The next playlist made comes after the imported ones.
        assert_eq!(new.create_playlist("next", 2).unwrap(), 4);
        // Found by album identity and hash; the rematch rewrites them to their new paths.
        let r = new.rematch().unwrap();
        assert_eq!(
            (r.entries, r.matched_entries, r.edits, r.matched_edits),
            (2, 2, 1, 1)
        );
        assert!(
            new.playlist_page(3)
                .unwrap()
                .unwrap()
                .entries
                .iter()
                .all(|e| !e.missing)
        );

        // An empty export: no playlists, and the id counter stays.
        let empty = dir.join("empty.db");
        Db::open_in_memory()
            .unwrap()
            .export_userdata(&empty)
            .unwrap();
        new.import_userdata(&empty).unwrap();
        assert_eq!(names(&new), []);
        assert_eq!(new.create_playlist("after", 3).unwrap(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_not_an_export_is_refused() {
        let dir = temp("refused");
        let mut db = Db::open_in_memory().unwrap();
        db.create_playlist("kept", 1).unwrap();
        let text = dir.join("notes.txt");
        std::fs::write(
            &text,
            "not a database at all, just some text to fill a page",
        )
        .unwrap();
        assert!(matches!(
            db.import_userdata(&text),
            Err(DbError::NotAnExport)
        ));
        let other = dir.join("other.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE t (x)")
            .unwrap();
        assert!(matches!(
            db.import_userdata(&other),
            Err(DbError::NotAnExport)
        ));
        let newer = dir.join("newer.db");
        db.export_userdata(&newer).unwrap();
        Connection::open(&newer)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            db.import_userdata(&newer),
            Err(DbError::TooNew { .. })
        ));
        assert!(matches!(
            db.import_userdata(&dir.join("gone.db")),
            Err(DbError::Sql(_))
        ));
        assert_eq!(names(&db), [(1, "kept".to_owned())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_gone_is_reported() {
        let mut db = Db::open_in_memory().unwrap();
        library(&mut db, "f", "");
        let p = db.create_playlist("p", 1).unwrap();
        db.add_to_playlist(p, &[Item::Track(track(&db, "s/1.flac"))])
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO edit (track_ref_id, field, value, edited_at)
                 SELECT id, 'TITLE', NULL, 0 FROM track_ref",
                [],
            )
            .unwrap();
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path = 's/1.flac'", [])
            .unwrap();
        let r = db.rematch().unwrap();
        assert_eq!((r.matched_entries, r.edits, r.matched_edits), (0, 1, 0));
        assert_eq!(r.missing[0].title, "solo");
    }
}
