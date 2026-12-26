// SPDX-License-Identifier: MIT
//! The music folders the user picked (LIB-1). Each is kept by a key made of its provider's
//! authority and its tree document ID (`com.android.externalstorage.documents/primary:Music`),
//! which a restore keeps, with the tree URI to open it, which needs the user's permission
//! again after a restore.

use rusqlite::params;

use crate::db::{Db, DbError};

/// A picked folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// The folder's key, `authority/documentId`: the key of its tracks too.
    pub doc_id: String,
    /// The `content://` tree URI the folder picker returned.
    pub tree_uri: String,
}

impl Db {
    /// Adds a picked folder, or updates its URI if it was picked before (after a restore,
    /// the same folder comes back with a new grant).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn add_folder(&self, folder: &Folder, now: i64) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO folder (doc_id, tree_uri, added_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (doc_id) DO UPDATE SET tree_uri = excluded.tree_uri",
            params![folder.doc_id, folder.tree_uri, now],
        )?;
        Ok(())
    }

    /// The picked folders, oldest first.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn folders(&self) -> Result<Vec<Folder>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT doc_id, tree_uri FROM folder ORDER BY added_at, doc_id")?;
        let rows = stmt.query_map([], |r| {
            Ok(Folder {
                doc_id: r.get(0)?,
                tree_uri: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Removes a folder and its tracks from the library. What the user made that points at
    /// them (playlist entries, edits) stays, shown as missing (PLS-4).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn remove_folder(&mut self, doc_id: &str) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM library.track WHERE folder = ?1", [doc_id])?;
        tx.execute("DELETE FROM library.unreadable WHERE folder = ?1", [doc_id])?;
        tx.execute("DELETE FROM library.image WHERE folder = ?1", [doc_id])?;
        tx.execute(
            "DELETE FROM library.lyrics_file WHERE folder = ?1",
            [doc_id],
        )?;
        tx.execute("DELETE FROM library.document WHERE folder = ?1", [doc_id])?;
        tx.execute("DELETE FROM folder WHERE doc_id = ?1", [doc_id])?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{self, Entry};

    fn folder(doc_id: &str, tree_uri: &str) -> Folder {
        Folder {
            doc_id: doc_id.to_owned(),
            tree_uri: tree_uri.to_owned(),
        }
    }

    #[test]
    fn adds_lists_and_repicks() {
        let db = Db::open_in_memory().unwrap();
        db.add_folder(&folder("primary:Music", "content://a"), 2)
            .unwrap();
        db.add_folder(&folder("primary:More", "content://b"), 1)
            .unwrap();
        // Picked again (after a restore): a new URI, the same place in the list.
        db.add_folder(&folder("primary:Music", "content://c"), 3)
            .unwrap();
        assert_eq!(
            db.folders().unwrap(),
            [
                folder("primary:More", "content://b"),
                folder("primary:Music", "content://c")
            ]
        );
    }

    #[test]
    fn a_regroup_forgets_what_a_power_cut_brought_back() {
        let mut db = Db::open_in_memory().unwrap();
        db.add_folder(&folder("f", "content://f"), 1).unwrap();
        db.add_folder(&folder("g", "content://g"), 1).unwrap();
        let track = scan::Track {
            codec: "flac".into(),
            duration_ms: 1,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            tags: vec![("TITLE".into(), "x".into()), ("ARTIST".into(), "y".into())],
            content_hash: Vec::new(),
            picture: None,
            cover: None,
        };
        let e = Entry {
            rel_path: "1.flac".into(),
            size: 1,
            mtime_ms: 1,
        };
        for f in ["f", "g"] {
            db.store_track(f, &e, &track).unwrap();
            db.store_unreadable(
                f,
                &Entry {
                    rel_path: "2.flac".into(),
                    ..e.clone()
                },
            )
            .unwrap();
            db.store_image(
                f,
                &Entry {
                    rel_path: "cover.jpg".into(),
                    ..e.clone()
                },
                &[1; 16],
            )
            .unwrap();
            db.store_lyrics_file(
                f,
                &Entry {
                    rel_path: "1.lrc".into(),
                    ..e.clone()
                },
                "[00:01]x",
            )
            .unwrap();
        }
        // The folder's removal reached the disk, its files' didn't.
        db.conn
            .execute("DELETE FROM folder WHERE doc_id = 'f'", [])
            .unwrap();
        db.regroup().unwrap();
        let left: Vec<String> = db
            .conn
            .prepare(
                "SELECT folder FROM library.track UNION ALL SELECT folder FROM library.unreadable
                 UNION ALL SELECT folder FROM library.image
                 UNION ALL SELECT folder FROM library.lyrics_file",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, ["g", "g", "g", "g"]);
        assert_eq!(
            db.albums(crate::library::AlbumSort::Year, false)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn removing_a_folder_forgets_its_tracks_only() {
        let mut db = Db::open_in_memory().unwrap();
        db.add_folder(&folder("f", "content://f"), 1).unwrap();
        db.add_folder(&folder("g", "content://g"), 1).unwrap();
        let track = scan::Track {
            codec: "flac".into(),
            duration_ms: 1,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            tags: vec![("TITLE".into(), "x".into()), ("ARTIST".into(), "y".into())],
            content_hash: Vec::new(),
            picture: None,
            cover: None,
        };
        let e = Entry {
            rel_path: "1.flac".into(),
            size: 1,
            mtime_ms: 1,
        };
        db.store_track("f", &e, &track).unwrap();
        db.store_track("g", &e, &track).unwrap();
        db.store_unreadable(
            "f",
            &Entry {
                rel_path: "2.flac".into(),
                ..e.clone()
            },
        )
        .unwrap();
        let cover = Entry {
            rel_path: "cover.jpg".into(),
            ..e.clone()
        };
        db.store_image("f", &cover, &[1; 16]).unwrap();
        db.store_image("g", &cover, &[2; 16]).unwrap();
        let lyrics = Entry {
            rel_path: "1.lrc".into(),
            ..e.clone()
        };
        db.store_lyrics_file("f", &lyrics, "x").unwrap();
        db.store_lyrics_file("g", &lyrics, "x").unwrap();
        db.remove_folder("f").unwrap();
        assert_eq!(db.folders().unwrap(), [folder("g", "content://g")]);
        let left: Vec<String> = db
            .conn
            .prepare(
                "SELECT folder FROM library.track UNION ALL SELECT folder FROM library.unreadable
                 UNION ALL SELECT folder FROM library.image
                 UNION ALL SELECT folder FROM library.lyrics_file",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, ["g", "g", "g"]);
    }
}
