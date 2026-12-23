// SPDX-License-Identifier: MIT
//! After a restore (BAK-4, BAK-5): the backed-up `userdata.db` comes back without the
//! library, and the user picks the music folders again. Once they're scanned, every saved
//! track reference is matched to the library by path, else by content hash (a moved or
//! renamed file, or a folder picked from a new place), and moved references are rewritten
//! so later lookups find them by path. The report says how much was found.

use rusqlite::params;

use crate::db::{Db, DbError};
use crate::playlist::Found;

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
