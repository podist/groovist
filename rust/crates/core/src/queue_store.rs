// SPDX-License-Identifier: MIT
//! The queue and the library: blocks built from albums and views (QUE-1 to QUE-6), and the
//! queue kept in `userdata.db` across restarts (PLY-11).
//!
//! Albums are stored by identity (release ID, else title and album artist), with an anchor
//! track as a fallback, so a queued album follows its album through rescans and regrouping.
//! A song shuffle's order is stored as its tracks' content hashes in one blob: small enough
//! for the backup (BAK-2) and free of library ids, which a rebuilt library reassigns. The
//! current track is stored as a `track_ref` (folder and path, with the content hash to find
//! a moved file), so playback resumes on that song even if tracks before it came or went.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};

use crate::hash::LEN;

use crate::db::{Db, DbError};
use crate::library::{ALBUM_ORDER, ReleaseGroup, fold};
use crate::queue::{BlockKind, NewBlock, Queue, View, shuffle};

impl Db {
    /// One block per album of `ids`, in that order, each in track order. Albums gone (or
    /// empty) are left out.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_blocks(&self, ids: &[i64]) -> Result<Vec<NewBlock>, DbError> {
        let mut blocks = Vec::new();
        for &id in ids {
            let tracks = album_tracks(&self.conn, id)?;
            if !tracks.is_empty() {
                blocks.push(NewBlock {
                    kind: BlockKind::Album(id),
                    tracks,
                });
            }
        }
        Ok(blocks)
    }

    /// `shuffle songs` (QUE-5): one block of every track in `view`, shuffled from `seed`.
    /// On an artist: its own albums' tracks and its own tracks from compilations it appears
    /// on. Empty (no block) if the view has none.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn shuffle_songs(&self, view: View, seed: u64) -> Result<Vec<NewBlock>, DbError> {
        let (mut tracks, name) = match view {
            View::Library => {
                let mut stmt = self.conn.prepare(
                    "SELECT id FROM library.track WHERE album_id IS NOT NULL ORDER BY id",
                )?;
                let tracks = stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<Vec<i64>, _>>()?;
                (tracks, None)
            }
            View::Artist(id) => {
                let Some(ArtistAlbums { name, own, appears }) = self.artist_albums(id)? else {
                    return Ok(Vec::new());
                };
                let mut tracks = Vec::new();
                for album in own {
                    tracks.extend(album_tracks(&self.conn, album)?);
                }
                for album in appears {
                    tracks.extend(self.tracks_by(album, &name)?);
                }
                // A fixed order before shuffling, so a seed always gives the same shuffle.
                tracks.sort_unstable();
                (tracks, Some(name))
            }
        };
        if tracks.is_empty() {
            return Ok(Vec::new());
        }
        shuffle(&mut tracks, seed);
        Ok(vec![NewBlock {
            kind: BlockKind::Shuffle(name),
            tracks,
        }])
    }

    /// `shuffle albums` (QUE-6): one block per album in `view`, in an order shuffled from
    /// `seed`, each in track order. On an artist, only its own albums.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn shuffle_albums(&self, view: View, seed: u64) -> Result<Vec<NewBlock>, DbError> {
        let mut ids: Vec<i64> = match view {
            View::Library => {
                let mut stmt = self
                    .conn
                    .prepare("SELECT id FROM library.album ORDER BY id")?;
                stmt.query_map([], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
            }
            View::Artist(id) => self.artist_albums(id)?.map_or_else(Vec::new, |a| a.own),
        };
        shuffle(&mut ids, seed);
        self.album_blocks(&ids)
    }

    /// Saves the queue's blocks and where it is (`position_ms` into its current track),
    /// replacing what was saved. Run after the queue's blocks change; a move within the
    /// current block is [`Db::save_queue_position`].
    ///
    /// # Errors
    /// If SQLite fails (nothing is saved).
    pub fn save_queue(&mut self, queue: &Queue, position_ms: u64) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        // queue_state's block goes NULL.
        tx.execute("DELETE FROM queue_block", [])?;
        let mut saved = Vec::new();
        {
            let mut album = tx.prepare_cached(
                "INSERT INTO queue_block (position, kind, track_ref_id, title, artist, mb_release_id)
                 SELECT ?1, 'album', ?2, title, artist, mb_release_id
                 FROM library.album WHERE id = ?3
                 RETURNING id",
            )?;
            let mut shuffled = tx.prepare_cached(
                "INSERT INTO queue_block (position, kind, title, tracks)
                 VALUES (?1, 'shuffle', ?2, ?3)
                 RETURNING id",
            )?;
            let mut hashes: Option<HashMap<i64, Vec<u8>>> = None;
            for (position, block) in queue.blocks().iter().enumerate() {
                let id: Option<i64> = match &block.kind {
                    BlockKind::Album(album_id) => {
                        // The album's first track as it is now (the block's may be stale).
                        let anchor = match album_tracks(&tx, *album_id)?.first() {
                            Some(&track) => track_ref(&tx, track)?,
                            None => None,
                        };
                        match anchor {
                            Some(anchor) => album
                                .query_row(params![int(position), anchor, album_id], |r| r.get(0))
                                .optional()?,
                            None => None,
                        }
                    }
                    BlockKind::Shuffle(name) => {
                        let hashes = match &mut hashes {
                            Some(h) => h,
                            None => hashes.insert(track_hashes(&tx)?),
                        };
                        // Tracks gone since it was drawn (no hash) are left out.
                        let blob: Vec<u8> = block
                            .tracks
                            .iter()
                            .filter_map(|t| hashes.get(t))
                            .flatten()
                            .copied()
                            .collect();
                        Some(shuffled.query_row(params![int(position), name, blob], |r| r.get(0))?)
                    }
                };
                // A block gone from the library since it was queued isn't saved.
                if let Some(id) = id {
                    saved.push((position, id));
                }
            }
        }
        // Where playback is, in the playing block; if that one wasn't saved, the next saved
        // block's start.
        let current = match saved.first() {
            Some(&(0, id)) => {
                let (track, r) = current_ref(&tx, queue)?;
                set_state(&tx, Some(id), track, position_ms, r)?;
                queue.blocks().first().map(|b| (b.id, id))
            }
            first => {
                set_state(&tx, first.map(|&(_, id)| id), 0, 0, None)?;
                None
            }
        };
        drop_unreferenced(&tx)?;
        tx.commit()?;
        self.saved_block = current;
        Ok(())
    }

    /// Saves where playback is (the current track, `position_ms` into it), cheaply if the
    /// current block is the one saved as current; otherwise (playback moved into the next
    /// block, or the saved place is out of date) the whole queue is saved.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn save_queue_position(&mut self, queue: &Queue, position_ms: u64) -> Result<(), DbError> {
        let current = queue.blocks().first().map(|b| b.id);
        if current.is_none() || current != self.saved_block.map(|(id, _)| id) {
            return self.save_queue(queue, position_ms);
        }
        let tx = self.conn.transaction()?;
        let (track, r) = current_ref(&tx, queue)?;
        tx.execute(
            "UPDATE queue_state SET track = ?1, position_ms = ?2, track_ref_id = ?3",
            params![int(track), int(position_ms), r],
        )?;
        drop_unreferenced(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// The saved queue, matched to the library as it is now, and the position into its
    /// current track. Blocks whose album or tracks are gone are left out. Playback resumes on
    /// the saved track if it's still in its block (else at its place, from the start); if the
    /// playing block is gone, at the next block's start. Nothing is written: with the library
    /// still scanning, what's missing now may come back.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn load_queue(&mut self) -> Result<(Queue, u64), DbError> {
        let (current, track, position_ms, current_ref): (Option<i64>, i64, i64, Option<i64>) =
            self.conn.query_row(
                "SELECT block_id, track, position_ms, track_ref_id FROM queue_state",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        let mut stmt = self.conn.prepare(
            "SELECT b.id, b.kind, b.title, b.artist, b.mb_release_id, b.tracks,
                    r.folder, r.rel_path, r.content_hash
             FROM queue_block b LEFT JOIN track_ref r ON r.id = b.track_ref_id
             ORDER BY b.position",
        )?;
        let rows: Vec<SavedBlock> = stmt
            .query_map([], |r| {
                Ok(SavedBlock {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    artist: r.get(3)?,
                    mb_release_id: r.get(4)?,
                    tracks: r.get(5)?,
                    anchor: Ref {
                        folder: r.get(6)?,
                        rel_path: r.get(7)?,
                        hash: r.get(8)?,
                    },
                })
            })?
            .collect::<Result<_, _>>()?;
        // Blocks before the current one had ended.
        let start = rows.iter().position(|b| Some(b.id) == current).unwrap_or(0);
        let mut blocks = Vec::new();
        let mut first_row = None;
        let mut by_hash: Option<HashMap<Vec<u8>, i64>> = None;
        for saved in rows.iter().skip(start) {
            let block = match saved.kind.as_str() {
                "album" => match self.find_album(saved)? {
                    Some(album) => self.album_blocks(&[album])?,
                    None => Vec::new(),
                },
                "shuffle" => {
                    let by_hash = match &mut by_hash {
                        Some(h) => h,
                        None => by_hash.insert(
                            track_hashes(&self.conn)?
                                .into_iter()
                                .map(|(id, h)| (h, id))
                                .collect(),
                        ),
                    };
                    vec![NewBlock {
                        kind: BlockKind::Shuffle(saved.title.clone()),
                        tracks: saved
                            .tracks
                            .as_deref()
                            .unwrap_or_default()
                            .as_chunks::<LEN>()
                            .0
                            .iter()
                            .filter_map(|h| by_hash.get(h.as_slice()).copied())
                            .collect(),
                    }]
                }
                // Playlist blocks come with playlists (M4).
                _ => Vec::new(),
            };
            if let Some(block) = block.into_iter().find(|b| !b.tracks.is_empty()) {
                first_row.get_or_insert(saved.id);
                blocks.push(block);
            }
        }
        if first_row.is_some() && first_row == current {
            let tracks = &blocks[0].tracks;
            let heard = match current_ref {
                Some(r) => self.ref_track(r)?,
                None => None,
            };
            let (i, ms) = match heard.and_then(|t| tracks.iter().position(|&x| x == t)) {
                Some(i) => (i, u64::try_from(position_ms).unwrap_or(0)),
                // The track it was on is gone: its place, from the start.
                None => (usize::try_from(track).unwrap_or(0).min(tracks.len() - 1), 0),
            };
            let queue = Queue::restored(blocks, i);
            self.saved_block = queue
                .blocks()
                .first()
                .zip(current)
                .map(|(b, row)| (b.id, row));
            return Ok((queue, ms));
        }
        // The playing block is gone: the next one's start. The saved place is left alone (the
        // block may come back once the library is scanned); the first save replaces it.
        self.saved_block = None;
        Ok((Queue::restored(blocks, 0), 0))
    }

    /// Artist `id`'s albums, oldest first; `None` if there's no such artist.
    fn artist_albums(&self, id: i64) -> Result<Option<ArtistAlbums>, DbError> {
        let Some(page) = self.artist_page(id, true)? else {
            return Ok(None);
        };
        let (mut own, mut appears) = (Vec::new(), Vec::new());
        for (group, albums) in page.sections {
            let ids = albums.iter().map(|a| a.id);
            if group == ReleaseGroup::AppearsOn {
                appears.extend(ids);
            } else {
                own.extend(ids);
            }
        }
        Ok(Some(ArtistAlbums {
            name: page.name,
            own,
            appears,
        }))
    }

    /// The tracks of album `album` by `artist` (its main artist, as the artist page matches
    /// compilations), in play order.
    fn tracks_by(&self, album: i64, artist: &str) -> Result<Vec<i64>, DbError> {
        let wanted = fold(artist);
        let mut stmt = self.conn.prepare_cached(
            &("SELECT t.id, (SELECT group_concat(value, char(31)) FROM library.tag
                            WHERE track_id = t.id AND field = 'ARTIST')
               FROM library.track t WHERE t.album_id = ?1 ORDER BY "
                .to_owned()
                + ALBUM_ORDER),
        )?;
        let rows: Vec<(i64, Option<String>)> = stmt
            .query_map([album], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|(_, artists)| {
                artists.as_deref().is_some_and(|a| {
                    a.split('\u{1f}')
                        .any(|n| fold(crate::group::main_artist(n)) == wanted)
                })
            })
            .map(|(id, _)| id)
            .collect())
    }

    /// The library track a `track_ref` names now: by path, else content hash.
    fn ref_track(&self, id: i64) -> Result<Option<i64>, DbError> {
        let r = self
            .conn
            .query_row(
                "SELECT folder, rel_path, content_hash FROM track_ref WHERE id = ?1",
                [id],
                |r| {
                    Ok(Ref {
                        folder: r.get(0)?,
                        rel_path: r.get(1)?,
                        hash: r.get(2)?,
                    })
                },
            )
            .optional()?;
        match r {
            Some(r) => self.track_of(&r),
            None => Ok(None),
        }
    }

    /// The library track at `r`'s path, else with its content hash.
    fn track_of(&self, r: &Ref) -> Result<Option<i64>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT coalesce(
                   (SELECT id FROM library.track WHERE folder = ?1 AND rel_path = ?2),
                   (SELECT id FROM library.track WHERE content_hash = ?3 ORDER BY id LIMIT 1))",
                params![r.folder, r.rel_path, r.hash],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// The library album a saved album block names: by release ID, else title and album
    /// artist (preferring the edition that has a release ID only if the saved one had one,
    /// then its anchor track's), else the album of its anchor track.
    fn find_album(&self, saved: &SavedBlock) -> Result<Option<i64>, DbError> {
        let anchor_album: Option<i64> = match self.track_of(&saved.anchor)? {
            Some(track) => self.conn.query_row(
                "SELECT album_id FROM library.track WHERE id = ?1",
                [track],
                |r| r.get(0),
            )?,
            None => None,
        };
        if let Some(mb) = &saved.mb_release_id {
            let id = self
                .conn
                .query_row(
                    "SELECT id FROM library.album WHERE lower(mb_release_id) = lower(?1)
                     ORDER BY id = ?2 DESC, title = ?3 DESC, id LIMIT 1",
                    params![mb, anchor_album, saved.title],
                    |r| r.get(0),
                )
                .optional()?;
            if id.is_some() {
                return Ok(id);
            }
        }
        let id = self
            .conn
            .query_row(
                "SELECT id FROM library.album WHERE title = ?1 AND artist = ?2
                 ORDER BY (mb_release_id IS NULL) = (?3 IS NULL) DESC, id = ?4 DESC, id
                 LIMIT 1",
                params![saved.title, saved.artist, saved.mb_release_id, anchor_album],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id.or(anchor_album))
    }
}

/// Every library track's content hash, by track id.
fn track_hashes(conn: &Connection) -> Result<HashMap<i64, Vec<u8>>, DbError> {
    let mut stmt =
        conn.prepare("SELECT id, content_hash FROM library.track WHERE length(content_hash) = ?1")?;
    Ok(stmt
        .query_map([int(LEN)], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

/// Album `id`'s tracks in play order; empty if it's gone.
fn album_tracks(conn: &Connection, id: i64) -> Result<Vec<i64>, DbError> {
    let mut stmt = conn.prepare_cached(
        &("SELECT t.id FROM library.track t WHERE t.album_id = ?1 ORDER BY ".to_owned()
            + ALBUM_ORDER),
    )?;
    Ok(stmt
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

/// The `track_ref` for library track `track`, made (or its hash filled in) if needed;
/// `None` if the track is gone.
fn track_ref(conn: &Connection, track: i64) -> Result<Option<i64>, DbError> {
    Ok(conn
        .prepare_cached(
            "INSERT INTO track_ref (folder, rel_path, content_hash)
             SELECT folder, rel_path, content_hash FROM library.track WHERE id = ?1
             ON CONFLICT (folder, rel_path)
               DO UPDATE SET content_hash = coalesce(excluded.content_hash, content_hash)
             RETURNING id",
        )?
        .query_row([track], |r| r.get(0))
        .optional()?)
}

/// The queue's current track index and its `track_ref`.
fn current_ref(conn: &Connection, queue: &Queue) -> Result<(usize, Option<i64>), DbError> {
    Ok(match queue.current() {
        Some((pos, track)) => (pos.track, track_ref(conn, track)?),
        None => (0, None),
    })
}

/// Sets where playback is: block row `block`, its track `track`, `position_ms` in, that
/// track being `track_ref`.
fn set_state(
    conn: &Connection,
    block: Option<i64>,
    track: usize,
    position_ms: u64,
    track_ref: Option<i64>,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE queue_state SET block_id = ?1, track = ?2, position_ms = ?3, track_ref_id = ?4",
        params![block, int(track), int(position_ms), track_ref],
    )?;
    Ok(())
}

/// Drops `track_ref`s nothing points at any more, so the backup stays small (BAK-2).
fn drop_unreferenced(conn: &Connection) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM track_ref WHERE
           NOT EXISTS (SELECT 1 FROM edit WHERE track_ref_id = track_ref.id) AND
           NOT EXISTS (SELECT 1 FROM playlist_entry WHERE track_ref_id = track_ref.id) AND
           NOT EXISTS (SELECT 1 FROM queue_block WHERE track_ref_id = track_ref.id) AND
           NOT EXISTS (SELECT 1 FROM queue_state WHERE track_ref_id = track_ref.id)",
        [],
    )?;
    Ok(())
}

/// A count or position as SQLite's integer (saturating; none come near).
fn int<T: TryInto<i64>>(n: T) -> i64 {
    n.try_into().unwrap_or(i64::MAX)
}

/// An artist's name, its own albums, and the compilations it appears on.
struct ArtistAlbums {
    name: String,
    own: Vec<i64>,
    appears: Vec<i64>,
}

/// A saved track reference.
struct Ref {
    folder: Option<String>,
    rel_path: Option<String>,
    hash: Option<Vec<u8>>,
}

/// A `queue_block` row with its anchor track's reference.
struct SavedBlock {
    id: i64,
    kind: String,
    title: Option<String>,
    artist: Option<String>,
    mb_release_id: Option<String>,
    /// A shuffle's content hashes.
    tracks: Option<Vec<u8>>,
    anchor: Ref,
}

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
            content_hash: hash(path),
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

    /// A content hash for the file at `path`: unique, and as long as a real one.
    fn hash(path: &str) -> Vec<u8> {
        format!("{path:<16}").into_bytes()
    }

    /// Band: "One" (3 tracks, with a release ID) and "Two" (2); Other: "Solo"; and a
    /// compilation, "Mix", with tracks by Band, Other and "Band feat. X".
    fn library() -> Db {
        let mut db = Db::open_in_memory().unwrap();
        for n in ["3", "1", "2"] {
            store(
                &mut db,
                &format!("one/{n}.flac"),
                &[
                    ("ALBUM", "One"),
                    ("ALBUMARTIST", "Band"),
                    ("TRACKNUMBER", n),
                    ("MUSICBRAINZ_ALBUMID", "AAAA"),
                ],
            );
        }
        for n in ["1", "2"] {
            store(
                &mut db,
                &format!("two/{n}.flac"),
                &[
                    ("ALBUM", "Two"),
                    ("ALBUMARTIST", "Band"),
                    ("TRACKNUMBER", n),
                ],
            );
        }
        store(
            &mut db,
            "solo/1.flac",
            &[("ALBUM", "Solo"), ("ALBUMARTIST", "Other")],
        );
        for (n, artist) in [("1", "Band"), ("2", "Other"), ("3", "Band feat. X")] {
            store(
                &mut db,
                &format!("mix/{n}.flac"),
                &[
                    ("ALBUM", "Mix"),
                    ("ALBUMARTIST", "Various Artists"),
                    ("COMPILATION", "1"),
                    ("ARTIST", artist),
                    ("TRACKNUMBER", n),
                ],
            );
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

    fn band(db: &Db) -> i64 {
        db.conn
            .query_row(
                "SELECT id FROM library.artist WHERE name = 'Band'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn sorted(mut v: Vec<i64>) -> Vec<i64> {
        v.sort_unstable();
        v
    }

    /// A track added to album `title` (as a rescan would), at `number`.
    fn add_track(db: &Db, path: &str, title: &str, number: i64) -> i64 {
        db.conn
            .query_row(
                "INSERT INTO library.track (folder, rel_path, size, mtime_ms, content_hash,
                                            album_id, number)
                 VALUES ('f', ?1, 1, 1, ?2, ?3, ?4) RETURNING id",
                params![path, hash(path), album(db, title), number],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn album_blocks_play_in_track_order() {
        let db = library();
        let (one, two) = (album(&db, "One"), album(&db, "Two"));
        let blocks = db.album_blocks(&[two, -1, one]).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Album(two));
        assert_eq!(
            blocks[1].tracks,
            ["one/1.flac", "one/2.flac", "one/3.flac"].map(|p| track(&db, p))
        );
    }

    #[test]
    fn shuffles_draw_from_their_view() {
        let db = library();
        let all: Vec<i64> = db
            .conn
            .prepare("SELECT id FROM library.track")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let songs = db.shuffle_songs(View::Library, 7).unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].kind, BlockKind::Shuffle(None));
        assert_eq!(sorted(songs[0].tracks.clone()), sorted(all));
        // The same seed, the same order; another seed, another.
        assert_eq!(db.shuffle_songs(View::Library, 7).unwrap(), songs);
        assert_ne!(db.shuffle_songs(View::Library, 8).unwrap(), songs);
        // An artist: its own albums' tracks and its own from the compilation.
        let artist = View::Artist(band(&db));
        let band_songs = db.shuffle_songs(artist, 7).unwrap();
        assert_eq!(band_songs[0].kind, BlockKind::Shuffle(Some("Band".into())));
        let want = [
            "one/1.flac",
            "one/2.flac",
            "one/3.flac",
            "two/1.flac",
            "two/2.flac",
            "mix/1.flac",
            "mix/3.flac",
        ]
        .map(|p| track(&db, p));
        assert_eq!(sorted(band_songs[0].tracks.clone()), sorted(want.to_vec()));
        assert_eq!(db.shuffle_songs(artist, 7).unwrap(), band_songs);
        // shuffle albums: its own albums only, each in track order.
        let band_albums = db.shuffle_albums(artist, 7).unwrap();
        let ids = sorted(
            band_albums
                .iter()
                .map(|b| match b.kind {
                    BlockKind::Album(a) => a,
                    BlockKind::Shuffle { .. } => 0,
                })
                .collect(),
        );
        assert_eq!(ids, sorted(vec![album(&db, "One"), album(&db, "Two")]));
        assert_eq!(db.shuffle_albums(View::Library, 7).unwrap().len(), 4);
        // No such artist, or an empty library: nothing.
        assert_eq!(db.shuffle_songs(View::Artist(-1), 7).unwrap(), []);
        assert_eq!(db.shuffle_albums(View::Artist(-1), 7).unwrap(), []);
        let empty = Db::open_in_memory().unwrap();
        assert_eq!(empty.shuffle_songs(View::Library, 7).unwrap(), []);
    }

    /// The queue's blocks as (kind, tracks), and its current track.
    fn shape(q: &Queue) -> (Vec<(BlockKind, Vec<i64>)>, Option<i64>) {
        (
            q.blocks()
                .iter()
                .map(|b| (b.kind.clone(), b.tracks.clone()))
                .collect(),
            q.current().map(|(_, t)| t),
        )
    }

    /// Album One at its second track, 1234 ms in, a Band song shuffle, then album Two.
    fn queued(db: &mut Db) -> Queue {
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(db, "One")]).unwrap(), 1);
        q.add(db.shuffle_songs(View::Artist(band(db)), 3).unwrap());
        q.add(db.album_blocks(&[album(db, "Two")]).unwrap());
        db.save_queue(&q, 1234).unwrap();
        q
    }

    #[test]
    fn the_queue_comes_back_after_a_restart() {
        let mut db = library();
        assert_eq!(db.load_queue().unwrap(), (Queue::default(), 0));
        let mut q = queued(&mut db);
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded), shape(&q));
        assert_eq!(ms, 1234);
        // A move within the block.
        q.skip_to(2);
        db.save_queue_position(&q, 99).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.current().unwrap().1, track(&db, "one/3.flac"));
        assert_eq!(ms, 99);
        // Into the next block, with only a position save: the queue is saved whole.
        q.skip_next();
        db.save_queue_position(&q, 5).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded), shape(&q));
        assert_eq!(ms, 5);
        // A whole-library shuffle, saved in its order.
        let mut lib = Queue::default();
        lib.replace(db.shuffle_songs(View::Library, 5).unwrap());
        db.save_queue(&lib, 0).unwrap();
        assert_eq!(shape(&db.load_queue().unwrap().0), shape(&lib));
        // An emptied queue saves as empty.
        db.save_queue(&Queue::default(), 0).unwrap();
        assert_eq!(db.load_queue().unwrap(), (Queue::default(), 0));
    }

    #[test]
    fn the_saved_queue_follows_the_library() {
        let mut db = library();
        let q = queued(&mut db);
        // A rescan: One renamed (its release ID still matches), Two renamed and re-tagged
        // (found by its anchor track), a shuffled file moved and one deleted.
        db.conn
            .execute_batch(
                "UPDATE library.album SET title = 'One (remaster)' WHERE title = 'One';
                 UPDATE library.album SET title = 'Deux', artist = 'Bande' WHERE title = 'Two';
                 UPDATE library.track SET rel_path = 'moved/1.flac' WHERE rel_path = 'mix/1.flac';
                 DELETE FROM library.track WHERE rel_path = 'mix/3.flac';",
            )
            .unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 3);
        assert_eq!(
            loaded.blocks()[0].kind,
            BlockKind::Album(album(&db, "One (remaster)"))
        );
        // The shuffle in its order, the deleted track left out.
        let mut want = q.blocks()[1].tracks.clone();
        let gone = track_gone(&db, &want);
        want.retain(|&t| t != gone);
        assert_eq!(loaded.blocks()[1].tracks, want);
        // A file rescanned under a new id (moved, or a rebuilt library): found by its hash,
        // in its place.
        let at = want
            .iter()
            .position(|&t| t == track(&db, "moved/1.flac"))
            .unwrap();
        db.conn
            .execute(
                "DELETE FROM library.track WHERE rel_path = 'moved/1.flac'",
                [],
            )
            .unwrap();
        let renewed: i64 = db
            .conn
            .query_row(
                "INSERT INTO library.track (folder, rel_path, size, mtime_ms, content_hash,
                                            album_id)
                 VALUES ('f', 'again/1.flac', 1, 1, ?1, ?2)
                 RETURNING id",
                params![hash("mix/1.flac"), album(&db, "Mix")],
                |r| r.get(0),
            )
            .unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks()[1].tracks[at], renewed);
        assert_eq!(
            loaded.blocks()[2].kind,
            BlockKind::Album(album(&db, "Deux"))
        );
        assert_eq!(
            (loaded.current().unwrap().1, ms),
            (track(&db, "one/2.flac"), 1234)
        );
        // Its release ID re-tagged: found by title and album artist instead.
        db.conn
            .execute(
                "UPDATE library.album SET mb_release_id = 'BBBB', title = 'One'
                 WHERE title = 'One (remaster)'",
                [],
            )
            .unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks()[0].kind, BlockKind::Album(album(&db, "One")));
    }

    /// The one of `tracks` no longer in the library.
    fn track_gone(db: &Db, tracks: &[i64]) -> i64 {
        *tracks
            .iter()
            .find(|&&t| {
                db.conn
                    .query_row(
                        "SELECT count(*) FROM library.track WHERE id = ?1",
                        [t],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap()
                    == 0
            })
            .unwrap()
    }

    #[test]
    fn playback_resumes_on_the_same_song() {
        let mut db = library();
        queued(&mut db);
        // A track added before the current one (one/2): still one/2, at its position.
        add_track(&db, "one/0.flac", "One", 0);
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.current().unwrap().0.track, 2);
        assert_eq!(
            (loaded.current().unwrap().1, ms),
            (track(&db, "one/2.flac"), 1234)
        );
        // The current track itself gone: its saved place (index 1, now one/1 after the track
        // added before it), from the start.
        db.conn
            .execute(
                "DELETE FROM library.track WHERE rel_path = 'one/2.flac'",
                [],
            )
            .unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(
            (loaded.current().unwrap().1, ms),
            (track(&db, "one/1.flac"), 0)
        );
    }

    #[test]
    fn a_gone_playing_block_moves_playback_to_the_next() {
        let mut db = library();
        let mut q = queued(&mut db);
        // Gone before a save: the shuffle's start is saved as the place, not One's track.
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path LIKE 'one/%'", [])
            .unwrap();
        q.skip_to(2);
        db.save_queue(&q, 5000).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 2);
        let first = loaded.blocks()[0].tracks[0];
        assert_eq!((loaded.current().unwrap().1, ms), (first, 0));
        // Its album row gone too (no identity or anchor matches): the same.
        db.conn
            .execute("DELETE FROM library.album WHERE title = 'One'", [])
            .unwrap();
        assert_eq!(db.load_queue().unwrap().0.blocks().len(), 2);
        // Gone after the save: the same, and position saves then land on the new place.
        let mut db = library();
        queued(&mut db);
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path LIKE 'one/%'", [])
            .unwrap();
        let (mut loaded, ms) = db.load_queue().unwrap();
        assert_eq!((loaded.current().unwrap().0.track, ms), (0, 0));
        loaded.skip_to(1);
        db.save_queue_position(&loaded, 777).unwrap();
        let (again, ms) = db.load_queue().unwrap();
        assert_eq!(
            (again.current().unwrap().1, ms),
            (loaded.current().unwrap().1, 777)
        );
    }

    #[test]
    fn a_stale_block_still_saves_its_album() {
        let mut db = library();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(&db, "Two")]).unwrap(), 0);
        // The album's first file renamed by a rescan: a new track id; the block's is stale.
        db.conn
            .execute(
                "DELETE FROM library.track WHERE rel_path = 'two/1.flac'",
                [],
            )
            .unwrap();
        let renamed = add_track(&db, "two/01.flac", "Two", 1);
        db.save_queue(&q, 0).unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks()[0].kind, BlockKind::Album(album(&db, "Two")));
        assert_eq!(loaded.blocks()[0].tracks[0], renamed);
    }

    #[test]
    fn the_same_edition_comes_back() {
        let mut db = library();
        // Another "Two" by Band, with a release ID and a lower id.
        db.conn
            .execute_batch(
                "INSERT INTO library.album (id, title, artist, mb_release_id, track_count,
                                            duration_ms)
                 VALUES (-5, 'Two', 'Band', 'RRRR', 1, 0);
                 INSERT INTO library.track (folder, rel_path, size, mtime_ms, album_id)
                 VALUES ('f', 'two-r/1.flac', 1, 1, -5);",
            )
            .unwrap();
        let two = db
            .conn
            .query_row(
                "SELECT id FROM library.album WHERE title = 'Two' AND mb_release_id IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[two]).unwrap(), 0);
        db.save_queue(&q, 0).unwrap();
        assert_eq!(
            db.load_queue().unwrap().0.blocks()[0].kind,
            BlockKind::Album(two)
        );
    }

    #[test]
    fn unreferenced_track_refs_are_dropped() {
        let mut db = library();
        queued(&mut db);
        let paths = |db: &Db| -> Vec<String> {
            db.conn
                .prepare("SELECT rel_path FROM track_ref ORDER BY rel_path")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        // The two albums' anchors and the current track: no track per shuffled song.
        assert_eq!(paths(&db), ["one/1.flac", "one/2.flac", "two/1.flac"]);
        // An edit keeps its track's reference.
        db.conn
            .execute(
                "INSERT INTO edit (track_ref_id, field, value, edited_at)
                 SELECT id, 'TITLE', '[\"x\"]', 0 FROM track_ref WHERE rel_path = 'two/1.flac'",
                [],
            )
            .unwrap();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(&db, "Solo")]).unwrap(), 0);
        db.save_queue(&q, 0).unwrap();
        assert_eq!(paths(&db), ["solo/1.flac", "two/1.flac"]);
    }

    #[test]
    #[ignore = "timing: run with --ignored --nocapture"]
    fn a_whole_library_shuffle_saves_and_loads_in_time() {
        let mut db = Db::open_in_memory().unwrap();
        db.picked("f");
        let tx = db.conn.transaction().unwrap();
        for a in 0..5000 {
            tx.execute(
                "INSERT INTO library.album (id, title, artist, track_count, duration_ms)
                 VALUES (?1, ?2, 'X', 10, 0)",
                params![a, format!("album {a}")],
            )
            .unwrap();
            for t in 0..10 {
                let path = format!("{a}/{t}.flac");
                tx.execute(
                    "INSERT INTO library.track (folder, rel_path, size, mtime_ms, content_hash,
                                                album_id, number)
                     VALUES ('f', ?1, 1, 1, ?2, ?3, ?4)",
                    params![path, hash(&path), a, t],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
        let time = |what: &str, f: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            f();
            println!("{what}: {:?}", start.elapsed());
        };
        let mut q = Queue::default();
        time("shuffle songs (50,000)", &mut || {
            q.replace(db.shuffle_songs(View::Library, 1).unwrap());
        });
        time("save", &mut || db.save_queue(&q, 0).unwrap());
        time("load", &mut || {
            assert_eq!(db.load_queue().unwrap().0.blocks()[0].tracks.len(), 50_000);
        });
        time("shuffle albums (5,000)", &mut || {
            q.replace(db.shuffle_albums(View::Library, 1).unwrap());
        });
        time("save", &mut || db.save_queue(&q, 0).unwrap());
        time("load", &mut || {
            assert_eq!(db.load_queue().unwrap().0.blocks().len(), 5000);
        });
        let size: i64 = db
            .conn
            .query_row(
                "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                [],
                |r| r.get(0),
            )
            .unwrap();
        println!("userdata.db: {size} bytes");
    }
}
