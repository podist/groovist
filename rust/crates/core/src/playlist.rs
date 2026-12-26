// SPDX-License-Identifier: MIT
//! Playlists (PLS-1 to PLS-4): named lists of whole albums and single tracks, in the order
//! the user set, kept in `userdata.db`.
//!
//! An album entry is stored as a queued album is (its identity and an anchor track), so it
//! follows the album through rescans and later edits (PLS-2); a track entry as a
//! `track_ref`. Entries whose album or file can't be found stay, shown as missing, until
//! the user removes them (PLS-4).

use rusqlite::{OptionalExtension, params};

use crate::db::{Db, DbError};
use crate::library::{fold, title_or_file_name};
use crate::queue::{BlockKind, NewBlock, Part};
use crate::queue_store::{AlbumKey, Ref, album_tracks, drop_unreferenced, int, track_ref};

/// Something to add to a playlist (PLS-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Album(i64),
    Track(i64),
}

/// A playlist in the list (the `playlists` page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistRow {
    pub id: i64,
    pub name: String,
    /// Its entries, missing ones included.
    pub items: u32,
    /// The length of what can be played.
    pub duration_ms: u64,
    /// The first four different covers, in entry order, for the mosaic.
    pub covers: Vec<Vec<u8>>,
}

/// One entry of a playlist as its page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistEntry {
    /// The entry itself, to select, move or remove.
    pub id: i64,
    /// A whole album, else a single track.
    pub is_album: bool,
    /// The album to open: the entry's album, or its track's; `None` if it's missing.
    pub album_id: Option<i64>,
    /// The track, for a track entry that's found.
    pub track_id: Option<i64>,
    /// Not found in the library (PLS-4): the title and artist are as last seen.
    pub missing: bool,
    pub title: String,
    pub artist: String,
    /// A track entry's album title.
    pub album: Option<String>,
    /// An album entry's year.
    pub year: Option<u32>,
    pub track_count: u32,
    pub duration_ms: u64,
    pub cover: Option<Vec<u8>>,
}

/// A playlist's page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistPage {
    pub id: i64,
    pub name: String,
    pub entries: Vec<PlaylistEntry>,
}

/// A saved entry: its row, whether it's an album, and what it names.
pub(crate) struct Saved {
    pub(crate) id: i64,
    pub(crate) is_album: bool,
    pub(crate) key: AlbumKey,
}

/// What a saved entry names in the library now.
pub(crate) enum Found {
    Album(i64),
    Track(i64),
    Missing,
}

impl Db {
    /// Every playlist, by name.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlists(&self) -> Result<Vec<PlaylistRow>, DbError> {
        let ids: Vec<(i64, String)> = {
            let mut stmt = self.conn.prepare("SELECT id, name FROM playlist")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let mut rows = Vec::new();
        for (id, name) in ids {
            let entries = self.entries(id)?;
            let mut covers: Vec<Vec<u8>> = Vec::new();
            for e in &entries {
                if let Some(c) = &e.cover
                    && covers.len() < MOSAIC
                    && !covers.contains(c)
                {
                    covers.push(c.clone());
                }
            }
            rows.push(PlaylistRow {
                id,
                name,
                items: u32::try_from(entries.len()).unwrap_or(u32::MAX),
                duration_ms: entries.iter().map(|e| e.duration_ms).sum(),
                covers,
            });
        }
        rows.sort_by(|a, b| fold(&a.name).cmp(&fold(&b.name)).then(a.id.cmp(&b.id)));
        Ok(rows)
    }

    /// A new, empty playlist named `name` (PLS-1); its id. Ids are never given out twice:
    /// a deleted playlist still queued must not become a new one.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn create_playlist(&mut self, name: &str, now: i64) -> Result<i64, DbError> {
        let tx = self.conn.transaction()?;
        let id: i64 = tx.query_row(
            "SELECT max(coalesce((SELECT max(id) FROM playlist), 0),
                        coalesce((SELECT CAST(value AS INTEGER) FROM setting WHERE key = ?1), 0))
                    + 1",
            [LAST_ID],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO playlist (id, name, created_at) VALUES (?1, ?2, ?3)",
            params![id, name, now],
        )?;
        tx.execute(
            "INSERT INTO setting (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![LAST_ID, id.to_string()],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Renames playlist `id` (PLS-1).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE playlist SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Deletes playlist `id` and its entries (PLS-1).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn delete_playlist(&mut self, id: i64) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM playlist WHERE id = ?1", [id])?;
        drop_unreferenced(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Adds `items` at the end of playlist `id`, in order (PLS-3); how many were added
    /// (albums or tracks gone from the library aren't).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn add_to_playlist(&mut self, id: i64, items: &[Item]) -> Result<u32, DbError> {
        let tx = self.conn.transaction()?;
        let mut position: i64 = tx.query_row(
            "SELECT coalesce(max(position), -1) + 1 FROM playlist_entry WHERE playlist_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let mut added = 0;
        for item in items {
            let inserted = match *item {
                Item::Album(album) => {
                    let anchor = match album_tracks(&tx, album)?.first() {
                        Some(&t) => track_ref(&tx, t)?,
                        None => None,
                    };
                    match anchor {
                        Some(anchor) => tx.execute(
                            "INSERT INTO playlist_entry
                               (playlist_id, position, kind, track_ref_id, title, artist,
                                mb_release_id)
                             SELECT ?1, ?2, 'album', ?3, title, artist, mb_release_id
                             FROM library.album WHERE id = ?4",
                            params![id, position, anchor, album],
                        )?,
                        None => 0,
                    }
                }
                Item::Track(track) => match track_ref(&tx, track)? {
                    Some(r) => {
                        let (title, artist) = track_names(&tx, track)?;
                        tx.execute(
                            "INSERT INTO playlist_entry
                               (playlist_id, position, kind, track_ref_id, title, artist)
                             VALUES (?1, ?2, 'track', ?3, ?4, ?5)",
                            params![id, position, r, title, artist],
                        )?
                    }
                    None => 0,
                },
            };
            if inserted > 0 {
                position += 1;
                added += 1;
            }
        }
        tx.commit()?;
        Ok(added)
    }

    /// Removes entries `entries` from playlist `id` (PLS-3).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn remove_entries(&mut self, id: i64, entries: &[i64]) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt =
                tx.prepare_cached("DELETE FROM playlist_entry WHERE playlist_id = ?1 AND id = ?2")?;
            for &e in entries {
                stmt.execute(params![id, e])?;
            }
        }
        drop_unreferenced(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Moves entries `entries` of playlist `id` one place up (toward the start) or down,
    /// keeping their order; one already at that end stays, and those behind it close up
    /// to it (PLS-3).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn move_entries(&mut self, id: i64, entries: &[i64], up: bool) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        let mut order: Vec<i64> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id FROM playlist_entry WHERE playlist_id = ?1 ORDER BY position, id",
            )?;
            stmt.query_map([id], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        moved(&mut order, entries, up);
        {
            let mut stmt =
                tx.prepare_cached("UPDATE playlist_entry SET position = ?2 WHERE id = ?1")?;
            for (position, e) in order.iter().enumerate() {
                stmt.execute(params![e, int(position)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Playlist `id`'s page; `None` if there's no such playlist.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlist_page(&self, id: i64) -> Result<Option<PlaylistPage>, DbError> {
        let Some(name) = self.playlist_name(id)? else {
            return Ok(None);
        };
        Ok(Some(PlaylistPage {
            id,
            name,
            entries: self.entries(id)?,
        }))
    }

    /// Playlist `id`'s name; `None` if there's no such playlist.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlist_name(&self, id: i64) -> Result<Option<String>, DbError> {
        Ok(self
            .conn
            .query_row("SELECT name FROM playlist WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Playlist `id` as one block (QUE-4): its entries in order, or shuffled from `seed`
    /// (QUE-6), each album whole and in track order; only those in `part`. A shuffle orders
    /// entries by a hash of the seed and each entry, so an edit to the playlist leaves the
    /// others' order alone. Missing entries are left out. `None` if there's no such playlist;
    /// it may have no tracks.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlist_block(
        &self,
        id: i64,
        seed: Option<u64>,
        part: Part,
    ) -> Result<Option<NewBlock>, DbError> {
        if self.playlist_name(id)?.is_none() {
            return Ok(None);
        }
        let mut found = Vec::new();
        for saved in self.saved_entries(id)? {
            found.push((saved.id, self.find(&saved)?));
        }
        if let Some(seed) = seed {
            found.sort_by_key(|&(entry, _)| mix(seed, entry));
        }
        found.retain(|&(entry, _)| part.holds(entry));
        let (mut tracks, mut albums, mut starts, mut entries) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (entry, f) in found {
            if !matches!(f, Found::Missing) {
                starts.push(tracks.len());
                entries.push(entry);
            }
            match f {
                Found::Album(album) => {
                    let t = album_tracks(&self.conn, album)?;
                    albums.extend(std::iter::repeat_n(true, t.len()));
                    tracks.extend(t);
                }
                Found::Track(track) => {
                    tracks.push(track);
                    albums.push(false);
                }
                Found::Missing => {}
            }
        }
        Ok(Some(NewBlock {
            kind: BlockKind::Playlist {
                id,
                seed,
                part,
                albums,
                starts,
                entries,
            },
            tracks,
        }))
    }

    /// Where entry `entry`'s tracks start in playlist `id`'s block (in order): the tracks of
    /// the found entries before it. `None` if it isn't in the playlist or is missing.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlist_start(&self, id: i64, entry: i64) -> Result<Option<usize>, DbError> {
        let mut at = 0;
        for saved in self.saved_entries(id)? {
            let found = self.find(&saved)?;
            if saved.id == entry {
                return Ok((!matches!(found, Found::Missing)).then_some(at));
            }
            at += match found {
                Found::Album(album) => album_tracks(&self.conn, album)?.len(),
                Found::Track(_) => 1,
                Found::Missing => 0,
            };
        }
        Ok(None)
    }

    /// Playlist `id`'s entries as its page shows them.
    fn entries(&self, id: i64) -> Result<Vec<PlaylistEntry>, DbError> {
        let mut out = Vec::new();
        for saved in self.saved_entries(id)? {
            let entry = match self.find(&saved)? {
                Found::Album(album) => self.album_entry(saved.id, album)?,
                Found::Track(track) => self.track_entry(saved.id, track)?,
                Found::Missing => None,
            };
            out.push(entry.unwrap_or_else(|| PlaylistEntry {
                id: saved.id,
                is_album: saved.is_album,
                album_id: None,
                track_id: None,
                missing: true,
                title: saved.key.title.unwrap_or_default(),
                artist: saved.key.artist.unwrap_or_default(),
                album: None,
                year: None,
                track_count: 0,
                duration_ms: 0,
                cover: None,
            }));
        }
        Ok(out)
    }

    /// Playlist `id`'s saved entries, in order.
    pub(crate) fn saved_entries(&self, id: i64) -> Result<Vec<Saved>, DbError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.kind = 'album', e.title, e.artist, e.mb_release_id,
                    r.folder, r.rel_path, r.content_hash
             FROM playlist_entry e JOIN track_ref r ON r.id = e.track_ref_id
             WHERE e.playlist_id = ?1 ORDER BY e.position, e.id",
        )?;
        Ok(stmt
            .query_map([id], |r| {
                Ok(Saved {
                    id: r.get(0)?,
                    is_album: r.get(1)?,
                    key: AlbumKey {
                        title: r.get(2)?,
                        artist: r.get(3)?,
                        mb_release_id: r.get(4)?,
                        anchor: Ref {
                            folder: r.get(5)?,
                            rel_path: r.get(6)?,
                            hash: r.get(7)?,
                        },
                    },
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// What `saved` names in the library now.
    pub(crate) fn find(&self, saved: &Saved) -> Result<Found, DbError> {
        Ok(if saved.is_album {
            match self.find_album(&saved.key)? {
                Some(album) if !album_tracks(&self.conn, album)?.is_empty() => Found::Album(album),
                _ => Found::Missing,
            }
        } else {
            self.track_of(&saved.key.anchor)?
                .map_or(Found::Missing, Found::Track)
        })
    }

    /// Entry `id`, album `album`.
    fn album_entry(&self, id: i64, album: i64) -> Result<Option<PlaylistEntry>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT title, artist, substr(sort_date, 1, 4), track_count, duration_ms, cover
                 FROM library.album WHERE id = ?1",
                [album],
                |r| {
                    Ok(PlaylistEntry {
                        id,
                        is_album: true,
                        album_id: Some(album),
                        track_id: None,
                        missing: false,
                        title: r.get(0)?,
                        artist: r.get(1)?,
                        album: None,
                        year: r.get::<_, Option<String>>(2)?.and_then(|y| y.parse().ok()),
                        track_count: r.get(3)?,
                        duration_ms: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                        cover: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Entry `id`, track `track`.
    fn track_entry(&self, id: i64, track: i64) -> Result<Option<PlaylistEntry>, DbError> {
        let (title, artist) = track_names(&self.conn, track)?;
        Ok(self
            .conn
            .query_row(
                "SELECT t.album_id, a.title, t.duration_ms, coalesce(a.cover, t.cover)
                 FROM library.track t LEFT JOIN library.album a ON a.id = t.album_id
                 WHERE t.id = ?1",
                [track],
                |r| {
                    Ok(PlaylistEntry {
                        id,
                        is_album: false,
                        album_id: r.get(0)?,
                        track_id: Some(track),
                        missing: false,
                        title,
                        artist,
                        album: r.get(1)?,
                        year: None,
                        track_count: 1,
                        duration_ms: u64::try_from(r.get::<_, Option<i64>>(2)?.unwrap_or(0))
                            .unwrap_or(0),
                        cover: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }
}

/// A track's title (TITLE, else the file name) and artist (its ARTIST values, else the
/// album's artist).
fn track_names(conn: &rusqlite::Connection, track: i64) -> Result<(String, String), DbError> {
    let (title, path, artist): (Option<String>, String, Option<String>) = conn.query_row(
        "SELECT (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                 ORDER BY ord LIMIT 1),
                t.rel_path,
                coalesce((SELECT group_concat(value, ', ') FROM
                            (SELECT value FROM library.tag WHERE track_id = t.id
                             AND field = 'ARTIST' ORDER BY ord)),
                         (SELECT artist FROM library.album WHERE id = t.album_id))
         FROM library.track t WHERE t.id = ?1",
        [track],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok((title_or_file_name(title, &path), artist.unwrap_or_default()))
}

/// `order` with `picked` moved one place up or down, keeping their order: each swaps with
/// the unpicked item before (or after) it; picked items already at that end stay.
fn moved(order: &mut [i64], picked: &[i64], up: bool) {
    if !up {
        order.reverse();
    }
    for i in 1..order.len() {
        if picked.contains(&order[i]) && !picked.contains(&order[i - 1]) {
            order.swap(i - 1, i);
        }
    }
    if !up {
        order.reverse();
    }
}

/// A well-spread hash of `seed` and entry `entry` (`SplitMix64`'s finalizer).
fn mix(seed: u64, entry: i64) -> u64 {
    let mut z = seed ^ u64::from_ne_bytes(entry.to_ne_bytes()).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Covers in a playlist's mosaic.
const MOSAIC: usize = 4;

/// The setting holding the last playlist id given out.
pub(crate) const LAST_ID: &str = "playlist_last_id";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    fn store(db: &mut Db, path: &str, tags: &[(&str, &str)]) {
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
            content_hash: path.as_bytes().to_vec(),
            picture: None,
            cover: None,
        };
        let e = Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_track("f", &e, &t).unwrap();
    }

    /// "One" by Band (3 tracks) and "Two" by Band (2), each track titled `t<n>`.
    fn library() -> Db {
        let mut db = Db::open_in_memory().unwrap();
        for (album, n) in [("One", 3), ("Two", 2)] {
            for i in 1..=n {
                store(
                    &mut db,
                    &format!("{album}/{i}.flac"),
                    &[
                        ("ALBUM", album),
                        ("ALBUMARTIST", "Band"),
                        ("TRACKNUMBER", &i.to_string()),
                        ("TITLE", &format!("t{i}")),
                    ],
                );
            }
        }
        db.regroup().unwrap();
        db
    }

    fn album(db: &Db, title: &str) -> i64 {
        db.conn
            .query_row(
                "SELECT id FROM library.album WHERE title = ?1",
                [title],
                |r| r.get(0),
            )
            .unwrap()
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

    fn titles(db: &Db, id: i64) -> Vec<String> {
        db.playlist_page(id)
            .unwrap()
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.title)
            .collect()
    }

    #[test]
    fn playlists_are_made_renamed_and_deleted() {
        let mut db = library();
        let b = db.create_playlist("b list", 1).unwrap();
        let a = db.create_playlist("A list", 2).unwrap();
        db.rename_playlist(b, "C list").unwrap();
        let names: Vec<String> = db
            .playlists()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["A list", "C list"]);
        db.add_to_playlist(a, &[Item::Album(album(&db, "One"))])
            .unwrap();
        db.delete_playlist(a).unwrap();
        // Its id isn't given out again.
        let c = db.create_playlist("new", 3).unwrap();
        assert!(c > a);
        db.delete_playlist(c).unwrap();
        assert_eq!(db.playlists().unwrap().len(), 1);
        assert!(db.playlist_page(a).unwrap().is_none());
        assert!(
            db.playlist_block(a, None, Part::default())
                .unwrap()
                .is_none()
        );
        // Its entries' references went with it.
        let refs: i64 = db
            .conn
            .query_row("SELECT count(*) FROM track_ref", [], |r| r.get(0))
            .unwrap();
        assert_eq!(refs, 0);
    }

    #[test]
    fn entries_are_albums_and_tracks_in_order() {
        let mut db = library();
        let p = db.create_playlist("mix", 1).unwrap();
        let (one, two) = (album(&db, "One"), album(&db, "Two"));
        let added = db
            .add_to_playlist(
                p,
                &[
                    Item::Track(track(&db, "Two/2.flac")),
                    Item::Album(one),
                    Item::Album(-1),
                ],
            )
            .unwrap();
        assert_eq!(added, 2);
        db.add_to_playlist(p, &[Item::Album(two)]).unwrap();
        let page = db.playlist_page(p).unwrap().unwrap();
        assert_eq!(page.name, "mix");
        let e = &page.entries;
        assert_eq!(e.len(), 3);
        assert!(!e[0].is_album);
        assert_eq!((e[0].title.as_str(), e[0].artist.as_str()), ("t2", "Band"));
        assert_eq!(e[0].album.as_deref(), Some("Two"));
        assert_eq!(
            (e[0].album_id, e[0].track_id),
            (Some(two), Some(track(&db, "Two/2.flac")))
        );
        assert!(e[1].is_album);
        assert_eq!(
            (e[1].title.as_str(), e[1].track_count, e[1].duration_ms),
            ("One", 3, 3000)
        );
        assert_eq!(e[1].album_id, Some(one));
        // The list: every entry, and the length of them all.
        let row = &db.playlists().unwrap()[0];
        assert_eq!((row.items, row.duration_ms), (3, 6000));
        // One block: album entries whole, in track order, with album gain.
        let block = db
            .playlist_block(p, None, Part::default())
            .unwrap()
            .unwrap();
        let t = |path: &str| track(&db, path);
        assert_eq!(
            block.tracks,
            [
                t("Two/2.flac"),
                t("One/1.flac"),
                t("One/2.flac"),
                t("One/3.flac"),
                t("Two/1.flac"),
                t("Two/2.flac")
            ]
        );
        assert_eq!(
            block.kind,
            BlockKind::Playlist {
                id: p,
                seed: None,
                part: Part::default(),
                albums: vec![false, true, true, true, true, true],
                starts: vec![0, 1, 4],
                entries: page.entries.iter().map(|e| e.id).collect(),
            }
        );
        // Where each entry starts; none for one not in the playlist.
        let ids: Vec<i64> = page.entries.iter().map(|e| e.id).collect();

        let starts: Vec<Option<usize>> = ids
            .iter()
            .map(|&e| db.playlist_start(p, e).unwrap())
            .collect();
        assert_eq!(starts, [Some(0), Some(1), Some(4)]);
        assert_eq!(db.playlist_start(p, -1).unwrap(), None);
        // Shuffled entries: each album still whole and in order.
        let shuffled = db
            .playlist_block(p, Some(3), Part::default())
            .unwrap()
            .unwrap();
        assert_eq!(shuffled.tracks.len(), 6);
        let i = shuffled
            .tracks
            .iter()
            .position(|&x| x == t("One/1.flac"))
            .unwrap();
        assert_eq!(
            shuffled.tracks[i..i + 3],
            [t("One/1.flac"), t("One/2.flac"), t("One/3.flac")]
        );
        // The first entry (the track Two/2) removed: the others keep their shuffled order.
        let (two1, two2) = (t("Two/1.flac"), t("Two/2.flac"));
        let first = db.playlist_page(p).unwrap().unwrap().entries[0].id;
        db.remove_entries(p, &[first]).unwrap();

        let mut want = shuffled.tracks.clone();
        let solo = (0..want.len())
            .find(|&k| want[k] == two2 && (k == 0 || want[k - 1] != two1))
            .unwrap();
        want.remove(solo);
        assert_eq!(
            db.playlist_block(p, Some(3), Part::default())
                .unwrap()
                .unwrap()
                .tracks,
            want
        );
    }

    #[test]
    fn a_part_of_a_playlist_holds_only_its_entries() {
        let mut db = library();
        let p = db.create_playlist("p", 1).unwrap();
        let (one, two) = (album(&db, "One"), album(&db, "Two"));
        db.add_to_playlist(
            p,
            &[
                Item::Track(track(&db, "Two/2.flac")),
                Item::Album(one),
                Item::Album(two),
            ],
        )
        .unwrap();
        let ids: Vec<i64> = db
            .playlist_page(p)
            .unwrap()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.id)
            .collect();
        let t = |path: &str| track(&db, path);
        let part = |part| db.playlist_block(p, None, part).unwrap().unwrap();
        let middle = part(Part::Only(vec![ids[1]]));
        assert_eq!(
            middle.tracks,
            [t("One/1.flac"), t("One/2.flac"), t("One/3.flac")]
        );
        let BlockKind::Playlist {
            starts, entries, ..
        } = middle.kind
        else {
            panic!("a playlist")
        };
        assert_eq!((starts, entries), (vec![0], vec![ids[1]]));
        assert_eq!(
            part(Part::Except(vec![ids[0], ids[1]])).tracks,
            [t("Two/1.flac"), t("Two/2.flac")]
        );
        // Every entry gone: no tracks.
        assert_eq!(part(Part::Only(vec![-1])).tracks, [] as [i64; 0]);
    }

    #[test]
    fn a_removed_entrys_id_is_never_given_again() {
        let mut db = library();
        let p = db.create_playlist("p", 1).unwrap();
        let add = |db: &mut Db| {
            db.add_to_playlist(p, &[Item::Track(track(db, "One/1.flac"))])
                .unwrap();
            db.playlist_page(p)
                .unwrap()
                .unwrap()
                .entries
                .last()
                .unwrap()
                .id
        };
        let first = add(&mut db);
        db.remove_entries(p, &[first]).unwrap();
        assert!(add(&mut db) > first);
    }

    #[test]
    fn entries_move_and_go() {
        let mut db = library();
        let p = db.create_playlist("p", 1).unwrap();
        let tracks: Vec<Item> = ["One/1.flac", "One/2.flac", "One/3.flac", "Two/1.flac"]
            .iter()
            .map(|path| Item::Track(track(&db, path)))
            .collect();
        db.add_to_playlist(p, &tracks).unwrap();
        let ids: Vec<i64> = db
            .playlist_page(p)
            .unwrap()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.id)
            .collect();
        // t1 is at the top already; t3 moves up past t2.
        db.move_entries(p, &[ids[0], ids[2]], true).unwrap();
        assert_eq!(titles(&db, p), ["t1", "t3", "t2", "t1"]);
        db.move_entries(p, &[ids[0], ids[2]], false).unwrap();
        assert_eq!(titles(&db, p), ["t2", "t1", "t3", "t1"]);
        db.move_entries(p, &[ids[3], ids[2]], false).unwrap();
        assert_eq!(titles(&db, p), ["t2", "t1", "t3", "t1"]);
        db.remove_entries(p, &[ids[1], ids[3]]).unwrap();
        assert_eq!(titles(&db, p), ["t1", "t3"]);
        // Added after a removal: at the end.
        db.add_to_playlist(p, &[Item::Track(track(&db, "Two/2.flac"))])
            .unwrap();
        assert_eq!(titles(&db, p), ["t1", "t3", "t2"]);
    }

    #[test]
    fn missing_entries_stay_until_removed() {
        let mut db = library();
        let p = db.create_playlist("p", 1).unwrap();
        db.add_to_playlist(
            p,
            &[
                Item::Album(album(&db, "Two")),
                Item::Track(track(&db, "One/1.flac")),
            ],
        )
        .unwrap();
        // The files go (a folder removed, say).
        db.conn.execute("DELETE FROM library.track", []).unwrap();
        db.regroup().unwrap();
        let e = db.playlist_page(p).unwrap().unwrap().entries;
        assert_eq!(e.len(), 2);
        assert_eq!(db.playlist_start(p, e[0].id).unwrap(), None);
        assert!(e.iter().all(|e| e.missing && e.album_id.is_none()));
        assert_eq!((e[0].title.as_str(), e[0].artist.as_str()), ("Two", "Band"));
        assert_eq!((e[1].title.as_str(), e[1].is_album), ("t1", false));
        assert_eq!(
            db.playlist_block(p, None, Part::default())
                .unwrap()
                .unwrap()
                .tracks,
            Vec::<i64>::new()
        );
        let row = &db.playlists().unwrap()[0];
        assert_eq!((row.items, row.duration_ms), (2, 0));
        // They come back with the files.
        store(
            &mut db,
            "One/1.flac",
            &[("ALBUM", "One"), ("ALBUMARTIST", "Band"), ("TITLE", "t1")],
        );
        db.regroup().unwrap();
        let e = db.playlist_page(p).unwrap().unwrap().entries;
        assert_eq!(
            e.iter().map(|e| e.missing).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn an_album_entry_follows_its_album() {
        let mut db = library();
        let p = db.create_playlist("p", 1).unwrap();
        db.add_to_playlist(p, &[Item::Album(album(&db, "Two"))])
            .unwrap();
        store(
            &mut db,
            "Two/3.flac",
            &[
                ("ALBUM", "Two"),
                ("ALBUMARTIST", "Band"),
                ("TRACKNUMBER", "3"),
                ("TITLE", "t3"),
            ],
        );
        db.regroup().unwrap();
        let block = db
            .playlist_block(p, None, Part::default())
            .unwrap()
            .unwrap();
        assert_eq!(block.tracks.len(), 3);
        assert_eq!(*block.tracks.last().unwrap(), track(&db, "Two/3.flac"));
    }

    #[test]
    fn the_mosaic_takes_four_different_covers() {
        let mut db = library();
        let p = db.create_playlist("p", 1).unwrap();
        for (i, title) in ["One", "Two"].iter().enumerate() {
            db.conn
                .execute(
                    "UPDATE library.album SET cover = ?1 WHERE title = ?2",
                    params![vec![u8::try_from(i).unwrap()], title],
                )
                .unwrap();
        }
        let (one, two) = (album(&db, "One"), album(&db, "Two"));
        db.add_to_playlist(
            p,
            &[
                Item::Album(two),
                Item::Album(one),
                Item::Track(track(&db, "Two/1.flac")),
                Item::Album(one),
            ],
        )
        .unwrap();
        assert_eq!(db.playlists().unwrap()[0].covers, [vec![1], vec![0]]);
    }
}
