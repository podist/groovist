// SPDX-License-Identifier: MIT
//! The queue and the library: blocks built from albums and views (QUE-1 to QUE-6), and the
//! queue kept in `userdata.db` across restarts (PLY-11).
//!
//! Albums are stored by identity (release ID, else title and album artist), with an anchor
//! track as a fallback, so a queued album follows its album through rescans and regrouping.
//! A song queued alone (from search) is stored as a `track_ref`, found again by path or content
//! hash. A song shuffle isn't saved: it lasts until the app closes, and a restart goes on from the
//! next album block. The current track is stored as a `track_ref` (folder and path, with the content hash to find
//! a moved file), so playback resumes on that song even if tracks before it came or went.

use rusqlite::{Connection, OptionalExtension, params};

use crate::db::{Db, DbError};
use crate::library::{ALBUM_ORDER, ReleaseGroup, fold, title_or_file_name};
use crate::queue::{BlockKind, NewBlock, Part, Queue, View, shuffle};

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
    /// on. On a playlist: every track its entries play, each once. Empty (no block) if the
    /// view has none.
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
            View::Playlist(id) => {
                let Some(name) = self.playlist_name(id)? else {
                    return Ok(Vec::new());
                };
                let mut tracks = self
                    .playlist_block(id, None, Part::default())?
                    .map_or_else(Vec::new, |b| b.tracks);
                tracks.sort_unstable();
                tracks.dedup();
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
    /// `seed`, each in track order. On an artist, only its own albums. On a playlist, one
    /// block of its entries shuffled, each album whole.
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
            View::Playlist(id) => {
                return Ok(self
                    .playlist_block(id, Some(seed), Part::default())?
                    .into_iter()
                    .collect());
            }
        };
        shuffle(&mut ids, seed);
        self.album_blocks(&ids)
    }

    /// Queued album block `block` (album `album`, queued with `tracks`) as the library has
    /// it now: the album its tracks are in (a rescan can regroup them, or give a gone album's
    /// id to another); if none of them is left (its files renamed or moved: new ids), the
    /// album its saved row names, as [`Db::load_queue`] finds it. In track order; `None` if
    /// it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_now(
        &self,
        block: u64,
        album: i64,
        tracks: &[i64],
    ) -> Result<Option<NewBlock>, DbError> {
        let mut found = block_album(&self.conn, album, tracks)?;
        if found.is_none()
            && let Some(&row) = self.saved_rows.get(&block)
            && let Some(saved) = saved_blocks(&self.conn, Some(row))?.first()
        {
            found = self.find_album(&saved.album)?;
        }
        Ok(match found {
            Some(id) => self.album_blocks(&[id])?.pop(),
            None => None,
        })
    }

    /// Track `id` alone, as a block; `None` if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_block(&self, id: i64) -> Result<Option<NewBlock>, DbError> {
        let found: Option<i64> = self
            .conn
            .query_row("SELECT id FROM library.track WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(found.map(|id| NewBlock {
            kind: BlockKind::Track,
            tracks: vec![id],
        }))
    }

    /// Queued song block `block` (track `track` when queued) as the library has it now: the
    /// song its saved row names, by path or content hash (an id alone can't be trusted: one
    /// freed by a removed file goes to the next file stored); `track` itself only for a block
    /// not saved yet. `None` if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_now(&self, block: u64, track: i64) -> Result<Option<NewBlock>, DbError> {
        let Some(&row) = self.saved_rows.get(&block) else {
            return self.track_block(track);
        };
        match saved_blocks(&self.conn, Some(row))?.first() {
            Some(saved) => match self.track_of(&saved.album.anchor)? {
                Some(id) => self.track_block(id),
                None => Ok(None),
            },
            None => Ok(None),
        }
    }

    /// Tracks `ids` as the player shows them, in that order; ones gone are left out.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn queued_tracks(&self, ids: &[i64]) -> Result<Vec<QueuedTrack>, DbError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.rel_path, t.duration_ms, a.id, a.title, a.artist, a.cover,
                    (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                     ORDER BY ord LIMIT 1),
                    (SELECT group_concat(value, ', ') FROM
                       (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'ARTIST'
                        ORDER BY ord))
             FROM library.track t JOIN library.album a ON a.id = t.album_id
             WHERE t.id = ?1",
        )?;
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            let row = stmt
                .query_row([id], |r| {
                    let path: String = r.get(0)?;
                    let album_artist: String = r.get(4)?;
                    Ok(QueuedTrack {
                        id,
                        title: title_or_file_name(r.get(6)?, &path),
                        artist: r
                            .get::<_, Option<String>>(7)?
                            .unwrap_or_else(|| album_artist.clone()),
                        album: r.get(3)?,
                        album_id: r.get(2)?,
                        album_artist,
                        duration_ms: u64::try_from(r.get::<_, Option<i64>>(1)?.unwrap_or(0))
                            .unwrap_or(0),
                        cover: r.get(5)?,
                    })
                })
                .optional()?;
            out.extend(row);
        }
        Ok(out)
    }

    /// Saves the queue's album blocks and where it is (`position_ms` into its current track),
    /// replacing what was saved. Song shuffles aren't saved: if one is playing, the next
    /// album block's start is saved as the place. Run after the queue's blocks change; a move within the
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
            let mut song = tx.prepare_cached(
                "INSERT INTO queue_block (position, kind, track_ref_id) VALUES (?1, 'track', ?2)
                 RETURNING id",
            )?;
            // One deleted since it was queued isn't saved.
            let mut playlist = tx.prepare_cached(
                "INSERT INTO queue_block (position, kind, playlist_id, seed, part)
                 SELECT ?1, 'playlist', id, ?3, ?4 FROM playlist WHERE id = ?2
                 RETURNING id",
            )?;
            for (position, block) in queue.blocks().iter().enumerate() {
                let id: Option<i64> = match &block.kind {
                    BlockKind::Album(album_id) => {
                        // The album its tracks are in now: a rescan can give a gone album's id
                        // to another.
                        let album_id = block_album(&tx, *album_id, &block.tracks)?;
                        // The album's first track as it is now (the block's may be stale).
                        let anchor = match album_id {
                            Some(id) => album_tracks(&tx, id)?.first().copied(),
                            None => None,
                        };
                        let anchor = match anchor {
                            Some(track) => track_ref(&tx, track)?,
                            None => None,
                        };
                        match anchor {
                            Some(anchor) => album
                                .query_row(params![int(position), anchor, album_id], |r| r.get(0))
                                .optional()?,
                            None => None,
                        }
                    }
                    BlockKind::Playlist { id, seed, part, .. } => playlist
                        .query_row(
                            params![int(position), id, seed.map(signed), part_text(part)],
                            |r| r.get(0),
                        )
                        .optional()?,
                    BlockKind::Track => match track_ref(&tx, block.tracks[0])? {
                        Some(r) => Some(song.query_row(params![int(position), r], |r| r.get(0))?),
                        None => None,
                    },
                    BlockKind::Shuffle(_) => None,
                };
                // A block gone from the library since it was queued isn't saved.
                // Neither is a song shuffle.
                if let Some(id) = id {
                    saved.push((position, id));
                }
            }
        }
        // Where playback is, in the playing block; if that one wasn't saved, the next saved
        // block's start.
        let live = match saved.first() {
            Some(&(0, id)) => {
                let (track, r) = current_ref(&tx, queue)?;
                set_state(&tx, Some(id), track, position_ms, r)?;
                true
            }
            first => {
                set_state(&tx, first.map(|&(_, id)| id), 0, 0, None)?;
                false
            }
        };
        drop_unreferenced(&tx)?;
        tx.commit()?;
        self.saved_block = Some((queue.blocks().first().map(|b| b.id), live));
        self.saved_rows = saved
            .iter()
            .map(|&(position, row)| (queue.blocks()[position].id, row))
            .collect();
        Ok(())
    }

    /// Saves where playback is (the current track, `position_ms` into it), cheaply if the
    /// current block is the one saved as current; otherwise (playback moved into the next
    /// block, or the saved place is out of date) the whole queue is saved. Nothing while the
    /// queue is as last saved or loaded but its current block isn't saved (a song shuffle,
    /// an album gone from the library, an empty queue).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn save_queue_position(&mut self, queue: &Queue, position_ms: u64) -> Result<(), DbError> {
        let current = queue.blocks().first().map(|b| b.id);
        match self.saved_block {
            Some((first, true)) if first == current => {}
            Some((first, false)) if first == current => return Ok(()),
            _ => return self.save_queue(queue, position_ms),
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
    /// still scanning, what's missing now may come back. Call it once the library is scanned
    /// (after a restore, once it's rematched): the next queue change saves what it returned.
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
        let rows = saved_blocks(&self.conn, None)?;
        // Blocks before the current one had ended.
        let start = rows.iter().position(|b| Some(b.id) == current).unwrap_or(0);
        let mut blocks = Vec::new();
        let mut loaded_rows = Vec::new();
        let mut first_row = None;
        for saved in rows.iter().skip(start) {
            let block = match saved.kind.as_str() {
                "album" => match self.find_album(&saved.album)? {
                    Some(album) => self.album_blocks(&[album])?,
                    None => Vec::new(),
                },
                "playlist" => match saved.playlist {
                    Some(id) => self
                        .playlist_block(id, saved.seed.map(unsigned), saved.part.clone())?
                        .into_iter()
                        .collect(),
                    None => Vec::new(),
                },
                "track" => match self.track_of(&saved.album.anchor)? {
                    Some(id) => self.track_block(id)?.into_iter().collect(),
                    None => Vec::new(),
                },
                _ => Vec::new(),
            };
            if let Some(block) = block.into_iter().find(|b| !b.tracks.is_empty()) {
                first_row.get_or_insert(saved.id);
                blocks.push(block);
                loaded_rows.push(saved.id);
            }
        }
        if first_row.is_some() && first_row == current {
            let tracks = &blocks[0].tracks;
            let heard = match current_ref {
                Some(r) => self.ref_track(r)?,
                None => None,
            };
            let at = usize::try_from(track).unwrap_or(0);
            // Its saved place if the track is still there (a playlist can hold it twice),
            // else wherever it is now.
            let place = heard.and_then(|t| {
                if tracks.get(at) == Some(&t) {
                    Some(at)
                } else {
                    tracks.iter().position(|&x| x == t)
                }
            });
            // Gone from a playlist with nothing after its place (its playing entry removed,
            // the last of its part): the playlist is done, as the playing block gone.
            let done = place.is_none()
                && at >= tracks.len()
                && matches!(blocks[0].kind, BlockKind::Playlist { .. });
            if !done {
                let (i, ms) = match place {
                    Some(i) => (i, u64::try_from(position_ms).unwrap_or(0)),
                    // The track it was on is gone: its place, from the start.
                    None => (at.min(tracks.len() - 1), 0),
                };
                let queue = Queue::restored(blocks, i);
                self.saved_block = Some((queue.blocks().first().map(|b| b.id), true));
                self.saved_rows = rows_of(&queue, &loaded_rows);
                return Ok((queue, ms));
            }
            blocks.remove(0);
            loaded_rows.remove(0);
        }
        // The playing block is gone: the next one's start. The saved place is left alone (the
        // block may come back once the library is scanned); the first save replaces it. With
        // nothing to play, nothing changed: position saves leave it alone too.
        self.saved_block = if blocks.is_empty() {
            Some((None, false))
        } else {
            None
        };
        let queue = Queue::restored(blocks, 0);
        self.saved_rows = rows_of(&queue, &loaded_rows);
        Ok((queue, 0))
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
    pub(crate) fn track_of(&self, r: &Ref) -> Result<Option<i64>, DbError> {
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

    /// The library album a saved album (a queue block or playlist entry) names: by release
    /// ID, else title and album artist (preferring its anchor track's album, then the edition
    /// that has a release ID only if the saved one had one), else the album of its anchor
    /// track.
    pub(crate) fn find_album(&self, saved: &AlbumKey) -> Result<Option<i64>, DbError> {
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
                 ORDER BY id = ?4 DESC, (mb_release_id IS NULL) = (?3 IS NULL) DESC, id
                 LIMIT 1",
                params![saved.title, saved.artist, saved.mb_release_id, anchor_album],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id.or(anchor_album))
    }
}

/// The album a queued album block holds now: `album` if any of its `tracks` is still in it,
/// else the album of one of them (regrouped); `None` if they're all gone.
fn block_album(conn: &Connection, album: i64, tracks: &[i64]) -> Result<Option<i64>, DbError> {
    let ids = tracks
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(conn
        .query_row(
            "SELECT album_id FROM library.track
             WHERE id IN (SELECT value FROM json_each(?1)) AND album_id IS NOT NULL
             ORDER BY album_id = ?2 DESC, album_id LIMIT 1",
            params![format!("[{ids}]"), album],
            |r| r.get(0),
        )
        .optional()?)
}

/// Each block of a loaded `queue` with the saved row it came from (`rows`, in order).
fn rows_of(queue: &Queue, rows: &[i64]) -> std::collections::HashMap<u64, i64> {
    queue
        .blocks()
        .iter()
        .zip(rows)
        .map(|(b, &row)| (b.id, row))
        .collect()
}

/// The saved `queue_block` rows in play order (only row `only`, if given), with their
/// anchor tracks' references.
fn saved_blocks(conn: &Connection, only: Option<i64>) -> Result<Vec<SavedBlock>, DbError> {
    let mut stmt = conn.prepare_cached(
        "SELECT b.id, b.kind, b.title, b.artist, b.mb_release_id,
                r.folder, r.rel_path, r.content_hash, b.playlist_id, b.seed, b.part
         FROM queue_block b LEFT JOIN track_ref r ON r.id = b.track_ref_id
         WHERE ?1 IS NULL OR b.id = ?1
         ORDER BY b.position",
    )?;
    Ok(stmt
        .query_map([only], |r| {
            Ok(SavedBlock {
                id: r.get(0)?,
                kind: r.get(1)?,
                album: AlbumKey {
                    title: r.get(2)?,
                    artist: r.get(3)?,
                    mb_release_id: r.get(4)?,
                    anchor: Ref {
                        folder: r.get(5)?,
                        rel_path: r.get(6)?,
                        hash: r.get(7)?,
                    },
                },
                playlist: r.get(8)?,
                seed: r.get(9)?,
                part: part_of(r.get::<_, Option<String>>(10)?.as_deref()),
            })
        })?
        .collect::<Result<_, _>>()?)
}

/// `part` as saved in `queue_block.part`: `None` for every entry, else `only:` or `except:`
/// and the entry ids.
fn part_text(part: &Part) -> Option<String> {
    let (word, ids) = match part {
        Part::All => return None,
        Part::Only(ids) => ("only", ids),
        Part::Except(ids) => ("except", ids),
    };
    let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
    Some(format!("{word}:{}", ids.join(",")))
}

/// A saved `queue_block.part`, as [`part_text`] wrote it; anything else is every entry.
fn part_of(text: Option<&str>) -> Part {
    let Some((word, ids)) = text.and_then(|t| t.split_once(':')) else {
        return Part::All;
    };
    let ids = ids.split(',').filter_map(|id| id.parse().ok()).collect();
    match word {
        "only" => Part::Only(ids),
        "except" => Part::Except(ids),
        _ => Part::All,
    }
}

/// Album `id`'s tracks in play order; empty if it's gone.
pub(crate) fn album_tracks(conn: &Connection, id: i64) -> Result<Vec<i64>, DbError> {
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
pub(crate) fn track_ref(conn: &Connection, track: i64) -> Result<Option<i64>, DbError> {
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
pub(crate) fn drop_unreferenced(conn: &Connection) -> Result<(), DbError> {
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
pub(crate) fn int<T: TryInto<i64>>(n: T) -> i64 {
    n.try_into().unwrap_or(i64::MAX)
}

/// A seed as SQLite's integer, bit for bit.
fn signed(seed: u64) -> i64 {
    i64::from_ne_bytes(seed.to_ne_bytes())
}

/// A seed saved by [`signed`].
fn unsigned(seed: i64) -> u64 {
    u64::from_ne_bytes(seed.to_ne_bytes())
}

/// A queued track as the player shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedTrack {
    pub id: i64,
    /// TITLE, else the file name without its extension.
    pub title: String,
    /// Its ARTIST values joined, else the album's artist.
    pub artist: String,
    pub album: String,
    pub album_id: i64,
    pub album_artist: String,
    pub duration_ms: u64,
    /// The album's cover thumbnail hash.
    pub cover: Option<Vec<u8>>,
}

/// An artist's name, its own albums, and the compilations it appears on.
struct ArtistAlbums {
    name: String,
    own: Vec<i64>,
    appears: Vec<i64>,
}

/// A saved track reference.
pub(crate) struct Ref {
    pub(crate) folder: Option<String>,
    pub(crate) rel_path: Option<String>,
    pub(crate) hash: Option<Vec<u8>>,
}

/// A saved album's identity (LIB-5) and its anchor track (PLS-2).
pub(crate) struct AlbumKey {
    pub(crate) title: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) mb_release_id: Option<String>,
    pub(crate) anchor: Ref,
}

/// A `queue_block` row with its album, if it's an album block (a song block's song is the
/// album's anchor).
struct SavedBlock {
    id: i64,
    kind: String,
    album: AlbumKey,
    /// A playlist block's playlist, seed and part.
    playlist: Option<i64>,
    seed: Option<i64>,
    part: Part,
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

    /// A track added to album `title` (as a rescan would), at `number`.
    fn add_track(db: &Db, path: &str, title: &str, number: i64) -> i64 {
        db.conn
            .query_row(
                "INSERT INTO library.track (folder, rel_path, size, mtime_ms, content_hash,
                                            album_id, number)
                 VALUES ('f', ?1, 1, 1, CAST(?1 AS BLOB), ?2, ?3) RETURNING id",
                params![path, album(db, title), number],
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
                    BlockKind::Shuffle(_) | BlockKind::Playlist { .. } | BlockKind::Track => 0,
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

    /// What a restart brings back of `q`: its album blocks (a song shuffle isn't saved).
    fn saved(q: &Queue) -> (Vec<(BlockKind, Vec<i64>)>, Option<i64>) {
        let (blocks, current) = shape(q);
        (
            blocks
                .into_iter()
                .filter(|(kind, _)| matches!(kind, BlockKind::Album(_)))
                .collect(),
            current,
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
    fn playlists_play_shuffle_and_come_back() {
        use crate::playlist::Item;
        let mut db = library();
        let p = db.create_playlist("road", 1).unwrap();
        let (one, two) = (album(&db, "One"), album(&db, "Two"));
        db.add_to_playlist(
            p,
            &[
                Item::Album(two),
                Item::Track(track(&db, "solo/1.flac")),
                Item::Album(one),
            ],
        )
        .unwrap();
        // shuffle songs: every track once, labelled with the playlist.
        db.add_to_playlist(p, &[Item::Track(track(&db, "two/1.flac"))])
            .unwrap();
        let songs = db.shuffle_songs(View::Playlist(p), 5).unwrap();
        assert_eq!(songs[0].kind, BlockKind::Shuffle(Some("road".into())));
        assert_eq!(songs[0].tracks.len(), 6);
        assert_eq!(db.shuffle_songs(View::Playlist(-1), 5).unwrap(), []);
        assert_eq!(db.shuffle_albums(View::Playlist(-1), 5).unwrap(), []);
        // Played, then a shuffle of its entries queued after it.
        let mut q = Queue::default();
        q.play(
            db.playlist_block(p, None, Part::default())
                .unwrap()
                .into_iter()
                .collect(),
            3,
        );
        q.add(db.shuffle_albums(View::Playlist(p), 9).unwrap());
        db.save_queue(&q, 77).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded), shape(&q));
        assert_eq!(ms, 77);
        // Two/1 is in the playlist twice; the saved place keeps the second.
        let at = q.blocks()[0]
            .tracks
            .iter()
            .rposition(|&t| t == track(&db, "two/1.flac"))
            .unwrap();
        q.skip_to(at);
        db.save_queue_position(&q, 5).unwrap();
        assert_eq!(db.load_queue().unwrap().0.current().unwrap().0.track, at);
        // An edit to the playlist shows after a restart.
        let first = db.playlist_page(p).unwrap().unwrap().entries[0].id;
        db.remove_entries(p, &[first]).unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks()[0].tracks.len(), 5);
        // A deleted playlist isn't saved.
        db.delete_playlist(p).unwrap();
        db.save_queue(&q, 0).unwrap();
        assert!(db.load_queue().unwrap().0.is_empty());
    }

    #[test]
    fn a_playlist_split_by_play_next_comes_back_in_its_parts() {
        use crate::playlist::Item;
        let mut db = library();
        let p = db.create_playlist("road", 1).unwrap();
        let (one, two) = (album(&db, "One"), album(&db, "Two"));
        db.add_to_playlist(
            p,
            &[
                Item::Album(two),
                Item::Track(track(&db, "solo/1.flac")),
                Item::Album(one),
            ],
        )
        .unwrap();
        let mut q = Queue::default();
        q.play(
            db.playlist_block(p, None, Part::default())
                .unwrap()
                .into_iter()
                .collect(),
            1,
        );
        q.play_next(db.album_blocks(&[one]).unwrap());
        db.save_queue(&q, 42).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        let parts = |q: &Queue| -> Vec<(BlockKind, Vec<i64>)> {
            q.blocks()
                .iter()
                .map(|b| (b.kind.clone(), b.tracks.clone()))
                .collect()
        };
        assert_eq!(parts(&loaded), parts(&q));
        assert_eq!(loaded.blocks().len(), 3);
        assert_eq!((loaded.current(), ms), (q.current(), 42));
        // The rest's first entry removed, and its last moved first: each part keeps its own.
        let entries = db.playlist_page(p).unwrap().unwrap().entries;
        db.remove_entries(p, &[entries[1].id]).unwrap();
        db.move_entries(p, &[entries[2].id], true).unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        let tracks: Vec<usize> = loaded.blocks().iter().map(|b| b.tracks.len()).collect();
        assert_eq!(tracks, [2, 3, 3]);
        assert_eq!(loaded.current(), q.current());
        // The playing entry removed: after a restart, on to the album put next.
        db.remove_entries(p, &[entries[0].id]).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        let tracks: Vec<usize> = loaded.blocks().iter().map(|b| b.tracks.len()).collect();
        assert_eq!((tracks, ms), (vec![3, 3], 0));
        assert_eq!(loaded.blocks()[0].kind, BlockKind::Album(one));
        // A saved part that can't be read is every entry.
        assert_eq!(part_of(Some("odd")), Part::All);
        assert_eq!(part_of(Some("some:1")), Part::All);
        assert_eq!(part_of(Some("only:1,x")), Part::Only(vec![1]));
    }

    #[test]
    fn a_playing_playlist_deleted_leaves_the_rest_saved() {
        use crate::playlist::Item;
        let mut db = library();
        let p = db.create_playlist("road", 1).unwrap();
        db.add_to_playlist(p, &[Item::Track(track(&db, "solo/1.flac"))])
            .unwrap();
        let mut q = Queue::default();
        q.play(
            db.playlist_block(p, None, Part::default())
                .unwrap()
                .into_iter()
                .collect(),
            0,
        );
        q.add(db.album_blocks(&[album(&db, "One")]).unwrap());
        db.save_queue(&q, 5).unwrap();
        // Deleted while it plays (or replaced by an import): after a restart the queue goes
        // on with the album.
        db.delete_playlist(p).unwrap();
        db.save_queue_position(&q, 9).unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 1);
        assert_eq!(loaded.blocks()[0].kind, BlockKind::Album(album(&db, "One")));
        assert!(loaded.current().is_some());
    }

    #[test]
    fn the_queue_comes_back_after_a_restart() {
        let mut db = library();
        assert_eq!(db.load_queue().unwrap(), (Queue::default(), 0));
        let mut q = queued(&mut db);
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded), saved(&q));
        assert_eq!(ms, 1234);
        // A move within the block.
        q.skip_to(2);
        db.save_queue_position(&q, 99).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.current().unwrap().1, track(&db, "one/3.flac"));
        assert_eq!(ms, 99);
        // Into the song shuffle, with only position saves: a restart starts album Two.
        q.skip_next();
        db.save_queue_position(&q, 5).unwrap();
        q.skip_to(1);
        db.save_queue_position(&q, 6).unwrap();
        let two = db.album_blocks(&[album(&db, "Two")]).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 1);
        assert_eq!(
            (
                loaded.blocks()[0].tracks.clone(),
                loaded.current().unwrap().0.track,
                ms
            ),
            (two[0].tracks.clone(), 0, 0)
        );
        // Into album Two: saved whole again.
        q.next_album();
        q.skip_to(1);
        db.save_queue_position(&q, 7).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!((shape(&loaded), ms), (saved(&q), 7));
        // A whole-library shuffle alone: nothing comes back.
        let mut lib = Queue::default();
        lib.replace(db.shuffle_songs(View::Library, 5).unwrap());
        db.save_queue(&lib, 0).unwrap();
        assert_eq!(db.load_queue().unwrap(), (Queue::default(), 0));
        // An emptied queue saves as empty.
        db.save_queue(&Queue::default(), 0).unwrap();
        assert_eq!(db.load_queue().unwrap(), (Queue::default(), 0));
    }

    #[test]
    fn the_saved_queue_follows_the_library() {
        let mut db = library();
        queued(&mut db);
        // A rescan: One renamed (its release ID still matches), Two renamed and re-tagged
        // (found by its anchor track).
        db.conn
            .execute_batch(
                "UPDATE library.album SET title = 'One (remaster)' WHERE title = 'One';
                 UPDATE library.album SET title = 'Deux', artist = 'Bande' WHERE title = 'Two';",
            )
            .unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 2);
        assert_eq!(
            loaded.blocks()[0].kind,
            BlockKind::Album(album(&db, "One (remaster)"))
        );
        assert_eq!(
            loaded.blocks()[1].kind,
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
        // Gone before a save: album Two's start is saved as the place, not One's track.
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path LIKE 'one/%'", [])
            .unwrap();
        q.skip_to(2);
        db.save_queue(&q, 5000).unwrap();
        let (loaded, ms) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks().len(), 1);
        let first = loaded.blocks()[0].tracks[0];
        assert_eq!((loaded.current().unwrap().1, ms), (first, 0));
        // Its album row gone too (no identity or anchor matches): the same.
        db.conn
            .execute("DELETE FROM library.album WHERE title = 'One'", [])
            .unwrap();
        assert_eq!(db.load_queue().unwrap().0.blocks().len(), 1);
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
    fn the_anchor_picks_the_edition_once_its_release_id_is_gone() {
        let mut db = library();
        // "One" (release ID AAAA) and a deluxe "One" by Band with another release ID.
        db.conn
            .execute_batch(
                "INSERT INTO library.album (id, title, artist, mb_release_id, track_count,
                                            duration_ms)
                 VALUES (-5, 'One', 'Band', 'DDDD', 1, 0);
                 INSERT INTO library.track (folder, rel_path, size, mtime_ms, album_id)
                 VALUES ('f', 'deluxe/1.flac', 1, 1, -5);",
            )
            .unwrap();
        let one: i64 = db
            .conn
            .query_row(
                "SELECT id FROM library.album WHERE mb_release_id = 'AAAA'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[one]).unwrap(), 0);
        db.save_queue(&q, 0).unwrap();
        // Its release ID removed from the tags.
        db.conn
            .execute(
                "UPDATE library.album SET mb_release_id = NULL WHERE id = ?1",
                [one],
            )
            .unwrap();
        assert_eq!(
            db.load_queue().unwrap().0.blocks()[0].kind,
            BlockKind::Album(one)
        );
    }

    #[test]
    fn a_reused_album_id_saves_what_the_block_holds() {
        let mut db = library();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(&db, "Solo")]).unwrap(), 0);
        q.add(db.album_blocks(&[album(&db, "Two")]).unwrap());
        // Solo deleted by a rescan and its id given to a new album; Two's tracks regrouped
        // into another album.
        let solo = album(&db, "Solo");
        db.conn
            .execute_batch(&format!(
                "DELETE FROM library.track WHERE album_id = {solo};
                 UPDATE library.album SET title = 'New' WHERE id = {solo};
                 INSERT INTO library.track (folder, rel_path, size, mtime_ms, album_id)
                 VALUES ('f', 'new/1.flac', 1, 1, {solo});
                 INSERT INTO library.album (id, title, artist, track_count, duration_ms)
                 VALUES (-7, 'Two (disc)', 'Band', 2, 0);
                 UPDATE library.track SET album_id = -7 WHERE rel_path LIKE 'two/%';"
            ))
            .unwrap();
        db.save_queue(&q, 0).unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded).0.len(), 1);
        assert_eq!(loaded.blocks()[0].kind, BlockKind::Album(-7));
    }

    #[test]
    fn position_saves_leave_a_place_they_cant_improve() {
        let mut db = library();
        let mut q = queued(&mut db);
        let state = |db: &Db| -> i64 {
            db.conn
                .query_row("SELECT position_ms FROM queue_state", [], |r| r.get(0))
                .unwrap()
        };
        let blocks = |db: &Db| -> i64 {
            db.conn
                .query_row("SELECT count(*) FROM queue_block", [], |r| r.get(0))
                .unwrap()
        };
        // The playing album gone: saved once with Two as the place, then left alone.
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path LIKE 'one/%'", [])
            .unwrap();
        db.save_queue(&q, 10).unwrap();
        db.conn
            .execute("UPDATE queue_state SET position_ms = 4242", [])
            .unwrap();
        q.skip_to(2);
        db.save_queue_position(&q, 20).unwrap();
        assert_eq!(state(&db), 4242);
        // A library with nothing in it yet (a restore, before the scan): nothing loads, and
        // position saves don't replace the saved queue with the empty one.
        let mut db = library();
        queued(&mut db);
        db.conn
            .execute_batch("DELETE FROM library.track; DELETE FROM library.album;")
            .unwrap();
        let (empty, _) = db.load_queue().unwrap();
        assert_eq!(empty, Queue::default());
        db.save_queue_position(&empty, 0).unwrap();
        assert_eq!(blocks(&db), 2);
    }

    #[test]
    fn queued_tracks_show_their_album() {
        let db = library();
        let mix = track(&db, "mix/1.flac");
        let one = track(&db, "one/1.flac");
        let got = db.queued_tracks(&[mix, -1, one]).unwrap();
        assert_eq!(got.iter().map(|t| t.id).collect::<Vec<_>>(), [mix, one]);
        assert_eq!(got[1].album, "One");
        assert_eq!(got[1].album_artist, "Band");
        // Its own ARTIST; none of its own: the album's. No TITLE: the file name.
        assert_eq!(
            (got[0].artist.as_str(), got[0].title.as_str()),
            ("Band", "1")
        );
        assert_eq!(got[1].artist, "Band");
        assert_eq!(got[0].album_artist, "Various Artists");
        // The album a block holds now, after a regroup moved its tracks.
        let two = album(&db, "Two");
        let tracks = db.album_blocks(&[two]).unwrap()[0].tracks.clone();
        assert_eq!(
            db.album_now(0, two, &tracks).unwrap().unwrap().kind,
            BlockKind::Album(two)
        );
        db.conn
            .execute("DELETE FROM library.track WHERE album_id = ?1", [two])
            .unwrap();
        assert_eq!(db.album_now(0, two, &tracks).unwrap(), None);
    }

    #[test]
    fn a_song_alone_is_saved_and_follows_its_file() {
        let mut db = library();
        let song = track(&db, "two/2.flac");
        assert_eq!(db.track_block(-1).unwrap(), None);
        let block = db.track_block(song).unwrap().unwrap();
        assert_eq!(
            (block.kind.clone(), block.tracks.clone()),
            (BlockKind::Track, vec![song])
        );
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(&db, "One")]).unwrap(), 0);
        q.add(vec![block]);
        db.save_queue(&q, 0).unwrap();
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(shape(&loaded), shape(&q));
        // Still there: the same block.
        let id = loaded.blocks()[1].id;
        assert_eq!(db.track_now(id, song).unwrap().unwrap().tracks, [song]);
        // Its file moved: a new id, found by its content hash; while queued, and on a load.
        db.conn
            .execute_batch(&format!(
                "INSERT INTO library.track (id, folder, rel_path, size, mtime_ms, album_id, number,
                                            content_hash)
                 SELECT 9000, 'f', 'moved/2.flac', 1, 1, album_id, number, content_hash
                 FROM library.track WHERE id = {song};
                 DELETE FROM library.track WHERE id = {song};"
            ))
            .unwrap();
        assert_eq!(db.track_now(id, song).unwrap().unwrap().tracks, [9000]);
        // A block never saved: its track, if it's there.
        assert_eq!(db.track_now(999, song).unwrap(), None);
        assert_eq!(db.track_now(999, 9000).unwrap().unwrap().tracks, [9000]);
        // Its old id given to another file: not taken for it.
        db.conn
            .execute_batch(&format!(
                "INSERT INTO library.track (id, folder, rel_path, size, mtime_ms, content_hash)
                 VALUES ({song}, 'f', 'other.flac', 1, 1, x'00');"
            ))
            .unwrap();
        assert_eq!(db.track_now(id, song).unwrap().unwrap().tracks, [9000]);
        let (loaded, _) = db.load_queue().unwrap();
        assert_eq!(loaded.blocks()[1].tracks, [9000]);
        // Gone: not loaded, and gone while queued.
        db.conn
            .execute("DELETE FROM library.track WHERE id = 9000", [])
            .unwrap();
        assert_eq!(db.load_queue().unwrap().0.blocks().len(), 1);
        assert_eq!(db.track_now(id, 9000).unwrap(), None);
    }

    #[test]
    fn a_renamed_album_is_found_again_while_queued() {
        let mut db = library();
        let mut q = Queue::default();
        q.play(db.album_blocks(&[album(&db, "Two")]).unwrap(), 0);
        db.save_queue(&q, 0).unwrap();
        let block = &q.blocks()[0];
        let BlockKind::Album(two) = block.kind else {
            unreachable!()
        };
        // Its folder renamed: the scan forgets the old files and adds them anew (new ids),
        // and the album is grouped again under a new id.
        db.conn
            .execute_batch(&format!(
                "DELETE FROM library.track WHERE album_id = {two};
                 DELETE FROM library.album WHERE id = {two};
                 INSERT INTO library.album (id, title, artist, track_count, duration_ms)
                 VALUES (-8, 'Two', 'Band', 2, 0);
                 INSERT INTO library.track (folder, rel_path, size, mtime_ms, album_id, number)
                 VALUES ('f', 'renamed/1.flac', 1, 1, -8, 1),
                        ('f', 'renamed/2.flac', 1, 1, -8, 2);"
            ))
            .unwrap();
        let now = db.album_now(block.id, two, &block.tracks).unwrap().unwrap();
        assert_eq!(now.kind, BlockKind::Album(-8));
        // A block never saved: gone.
        assert_eq!(db.album_now(999, two, &block.tracks).unwrap(), None);
        // Loaded blocks are known too.
        let (loaded, _) = db.load_queue().unwrap();
        let b = &loaded.blocks()[0];
        assert!(db.saved_rows.contains_key(&b.id));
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
        // The two albums' anchors and the current track.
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
    fn a_large_queue_saves_and_loads_in_time() {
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
