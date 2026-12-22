// SPDX-License-Identifier: MIT
//! The queue and the library: blocks built from albums and views (QUE-1 to QUE-6), and the
//! queue kept in `userdata.db` across restarts (PLY-11).
//!
//! Albums are stored by identity (release ID, else title and album artist), with an anchor
//! track as a fallback, so a queued album follows its album through rescans and regrouping.
//! A song shuffle stores its tracks; every track goes through `track_ref` (folder and path,
//! with the content hash to find a moved file).

use rusqlite::{OptionalExtension, params};

use crate::db::{Db, DbError};
use crate::library::{ALBUM_ORDER, ReleaseGroup, fold};
use crate::queue::{BlockKind, NewBlock, Queue, shuffle};

/// What a shuffle draws from (QUE-5, QUE-6): the list it was started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Library,
    Artist(i64),
}

impl Db {
    /// One block per album of `ids`, in that order, each in track order. Albums gone (or
    /// empty) are left out.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_blocks(&self, ids: &[i64]) -> Result<Vec<NewBlock>, DbError> {
        ids.iter()
            .map(|&id| {
                Ok(NewBlock {
                    kind: BlockKind::Album(id),
                    tracks: self.album_tracks(id)?,
                })
            })
            .filter(|b| b.as_ref().map_or(true, |b| !b.tracks.is_empty()))
            .collect()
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
                    .collect::<Result<_, _>>()?;
                (tracks, None)
            }
            View::Artist(id) => {
                let Some(ArtistAlbums { name, own, appears }) = self.artist_albums(id)? else {
                    return Ok(Vec::new());
                };
                let mut tracks = Vec::new();
                for album in own {
                    tracks.extend(self.album_tracks(album)?);
                }
                for album in appears {
                    tracks.extend(self.tracks_by(album, &name)?);
                }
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
    /// replacing what was saved. Run after the queue's blocks change; position alone is
    /// [`Db::save_queue_position`].
    ///
    /// # Errors
    /// If SQLite fails (nothing is saved).
    pub fn save_queue(&mut self, queue: &Queue, position_ms: u64) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        // Cascades to queue_track; queue_state's block goes NULL.
        tx.execute("DELETE FROM queue_block", [])?;
        let mut first = None;
        {
            let mut track_ref = tx.prepare_cached(
                "INSERT INTO track_ref (folder, rel_path, content_hash)
                 SELECT folder, rel_path, content_hash FROM library.track WHERE id = ?1
                 ON CONFLICT (folder, rel_path)
                   DO UPDATE SET content_hash = coalesce(excluded.content_hash, content_hash)
                 RETURNING id",
            )?;
            let mut album = tx.prepare_cached(
                "INSERT INTO queue_block (position, kind, track_ref_id, title, artist, mb_release_id)
                 SELECT ?1, 'album', ?2, title, artist, mb_release_id
                 FROM library.album WHERE id = ?3
                 RETURNING id",
            )?;
            let mut shuffled = tx.prepare_cached(
                "INSERT INTO queue_block (position, kind, title) VALUES (?1, 'shuffle', ?2)
                 RETURNING id",
            )?;
            let mut refs = tx.prepare_cached(
                "INSERT INTO track_ref (folder, rel_path, content_hash)
                 SELECT t.folder, t.rel_path, t.content_hash
                 FROM json_each(?1) j JOIN library.track t ON t.id = j.value
                 WHERE true
                 ON CONFLICT (folder, rel_path)
                   DO UPDATE SET content_hash = coalesce(excluded.content_hash, content_hash)",
            )?;
            let mut entries = tx.prepare_cached(
                "INSERT INTO queue_track (block_id, position, track_ref_id)
                 SELECT ?1, j.key, r.id
                 FROM json_each(?2) j
                 JOIN library.track t ON t.id = j.value
                 JOIN track_ref r ON r.folder = t.folder AND r.rel_path = t.rel_path",
            )?;
            for (position, block) in queue.blocks().iter().enumerate() {
                let position = i64::try_from(position).unwrap_or(i64::MAX);
                let id: Option<i64> = match &block.kind {
                    BlockKind::Album(album_id) => {
                        let anchor: Option<i64> = track_ref
                            .query_row([block.tracks[0]], |r| r.get(0))
                            .optional()?;
                        match anchor {
                            Some(anchor) => album
                                .query_row(params![position, anchor, album_id], |r| r.get(0))
                                .optional()?,
                            None => None,
                        }
                    }
                    BlockKind::Shuffle(name) => {
                        let id: i64 = shuffled.query_row(params![position, name], |r| r.get(0))?;
                        // Every track in two statements: one at a time took ~6 µs each.
                        let tracks = format!(
                            "[{}]",
                            block
                                .tracks
                                .iter()
                                .map(i64::to_string)
                                .collect::<Vec<_>>()
                                .join(",")
                        );
                        refs.execute([&tracks])?;
                        entries.execute(params![id, tracks])?;
                        Some(id)
                    }
                };
                // A block gone from the library since it was queued isn't saved.
                if first.is_none() {
                    first = id;
                }
            }
        }
        tx.execute(
            "UPDATE queue_state SET block_id = ?1, track = ?2, position_ms = ?3",
            params![
                first,
                i64::try_from(queue.current().map_or(0, |(p, _)| p.track)).unwrap_or(0),
                i64::try_from(position_ms).unwrap_or(0)
            ],
        )?;
        // References nothing points at any more go, so the backup stays small (BAK-2).
        tx.execute(
            "DELETE FROM track_ref WHERE
               NOT EXISTS (SELECT 1 FROM edit WHERE track_ref_id = track_ref.id) AND
               NOT EXISTS (SELECT 1 FROM playlist_entry WHERE track_ref_id = track_ref.id) AND
               NOT EXISTS (SELECT 1 FROM queue_block WHERE track_ref_id = track_ref.id) AND
               NOT EXISTS (SELECT 1 FROM queue_track WHERE track_ref_id = track_ref.id)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Saves where playback is in the saved queue: track `track` of its current block,
    /// `position_ms` into it.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn save_queue_position(&self, track: usize, position_ms: u64) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE queue_state SET track = ?1, position_ms = ?2",
            params![
                i64::try_from(track).unwrap_or(0),
                i64::try_from(position_ms).unwrap_or(0)
            ],
        )?;
        Ok(())
    }

    /// The saved queue, matched to the library as it is now, and the position into its
    /// current track. Blocks whose album or tracks are gone are left out; if the current one
    /// is gone (or its track moved), playback starts at the next block's start.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn load_queue(&self) -> Result<(Queue, u64), DbError> {
        let (current, track, position_ms): (Option<i64>, i64, i64) = self.conn.query_row(
            "SELECT block_id, track, position_ms FROM queue_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT b.id, b.kind, b.title, b.artist, b.mb_release_id,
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
                    anchor: (r.get(5)?, r.get(6)?, r.get(7)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        // Blocks before the current one had ended.
        let start = rows.iter().position(|b| Some(b.id) == current).unwrap_or(0);
        let mut blocks = Vec::new();
        let mut kept_current = false;
        for (i, saved) in rows.iter().enumerate().skip(start) {
            let block = match saved.kind.as_str() {
                "album" => self.find_album(saved)?.map(|album| -> Result<_, DbError> {
                    Ok(NewBlock {
                        kind: BlockKind::Album(album),
                        tracks: self.album_tracks(album)?,
                    })
                }),
                "shuffle" => Some(Ok(NewBlock {
                    kind: BlockKind::Shuffle(saved.title.clone()),
                    tracks: self.saved_tracks(saved.id)?,
                })),
                // Playlist blocks come with playlists (M4).
                _ => None,
            }
            .transpose()?
            .filter(|b| !b.tracks.is_empty());
            if let Some(block) = block {
                kept_current |= i == start && Some(saved.id) == current;
                blocks.push(block);
            }
        }
        let track = usize::try_from(track).unwrap_or(0);
        if kept_current && track < blocks[0].tracks.len() {
            Ok((
                Queue::restored(blocks, track),
                u64::try_from(position_ms).unwrap_or(0),
            ))
        } else {
            Ok((Queue::restored(blocks, 0), 0))
        }
    }

    /// Album `id`'s tracks in play order; empty if it's gone.
    fn album_tracks(&self, id: i64) -> Result<Vec<i64>, DbError> {
        let mut stmt = self.conn.prepare_cached(
            &("SELECT t.id FROM library.track t WHERE t.album_id = ?1 ORDER BY ".to_owned()
                + ALBUM_ORDER),
        )?;
        Ok(stmt
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Artist `id`'s name, its own albums, and the compilations it appears on, oldest
    /// first; `None` if there's no such artist.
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

    /// The library album a saved album block names: by release ID, else title and album
    /// artist, else the album of its anchor track (by path, else content hash).
    fn find_album(&self, saved: &SavedBlock) -> Result<Option<i64>, DbError> {
        if let Some(mb) = &saved.mb_release_id {
            let id = self
                .conn
                .query_row(
                    "SELECT id FROM library.album WHERE lower(mb_release_id) = lower(?1)
                     ORDER BY title = ?2 DESC, id LIMIT 1",
                    params![mb, saved.title],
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
                "SELECT id FROM library.album WHERE title = ?1 AND artist = ?2 ORDER BY id LIMIT 1",
                params![saved.title, saved.artist],
                |r| r.get(0),
            )
            .optional()?;
        if id.is_some() {
            return Ok(id);
        }
        let (folder, rel_path, hash) = &saved.anchor;
        Ok(self
            .conn
            .query_row(
                "SELECT coalesce(
                   (SELECT album_id FROM library.track WHERE folder = ?1 AND rel_path = ?2),
                   (SELECT album_id FROM library.track WHERE content_hash = ?3 LIMIT 1))",
                params![folder, rel_path, hash],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// A saved shuffle's tracks in order, matched to the library (by path, else content
    /// hash); ones gone are left out.
    fn saved_tracks(&self, block: i64) -> Result<Vec<i64>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT coalesce(
               (SELECT id FROM library.track t WHERE t.folder = r.folder AND t.rel_path = r.rel_path),
               (SELECT id FROM library.track t WHERE t.content_hash = r.content_hash LIMIT 1))
             FROM queue_track q JOIN track_ref r ON r.id = q.track_ref_id
             WHERE q.block_id = ?1 ORDER BY q.position",
        )?;
        let ids: Vec<Option<i64>> = stmt
            .query_map([block], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(ids.into_iter().flatten().collect())
    }
}

/// An artist's name, its own albums, and the compilations it appears on.
struct ArtistAlbums {
    name: String,
    own: Vec<i64>,
    appears: Vec<i64>,
}

/// A `queue_block` row with its anchor track's reference.
struct SavedBlock {
    id: i64,
    kind: String,
    title: Option<String>,
    artist: Option<String>,
    mb_release_id: Option<String>,
    anchor: (Option<String>, Option<String>, Option<Vec<u8>>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Block;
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
        // An artist: its own albums' tracks and its own from the compilation.
        let band_songs = db.shuffle_songs(View::Artist(band(&db)), 7).unwrap();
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
        // shuffle albums: its own albums only, each in track order.
        let band_albums = db.shuffle_albums(View::Artist(band(&db)), 7).unwrap();
        let ids = sorted(
            band_albums
                .iter()
                .map(|b| match b.kind {
                    BlockKind::Album(a) => a,
                    BlockKind::Shuffle(_) => 0,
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
                .map(|b: &Block| (b.kind.clone(), b.tracks.clone()))
                .collect(),
            q.current().map(|(_, t)| t),
        )
    }

    /// Album One at its second track, a Band song shuffle, then album Two.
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
        let q = queued(&mut db);
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded), shape(&q));
        assert_eq!(ms, 1234);
        // Position alone.
        db.save_queue_position(2, 99).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.current().unwrap().1, track(&db, "one/3.flac"));
        assert_eq!(ms, 99);
        // An emptied queue saves as empty.
        db.save_queue(&Queue::default(), 0).unwrap();
        assert_eq!(db.load_queue().unwrap(), (Queue::default(), 0));
    }

    #[test]
    fn the_saved_queue_follows_the_library() {
        let mut db = library();
        let q = queued(&mut db);
        let shuffled = q.blocks()[1].tracks.clone();
        // A rescan: One renamed (its release ID still matches), Two renamed and re-tagged
        // (found by its anchor track), a shuffled file moved (found by its hash) and one
        // deleted.
        db.conn
            .execute_batch(
                "UPDATE library.album SET title = 'One (remaster)' WHERE title = 'One';
                 UPDATE library.album SET title = 'Deux', artist = 'Bande' WHERE title = 'Two';
                 UPDATE library.track SET rel_path = 'moved/1.flac' WHERE rel_path = 'mix/1.flac';
                 DELETE FROM library.track WHERE rel_path = 'mix/3.flac';",
            )
            .unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        let mix3 = shuffled.iter().position(|&t| {
            !db.conn
                .query_row(
                    "SELECT count(*) = 1 FROM library.track WHERE id = ?1",
                    [t],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
        });
        let mut want = shuffled.clone();
        want.remove(mix3.unwrap());
        assert_eq!(loaded.blocks().len(), 3);
        assert_eq!(
            loaded.blocks()[0].kind,
            BlockKind::Album(album(&db, "One (remaster)"))
        );
        assert_eq!(loaded.blocks()[1].tracks, want);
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
            .execute_batch(
                "UPDATE library.album SET mb_release_id = 'BBBB', title = 'One'
                 WHERE title = 'One (remaster)';",
            )
            .unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks()[0].kind, BlockKind::Album(album(&db, "One")));
        // The playing album gone (and its tracks from the shuffle): the next block, from
        // its start.
        let one = ["one/1.flac", "one/2.flac", "one/3.flac"].map(|p| track(&db, p));
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path LIKE 'one/%'", [])
            .unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 2);
        let first = *want.iter().find(|t| !one.contains(t)).unwrap();
        assert_eq!((loaded.current().unwrap().1, ms), (first, 0));
    }

    #[test]
    fn unreferenced_track_refs_are_dropped() {
        let mut db = library();
        queued(&mut db);
        let refs = |db: &Db| -> i64 {
            db.conn
                .query_row("SELECT count(*) FROM track_ref", [], |r| r.get(0))
                .unwrap()
        };
        // Seven shuffled tracks; both anchors (One's and Two's first tracks) among them.
        assert_eq!(refs(&db), 7);
        // An edit keeps its track's reference.
        db.conn
            .execute_batch(
                "INSERT INTO edit (track_ref_id, field, value, edited_at)
                 SELECT id, 'TITLE', '[\"x\"]', 0 FROM track_ref WHERE rel_path = 'two/2.flac';",
            )
            .unwrap();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(&db, "Solo")]).unwrap(), 0);
        db.save_queue(&q, 0).unwrap();
        let paths: Vec<String> = db
            .conn
            .prepare("SELECT rel_path FROM track_ref ORDER BY rel_path")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(paths, ["solo/1.flac", "two/2.flac"]);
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
                     VALUES ('f', ?1, 1, 1, CAST(?1 AS BLOB), ?2, ?3)",
                    params![path, a, t],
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
        time("save again", &mut || db.save_queue(&q, 0).unwrap());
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
    }
}
