// SPDX-License-Identifier: MIT
//! Tag edits (MET-1, MET-2, MET-5) and the details view's tags (DET-2).
//!
//! An edit is stored in `userdata.db` against the track's `track_ref`, with the file's value
//! when it was made. `library.tag` holds the values in effect: each regroup lays the edits
//! over what the scan read, keeping the file's own values in `library.file_tag` so a revert
//! can put them back. So everything that reads tags (grouping, lists, search, ReplayGain)
//! sees the edits, and a scan of a changed file gets them again.

use std::collections::HashMap;
use std::fmt::Write as _;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::db::{Db, DbError};

/// Fields the details view always lists, so a missing one can be filled in, in this order;
/// others follow alphabetically.
const COMMON: &[&str] = &[
    "TITLE",
    "ARTIST",
    "ALBUM",
    "ALBUMARTIST",
    "TRACKNUMBER",
    "DISCNUMBER",
    "DATE",
    "GENRE",
];

/// Fields an album's details always list.
const ALBUM_COMMON: &[&str] = &["ALBUM", "ALBUMARTIST", "DATE", "GENRE"];

/// Which group of the details view a field belongs to (DET-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagGroup {
    Tags,
    MusicBrainz,
    ReplayGain,
}

impl TagGroup {
    fn of(field: &str) -> Self {
        if field.starts_with("MUSICBRAINZ_") {
            Self::MusicBrainz
        } else if crate::replaygain::is_gain_field(field) {
            Self::ReplayGain
        } else {
            Self::Tags
        }
    }
}

/// An album as playlists and the queue store it (PLS-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumIdentity {
    pub title: String,
    pub artist: String,
    pub mb_release_id: Option<String>,
}

/// How long a written edit can be reverted: 30 days (MET-5).
pub const WRITTEN_KEPT_SECS: i64 = 30 * 24 * 60 * 60;

/// A field set on tracks: as stored (trimmed, upper case), and the tracks to write it to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub field: String,
    pub values: Vec<String>,
    pub tracks: Vec<i64>,
}

/// A written edit, for a revert: what its file had before, and the edit's own values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenEdit {
    pub track: i64,
    pub original: Edited,
    pub value: Vec<String>,
}

/// Where a track's value of a field comes from (DET-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagSource {
    /// The file's tags.
    File,
    /// Worked out from the file's path, as the file has no tags saying what it is (LIB-16).
    Path,
    /// A library edit; `file` is the file's own value (empty: it has none). Once the edit
    /// is `written` to the file, `file` is what the file had before: what a revert puts back.
    Library { file: Vec<String>, written: bool },
}

/// One field of a track, as the details view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackTag {
    /// The Vorbis comment name, upper case: `ALBUMARTIST`.
    pub field: String,
    pub group: TagGroup,
    /// In tag order; empty if the track has none (a common field, or one an edit removed).
    pub values: Vec<String>,
    pub source: TagSource,
}

/// One field across an album's tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumTag {
    pub field: String,
    pub group: TagGroup,
    /// The values every track has (empty: none has the field); `None` if tracks differ.
    pub values: Option<Vec<String>>,
    /// How many different values the tracks have, a missing field counting as one.
    pub distinct: u32,
    /// How many of the tracks have a library edit of it.
    pub edited: u32,
}

/// `values` trimmed, blanks dropped: what an edit stores.
fn clean(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `values` as a JSON array of strings.
fn json(values: &[String]) -> String {
    let mut out = String::from("[");
    for (i, v) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        for c in v.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if u32::from(c) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", u32::from(c));
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push(']');
    out
}

/// A field's sort key on an album's details: the album's common fields first.
fn album_order(field: &str) -> (usize, (usize, &str)) {
    (
        ALBUM_COMMON
            .iter()
            .position(|c| *c == field)
            .unwrap_or(ALBUM_COMMON.len()),
        order(field),
    )
}

/// A field's sort key: the common fields first, in their order, then by name.
fn order(field: &str) -> (usize, &str) {
    (
        COMMON
            .iter()
            .position(|f| *f == field)
            .unwrap_or(COMMON.len()),
        field,
    )
}

/// Lays the edits over the scanned tags: each edited field's rows replaced by the edit's
/// values (the file's own kept in `file_tag`), and fields no longer edited given back their
/// file's values. Idempotent; run by every regroup, so a scan, a restore or an import of
/// edits all end up consistent.
pub(crate) fn sync(tx: &Transaction) -> Result<(), DbError> {
    // No longer edited (reverted, or replaced by an import): the file's values back.
    let stale: Vec<(i64, String, Option<String>, bool)> = tx
        .prepare(
            "SELECT f.track_id, f.field, f.value, f.inferred
             FROM library.file_tag f JOIN library.track t ON t.id = f.track_id
             WHERE NOT EXISTS (
               SELECT 1 FROM main.edit e JOIN main.track_ref r ON r.id = e.track_ref_id
               WHERE r.folder = t.folder AND r.rel_path = t.rel_path AND e.field = f.field)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    for (track, field, value, inferred) in stale {
        put(tx, track, &field, value.as_deref(), inferred)?;
        tx.execute(
            "DELETE FROM library.file_tag WHERE track_id = ?1 AND field = ?2",
            params![track, field],
        )?;
    }
    // Edited: keep the file's values (once), then the edit's in their place.
    let edits: Vec<(i64, String, Option<String>)> = tx
        .prepare(
            "SELECT t.id, e.field, e.value
             FROM main.edit e JOIN main.track_ref r ON r.id = e.track_ref_id
             JOIN library.track t ON t.folder = r.folder AND t.rel_path = r.rel_path",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (track, field, value) in edits {
        tx.execute(
            "INSERT OR IGNORE INTO library.file_tag (track_id, field, value, inferred)
             SELECT ?1, ?2,
                    CASE WHEN count(*) = 0 THEN NULL ELSE json_group_array(value) END,
                    coalesce(max(inferred), 0)
             FROM (SELECT value, inferred FROM library.tag
                   WHERE track_id = ?1 AND field = ?2 ORDER BY ord)",
            params![track, field],
        )?;
        put(tx, track, &field, value.as_deref(), false)?;
    }
    Ok(())
}

/// Sets track `track`'s `field` in `library.tag` to the JSON array `value` (none if `None`).
fn put(
    tx: &Transaction,
    track: i64,
    field: &str,
    value: Option<&str>,
    inferred: bool,
) -> Result<(), DbError> {
    tx.execute(
        "DELETE FROM library.tag WHERE track_id = ?1 AND field = ?2",
        params![track, field],
    )?;
    if let Some(value) = value {
        tx.execute(
            "INSERT INTO library.tag (track_id, field, ord, value, inferred)
             SELECT ?1, ?2, key, value, ?4 FROM json_each(?3)",
            params![track, field, value, inferred],
        )?;
    }
    Ok(())
}

impl Db {
    /// Sets `field` to `values` on each of `tracks` (MET-1), as a library edit (MET-2);
    /// no values removes the field. A track that shows exactly these values without an edit
    /// (the file's, or the path's) has its edit dropped instead, unless it was written to
    /// the file: its original is what a revert puts back. `now`: Unix seconds. Takes effect
    /// at the next regroup.
    ///
    /// Returns the tracks whose file doesn't hold the new values: those to write (MET-3),
    /// with the field as stored.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn edit(
        &mut self,
        tracks: &[i64],
        field: &str,
        values: &[String],
        now: i64,
    ) -> Result<Edited, DbError> {
        let field = field.trim().to_uppercase();
        let values = clean(values);
        let mut edited = Edited {
            field: field.clone(),
            values: values.clone(),
            tracks: Vec::new(),
        };
        if field.is_empty() {
            return Ok(edited);
        }
        let tx = self.conn.transaction()?;
        edit_in(&tx, &mut edited, tracks, now)?;
        tx.commit()?;
        Ok(edited)
    }

    /// Makes every edit of `edits` (tracks, field, values) as [`Db::edit`] does, together:
    /// all or none (a library-health merge, HLT-2). Returns each edit's tracks to write.
    ///
    /// # Errors
    /// If SQLite fails: nothing is changed.
    pub fn edit_all(
        &mut self,
        edits: &[(Vec<i64>, String, Vec<String>)],
        now: i64,
    ) -> Result<Vec<Edited>, DbError> {
        let tx = self.conn.transaction()?;
        let mut out = Vec::new();
        for (tracks, field, values) in edits {
            let mut edited = Edited {
                field: field.trim().to_uppercase(),
                values: clean(values),
                tracks: Vec::new(),
            };
            if !edited.field.is_empty() {
                edit_in(&tx, &mut edited, tracks, now)?;
            }
            out.push(edited);
        }
        tx.commit()?;
        Ok(out)
    }

    /// Records that `edited`'s values are now in `track`'s file (MET-3), written at `now`.
    /// The file, read again, is stored first as a scan stores it.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn written(&mut self, track: i64, edited: &Edited, now: i64) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        if let Some(track_ref) = crate::queue_store::track_ref(&tx, track)? {
            tx.execute(
                "UPDATE edit SET written = ?3 WHERE track_ref_id = ?1 AND field = ?2",
                params![track_ref, edited.field, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The written edits of `field` (every field if `None`) on each of `tracks`: each with
    /// what its file had before, which a revert writes back (MET-5), and the edit's values,
    /// which the file should hold for that.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn written_edits(
        &self,
        tracks: &[i64],
        field: Option<&str>,
    ) -> Result<Vec<WrittenEdit>, DbError> {
        let mut out = Vec::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.field, e.original, e.value
             FROM edit e JOIN track_ref r ON r.id = e.track_ref_id
             JOIN library.track t ON t.folder = r.folder AND t.rel_path = r.rel_path
             WHERE t.id = ?1 AND e.written != 0 AND (?2 IS NULL OR e.field = ?2)
             ORDER BY e.field",
        )?;
        for &track in tracks {
            let rows: Vec<(String, Option<String>, Option<String>)> = stmt
                .query_map(params![track, field], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<Result<_, _>>()?;
            for (field, original, value) in rows {
                out.push(WrittenEdit {
                    track,
                    value: self.json_values(value)?,
                    original: Edited {
                        values: self.json_values(original)?,
                        field,
                        tracks: vec![track],
                    },
                });
            }
        }
        Ok(out)
    }

    /// The strings of a JSON array; none for `None`.
    fn json_values(&self, json: Option<String>) -> Result<Vec<String>, DbError> {
        let Some(json) = json else {
            return Ok(Vec::new());
        };
        Ok(self
            .conn
            .prepare_cached("SELECT value FROM json_each(?1) ORDER BY key")?
            .query_map([json], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Whether any of track `track`'s values came from its path (LIB-16), edited or not.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn from_path(&self, track: i64) -> Result<bool, DbError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM library.tag WHERE track_id = ?1 AND inferred)
                 OR EXISTS (SELECT 1 FROM library.file_tag WHERE track_id = ?1 AND inferred)",
            [track],
            |r| r.get(0),
        )?)
    }

    /// Drops `track`'s written edit of `original.field` once `original`'s values are back in
    /// the file (MET-5), and the file, read again, stored as a scan stores it. Takes effect
    /// at the next regroup.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn unwritten(&mut self, track: i64, original: &Edited) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        if let Some(track_ref) = crate::queue_store::track_ref(&tx, track)? {
            tx.execute(
                "DELETE FROM edit WHERE track_ref_id = ?1 AND field = ?2",
                params![track_ref, original.field],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Ends the revert window of the edits written before `before` (Unix seconds): one the
    /// file holds is dropped, and the file's values are the truth again; one edited since
    /// without being written stays, as a library edit. Takes effect at the next regroup.
    /// Returns how many it changed.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn expire_written(&mut self, before: i64) -> Result<usize, DbError> {
        let tx = self.conn.transaction()?;
        let kept = tx.execute(
            "UPDATE edit SET written = 0,
               original = (SELECT f.value FROM track_ref r
                 JOIN library.track t ON t.folder = r.folder AND t.rel_path = r.rel_path
                 JOIN library.file_tag f ON f.track_id = t.id AND f.field = edit.field
                 WHERE r.id = edit.track_ref_id)
             WHERE written != 0 AND written < ?1 AND EXISTS (
               SELECT 1 FROM track_ref r
               JOIN library.track t ON t.folder = r.folder AND t.rel_path = r.rel_path
               JOIN library.file_tag f ON f.track_id = t.id AND f.field = edit.field
               WHERE r.id = edit.track_ref_id
                 AND json(coalesce(f.value, 'null')) != json(coalesce(edit.value, 'null')))",
            [before],
        )?;
        let dropped = tx.execute(
            "DELETE FROM edit WHERE written != 0 AND written < ?1",
            [before],
        )?;
        tx.commit()?;
        Ok(kept + dropped)
    }

    /// Drops the library edits of `field` (every field if `None`) on each of `tracks`, so
    /// the files' values show again (MET-5). Written edits stay: their files need the old
    /// values back first ([`Db::written_edits`], [`Db::unwritten`]). Takes effect at the next
    /// regroup.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn revert(&mut self, tracks: &[i64], field: Option<&str>) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        for &track in tracks {
            tx.execute(
                "DELETE FROM edit WHERE written = 0 AND (?2 IS NULL OR field = ?2)
                 AND track_ref_id IN (
                   SELECT r.id FROM track_ref r JOIN library.track t
                     ON t.folder = r.folder AND t.rel_path = r.rel_path
                   WHERE t.id = ?1)",
                params![track, field],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every field of track `id` with where its value comes from (DET-2): the common fields
    /// first, even if missing, then the rest by name. `None` if the track is gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_tags(&self, id: i64) -> Result<Option<Vec<TrackTag>>, DbError> {
        let exists: Option<i64> = self
            .conn
            .query_row("SELECT id FROM library.track WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        if exists.is_none() {
            return Ok(None);
        }
        let mut fields: HashMap<String, (Vec<String>, bool)> = HashMap::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT field, value, inferred FROM library.tag WHERE track_id = ?1
             ORDER BY field, ord",
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?;
        for row in rows {
            let (field, value, inferred) = row?;
            let entry = fields.entry(field).or_default();
            entry.0.push(value);
            entry.1 |= inferred;
        }
        let edited = edited_fields(&self.conn, id)?;
        for field in COMMON
            .iter()
            .map(|f| (*f).to_owned())
            .chain(edited.keys().cloned())
        {
            fields.entry(field).or_default();
        }
        let mut tags: Vec<TrackTag> = fields
            .into_iter()
            .map(|(field, (values, inferred))| {
                let source = match edited.get(&field) {
                    Some((file, written)) => TagSource::Library {
                        file: file.clone(),
                        written: *written,
                    },
                    None if inferred => TagSource::Path,
                    None => TagSource::File,
                };
                TrackTag {
                    group: TagGroup::of(&field),
                    field,
                    values,
                    source,
                }
            })
            .collect();
        tags.sort_by(|a, b| order(&a.field).cmp(&order(&b.field)));
        Ok(Some(tags))
    }

    /// Every field across album `id`'s tracks (MET-1): the album's common fields first, then
    /// the rest by name. `None` if the album is gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_tags(&self, id: i64) -> Result<Option<Vec<AlbumTag>>, DbError> {
        let tracks: Vec<i64> = self
            .conn
            .prepare_cached("SELECT id FROM library.track WHERE album_id = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if tracks.is_empty() {
            return Ok(None);
        }
        // Each field: every track's values, and how many tracks have it edited.
        let mut fields: HashMap<String, (HashMap<i64, Vec<String>>, u32)> = HashMap::new();
        for field in ALBUM_COMMON {
            fields.entry((*field).to_owned()).or_default();
        }
        for &track in &tracks {
            for tag in self.track_tags(track)?.unwrap_or_default() {
                let entry = fields.entry(tag.field).or_default();
                if matches!(tag.source, TagSource::Library { .. }) {
                    entry.1 += 1;
                }
                if !tag.values.is_empty() {
                    entry.0.insert(track, tag.values);
                }
            }
        }
        let mut tags: Vec<AlbumTag> = fields
            .into_iter()
            .map(|(field, (values, edited))| {
                let mut distinct: Vec<&Vec<String>> = Vec::new();
                let none = Vec::new();
                for track in &tracks {
                    let v = values.get(track).unwrap_or(&none);
                    if !distinct.contains(&v) {
                        distinct.push(v);
                    }
                }
                AlbumTag {
                    group: TagGroup::of(&field),
                    values: match distinct.as_slice() {
                        [one] => Some((*one).clone()),
                        _ => None,
                    },
                    distinct: u32::try_from(distinct.len()).unwrap_or(u32::MAX),
                    edited,
                    field,
                }
            })
            .collect();
        tags.sort_by(|a, b| album_order(&a.field).cmp(&album_order(&b.field)));
        Ok(Some(tags))
    }

    /// Album `id`'s identity as playlists and the queue store it: title, album artist and
    /// release ID. `None` if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_identity(&self, id: i64) -> Result<Option<AlbumIdentity>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT title, artist, mb_release_id FROM library.album WHERE id = ?1",
                [id],
                |r| {
                    Ok(AlbumIdentity {
                        title: r.get(0)?,
                        artist: r.get(1)?,
                        mb_release_id: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// After an album-wide edit changed album `id`'s identity from `before`, the playlist
    /// entries and queued blocks that stored `before`, anchored on one of its tracks, store
    /// the new one, so they keep finding it (PLS-2) rather than leaning on the anchor alone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn follow_album(&mut self, id: i64, before: &AlbumIdentity) -> Result<(), DbError> {
        let Some(now) = self.album_identity(id)? else {
            return Ok(());
        };
        if now == *before {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        for table in ["playlist_entry", "queue_block"] {
            tx.execute(
                &format!(
                    "UPDATE {table} SET title = ?1, artist = ?2, mb_release_id = ?3
                     WHERE kind = 'album'
                       AND title = ?4 AND artist = ?5 AND mb_release_id IS ?6
                       AND track_ref_id IN (
                         SELECT r.id FROM track_ref r JOIN library.track t
                           ON t.folder = r.folder AND t.rel_path = r.rel_path
                         WHERE t.album_id = ?7)"
                ),
                params![
                    now.title,
                    now.artist,
                    now.mb_release_id,
                    before.title,
                    before.artist,
                    before.mb_release_id,
                    id
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Keeps `image` for a cover edit (MET-6) and returns its name, the hex of its hash,
    /// which the `COVER` field holds.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn keep_cover_image(&self, image: &[u8], mime: Option<&str>) -> Result<String, DbError> {
        let hash = crate::art::hex(&crate::art::image_hash(image));
        self.conn.execute(
            "INSERT OR IGNORE INTO library.cover_image (hash, image, mime) VALUES (?1, ?2, ?3)",
            params![hash, image, mime],
        )?;
        Ok(hash)
    }

    /// Before track `track`'s cover edit is first written: what a revert puts back is the
    /// file's own front cover, `front` (none: it has none), kept here. The `COVER` field's
    /// value can differ: a cover the thumbnailer can't decode isn't in it, and a picture that
    /// isn't the front one can be.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn front_cover_before(
        &mut self,
        track: i64,
        front: Option<(&[u8], Option<&str>)>,
    ) -> Result<(), DbError> {
        let original = match front {
            Some((image, mime)) => Some(json(&[self.keep_cover_image(image, mime)?])),
            None => None,
        };
        let tx = self.conn.transaction()?;
        if let Some(track_ref) = crate::queue_store::track_ref(&tx, track)? {
            tx.execute(
                "UPDATE edit SET original = ?2
                 WHERE track_ref_id = ?1 AND field = '~COVER' AND written = 0",
                params![track_ref, original],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The kept cover image named `hash`, with its MIME type if known, if any.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn cover_image(&self, hash: &str) -> Result<Option<crate::write::OwnedCover>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT image, mime FROM library.cover_image WHERE hash = ?1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The images cover edits show.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn edited_covers(&self) -> Result<Vec<Vec<u8>>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT c.image FROM library.cover_image c
             JOIN edit e ON e.field = '~COVER' JOIN json_each(e.value) v ON v.value = c.hash",
        )?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Deletes the kept cover images no edit names, as its cover or what a revert puts back,
    /// and the unwritten cover edits whose image is gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn prune_cover_images(&self) -> Result<usize, DbError> {
        // An unwritten cover edit whose image is gone (a restore: images aren't backed up)
        // can't show anything: the file's cover shows again.
        self.conn.execute(
            "DELETE FROM edit WHERE field = '~COVER' AND written = 0 AND value IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM library.cover_image c, json_each(edit.value) v
                               WHERE c.hash = v.value)",
            [],
        )?;
        Ok(self.conn.execute(
            "DELETE FROM library.cover_image WHERE hash NOT IN (
               SELECT v.value FROM edit e, json_each(coalesce(e.value, '[]')) v
               WHERE e.field = '~COVER'
               UNION SELECT v.value FROM edit e, json_each(coalesce(e.original, '[]')) v
               WHERE e.field = '~COVER')",
            [],
        )?)
    }

    /// The tracks of album `id`, for an album-wide edit.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_track_ids(&self, id: i64) -> Result<Vec<i64>, DbError> {
        Ok(self
            .conn
            .prepare_cached("SELECT id FROM library.track WHERE album_id = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }
}

/// What track `track`'s `field` shows without an edit: the file's values, or the path's.
fn unedited(tx: &Transaction, track: i64, field: &str) -> Result<Vec<String>, DbError> {
    let saved: Option<Option<String>> = tx
        .query_row(
            "SELECT value FROM library.file_tag WHERE track_id = ?1 AND field = ?2",
            params![track, field],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match saved {
        Some(None) => Vec::new(),
        Some(Some(json)) => tx
            .prepare_cached("SELECT value FROM json_each(?1) ORDER BY key")?
            .query_map([json], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
        None => tx
            .prepare_cached(
                "SELECT value FROM library.tag WHERE track_id = ?1 AND field = ?2 ORDER BY ord",
            )?
            .query_map(params![track, field], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
    })
}

/// The file's own values of track `track`'s `field` (`None`: it has none, or they came
/// from the path): kept in `file_tag` once edited, else what `library.tag` holds.
fn file_values(tx: &Transaction, track: i64, field: &str) -> Result<Option<Vec<String>>, DbError> {
    let saved: Option<(Option<String>, bool)> = tx
        .query_row(
            "SELECT value, inferred FROM library.file_tag WHERE track_id = ?1 AND field = ?2",
            params![track, field],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let values: Vec<String> = match saved {
        Some((_, true) | (None, _)) => return Ok(None),
        Some((Some(json), false)) => tx
            .prepare_cached("SELECT value FROM json_each(?1) ORDER BY key")?
            .query_map([json], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
        None => tx
            .prepare_cached(
                "SELECT value FROM library.tag
                 WHERE track_id = ?1 AND field = ?2 AND NOT inferred ORDER BY ord",
            )?
            .query_map(params![track, field], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
    };
    Ok((!values.is_empty()).then_some(values))
}

/// [`Db::edit`]'s work on `tracks` inside `tx`, the tracks to write added to `edited`.
fn edit_in(
    tx: &rusqlite::Transaction,
    edited: &mut Edited,
    tracks: &[i64],
    now: i64,
) -> Result<(), DbError> {
    let field = edited.field.clone();
    let values = edited.values.clone();
    let value = (!values.is_empty()).then(|| json(&values));
    for &track in tracks {
        let Some(track_ref) = crate::queue_store::track_ref(tx, track)? else {
            continue;
        };
        if unedited(tx, track, &field)? == values {
            tx.execute(
                "DELETE FROM edit WHERE track_ref_id = ?1 AND field = ?2 AND written = 0",
                params![track_ref, field],
            )?;
            tx.execute(
                "UPDATE edit SET value = ?3, edited_at = ?4
                     WHERE track_ref_id = ?1 AND field = ?2",
                params![track_ref, field, value, now],
            )?;
            continue;
        }
        tx.execute(
            "INSERT INTO edit (track_ref_id, field, value, original, edited_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (track_ref_id, field) DO UPDATE SET
                   value = excluded.value, edited_at = excluded.edited_at,
                   -- Kept while the file holds what groovist wrote: a revert puts it back.
                   original = CASE WHEN edit.written = 0
                                   THEN excluded.original ELSE edit.original END",
            params![
                track_ref,
                field,
                value,
                file_values(tx, track, &field)?.map(|f| json(&f)),
                now
            ],
        )?;
        edited.tracks.push(track);
    }
    Ok(())
}

/// Track `track`'s edited fields, each with the file's own values (empty: none), or once
/// written, the values it had before; and whether the file holds the edit's values.
fn edited_fields(
    conn: &rusqlite::Connection,
    track: i64,
) -> Result<HashMap<String, (Vec<String>, bool)>, DbError> {
    let mut out: HashMap<String, (Vec<String>, bool)> = HashMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT e.field, j.value,
           e.written != 0 AND json(coalesce(f.value, 'null')) = json(coalesce(e.value, 'null'))
         FROM main.edit e JOIN main.track_ref r ON r.id = e.track_ref_id
         JOIN library.track t ON t.folder = r.folder AND t.rel_path = r.rel_path
         LEFT JOIN library.file_tag f ON f.track_id = t.id AND f.field = e.field
         LEFT JOIN json_each(CASE WHEN e.written != 0 THEN e.original
                                  WHEN f.inferred THEN NULL ELSE f.value END) j
         WHERE t.id = ?1
         ORDER BY e.field, j.key",
    )?;
    let rows = stmt.query_map([track], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, bool>(2)?,
        ))
    })?;
    for row in rows {
        let (field, value, written) = row?;
        let entry = out.entry(field).or_default();
        entry.0.extend(value);
        entry.1 = written;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    fn track(tags: &[(&str, &str)]) -> Track {
        Track {
            codec: "flac".into(),
            duration_ms: 60_000,
            sample_rate: Some(44_100),
            bit_depth: Some(16),
            channels: Some(2),
            bitrate: Some(900_000),
            tags: tags
                .iter()
                .map(|(f, v)| ((*f).to_owned(), (*v).to_owned()))
                .collect(),
            content_hash: tags
                .iter()
                .flat_map(|(_, v)| v.bytes())
                .collect::<Vec<u8>>(),
            picture: None,
            cover: None,
        }
    }

    fn store(db: &mut Db, path: &str, tags: &[(&str, &str)]) -> i64 {
        db.picked("f");
        let e = Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.store_track("f", &e, &track(tags)).unwrap();
        db.conn
            .query_row(
                "SELECT id FROM library.track WHERE rel_path = ?1",
                [path],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn album() -> [(&'static str, &'static str); 3] {
        [
            ("ALBUM", "Blue"),
            ("ALBUMARTIST", "Band"),
            ("ARTIST", "Band"),
        ]
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    fn tag(db: &Db, track: i64, field: &str) -> TrackTag {
        db.track_tags(track)
            .unwrap()
            .unwrap()
            .into_iter()
            .find(|t| t.field == field)
            .unwrap()
    }

    fn album_titles(db: &Db) -> Vec<String> {
        db.conn
            .prepare("SELECT title FROM library.album ORDER BY title")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn an_edit_overrides_the_file_everywhere_and_a_revert_gives_it_back() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(
            &mut db,
            "Blue/01.flac",
            &[album()[0], album()[1], ("TITLE", "One")],
        );
        let b = store(
            &mut db,
            "Blue/02.flac",
            &[album()[0], album()[1], ("TITLE", "Two")],
        );
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Blue"]);

        db.edit(&[a, b], "album", &strings(&[" Blue (Remaster) "]), 5)
            .unwrap();
        db.regroup().unwrap();
        // The album regroups under the edited title; the file's value is kept.
        assert_eq!(album_titles(&db), ["Blue (Remaster)"]);
        let t = tag(&db, a, "ALBUM");
        assert_eq!(t.values, ["Blue (Remaster)"]);
        assert_eq!(
            t.source,
            TagSource::Library {
                file: strings(&["Blue"]),
                written: false
            }
        );
        assert_eq!(tag(&db, a, "TITLE").source, TagSource::File);

        // A rescan of a changed file still gets the edit.
        store(
            &mut db,
            "Blue/01.flac",
            &[album()[0], album()[1], ("TITLE", "Uno")],
        );
        db.regroup().unwrap();
        assert_eq!(tag(&db, a, "ALBUM").values, ["Blue (Remaster)"]);
        assert_eq!(tag(&db, a, "TITLE").values, ["Uno"]);

        db.revert(&[a], Some("ALBUM")).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Blue", "Blue (Remaster)"]);
        assert_eq!(tag(&db, a, "ALBUM").source, TagSource::File);
        db.revert(&[b], None).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Blue"]);
        let left: i64 = db
            .conn
            .query_row("SELECT count(*) FROM library.file_tag", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_album_keeps_its_id_when_its_first_track_is_edited_away() {
        let mut db = Db::open_in_memory().unwrap();
        let first = store(
            &mut db,
            "Blue/01.flac",
            &[album()[0], album()[1], ("TITLE", "1")],
        );
        store(
            &mut db,
            "Blue/02.flac",
            &[album()[0], album()[1], ("TITLE", "2")],
        );
        store(
            &mut db,
            "Blue/03.flac",
            &[album()[0], album()[1], ("TITLE", "3")],
        );
        db.regroup().unwrap();
        let id_of = |db: &Db, title: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT id FROM library.album WHERE title = ?1",
                    [title],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let blue = id_of(&db, "Blue");
        db.edit(&[first], "ALBUM", &strings(&["Bonus"]), 1).unwrap();
        db.regroup().unwrap();
        assert_eq!(id_of(&db, "Blue"), blue);
        assert_ne!(id_of(&db, "Bonus"), blue);
    }

    #[test]
    fn edits_add_remove_and_keep_multiple_values() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(&mut db, "Blue/01.flac", &album());
        db.edit(&[a], "DATE", &strings(&["1973"]), 1).unwrap();
        db.edit(&[a], "ARTIST", &strings(&["Band", "Guest", " "]), 1)
            .unwrap();
        db.edit(&[a], "ALBUMARTIST", &[], 1).unwrap();
        db.regroup().unwrap();
        let date = tag(&db, a, "DATE");
        assert_eq!(date.values, ["1973"]);
        assert_eq!(
            date.source,
            TagSource::Library {
                file: vec![],
                written: false
            }
        );
        assert_eq!(tag(&db, a, "ARTIST").values, ["Band", "Guest"]);
        // Removed: still listed, empty, so it can be reverted.
        let gone = tag(&db, a, "ALBUMARTIST");
        assert_eq!(gone.values, Vec::<String>::new());
        assert_eq!(
            gone.source,
            TagSource::Library {
                file: strings(&["Band"]),
                written: false
            }
        );
        let year: Option<String> = db
            .conn
            .query_row("SELECT sort_date FROM library.album", [], |r| r.get(0))
            .unwrap();
        assert_eq!(year.as_deref(), Some("1973"));

        // Editing back to the file's value drops the edit.
        db.edit(&[a], "ARTIST", &strings(&["Band"]), 2).unwrap();
        db.regroup().unwrap();
        assert_eq!(tag(&db, a, "ARTIST").source, TagSource::File);
        let edits: i64 = db
            .conn
            .query_row("SELECT count(*) FROM edit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(edits, 2);
        // A blank field name changes nothing; a gone track is skipped.
        db.edit(&[a], " ", &strings(&["x"]), 3).unwrap();
        db.edit(&[-1], "DATE", &strings(&["x"]), 3).unwrap();
        assert_eq!(db.track_tags(-1).unwrap(), None);
    }

    #[test]
    fn an_edit_over_a_value_from_the_path_keeps_the_file_empty() {
        let mut db = Db::open_in_memory().unwrap();
        // No naming tags: the path says the album and artist (LIB-16).
        let a = store(&mut db, "Band - Blue/01 Song.flac", &[]);
        db.regroup().unwrap();
        assert_eq!(tag(&db, a, "ALBUM").source, TagSource::Path);
        db.edit(&[a], "ALBUM", &strings(&["Blue!"]), 1).unwrap();
        db.regroup().unwrap();
        assert_eq!(
            tag(&db, a, "ALBUM").source,
            TagSource::Library {
                file: vec![],
                written: false
            }
        );
        db.revert(&[a], None).unwrap();
        db.regroup().unwrap();
        let t = tag(&db, a, "ALBUM");
        assert_eq!(
            (t.values.as_slice(), &t.source),
            (&strings(&["Blue"])[..], &TagSource::Path)
        );
        // Saved as it shows: no edit. Cleared: an edit, though the file has none either.
        db.edit(&[a], "ALBUM", &strings(&["Blue"]), 1).unwrap();
        db.regroup().unwrap();
        assert_eq!(tag(&db, a, "ALBUM").source, TagSource::Path);
        db.edit(&[a], "ALBUM", &[], 1).unwrap();
        db.regroup().unwrap();
        let t = tag(&db, a, "ALBUM");
        assert_eq!(t.values, Vec::<String>::new());
        assert_eq!(
            t.source,
            TagSource::Library {
                file: vec![],
                written: false
            }
        );
    }

    #[test]
    fn edits_replaced_by_an_import_are_undone_at_the_next_regroup() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(&mut db, "Blue/01.flac", &album());
        db.edit(&[a], "GENRE", &strings(&["Jazz"]), 1).unwrap();
        db.regroup().unwrap();
        db.conn.execute("DELETE FROM edit", []).unwrap();
        db.regroup().unwrap();
        let t = tag(&db, a, "GENRE");
        assert_eq!(t.values, Vec::<String>::new());
        assert_eq!(t.source, TagSource::File);
    }

    #[test]
    fn track_tags_list_common_fields_first_and_group_the_rest() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(
            &mut db,
            "Blue/01.flac",
            &[
                album()[0],
                ("TITLE", "One"),
                ("MUSICBRAINZ_ALBUMID", "x"),
                ("REPLAYGAIN_TRACK_GAIN", "-6 dB"),
                ("COMPOSER", "Z"),
                ("BPM", "120"),
            ],
        );
        let tags = db.track_tags(a).unwrap().unwrap();
        let fields: Vec<&str> = tags.iter().map(|t| t.field.as_str()).collect();
        assert_eq!(
            fields,
            [
                "TITLE",
                "ARTIST",
                "ALBUM",
                "ALBUMARTIST",
                "TRACKNUMBER",
                "DISCNUMBER",
                "DATE",
                "GENRE",
                "BPM",
                "COMPOSER",
                "MUSICBRAINZ_ALBUMID",
                "REPLAYGAIN_TRACK_GAIN"
            ]
        );
        let group = |f: &str| tags.iter().find(|t| t.field == f).unwrap().group;
        assert_eq!(group("BPM"), TagGroup::Tags);
        assert_eq!(group("MUSICBRAINZ_ALBUMID"), TagGroup::MusicBrainz);
        assert_eq!(group("REPLAYGAIN_TRACK_GAIN"), TagGroup::ReplayGain);
    }

    #[test]
    fn album_tags_show_shared_values_and_how_many_differ() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(
            &mut db,
            "Blue/01.flac",
            &[album()[0], album()[1], ("TITLE", "One")],
        );
        let b = store(
            &mut db,
            "Blue/02.flac",
            &[album()[0], album()[1], ("TITLE", "Two")],
        );
        db.edit(&[b], "GENRE", &strings(&["Jazz"]), 1).unwrap();
        db.regroup().unwrap();
        let id: i64 = db
            .conn
            .query_row("SELECT id FROM library.album", [], |r| r.get(0))
            .unwrap();
        let tags = db.album_tags(id).unwrap().unwrap();
        let get = |f: &str| tags.iter().find(|t| t.field == f).unwrap().clone();
        assert_eq!(tags[0].field, "ALBUM");
        assert_eq!(get("ALBUM").values, Some(strings(&["Blue"])));
        assert_eq!(get("TITLE").values, None);
        assert_eq!(get("TITLE").distinct, 2);
        // One track has a genre, one hasn't: two values, one edited.
        let genre = get("GENRE");
        assert_eq!((genre.values, genre.distinct, genre.edited), (None, 2, 1));
        assert_eq!(get("DATE").values, Some(vec![]));
        let mut ids = db.album_track_ids(id).unwrap();
        ids.sort_unstable();
        assert_eq!(ids, [a, b]);
        assert_eq!(db.album_tags(id + 100).unwrap(), None);
    }

    #[test]
    fn stored_albums_follow_an_album_wide_edit() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(&mut db, "Blue/01.flac", &album());
        store(
            &mut db,
            "Other/01.flac",
            &[("ALBUM", "Blue"), ("ALBUMARTIST", "Else")],
        );
        db.regroup().unwrap();
        let id: i64 = db
            .conn
            .query_row(
                "SELECT album_id FROM library.track WHERE id = ?1",
                [a],
                |r| r.get(0),
            )
            .unwrap();
        let anchor = crate::queue_store::track_ref(&db.conn, a).unwrap().unwrap();
        db.conn
            .execute_batch(&format!(
                "INSERT INTO playlist (id, name, created_at) VALUES (1, 'p', 0);
                 INSERT INTO playlist_entry (playlist_id, position, kind, track_ref_id, title, artist)
                   VALUES (1, 0, 'album', {anchor}, 'Blue', 'Band'),
                          (1, 1, 'album', {anchor}, 'Gone', 'Band');
                 INSERT INTO queue_block (position, kind, track_ref_id, title, artist)
                   VALUES (0, 'album', {anchor}, 'Blue', 'Band');"
            ))
            .unwrap();
        let before = db.album_identity(id).unwrap().unwrap();
        db.edit(
            &db.album_track_ids(id).unwrap(),
            "ALBUM",
            &strings(&["Blue (Live)"]),
            1,
        )
        .unwrap();
        db.regroup().unwrap();
        db.follow_album(id, &before).unwrap();
        let titles = |sql: &str| -> Vec<String> {
            db.conn
                .prepare(sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        // Only the entry that named the edited album moves; another identity stays.
        assert_eq!(
            titles("SELECT title FROM playlist_entry ORDER BY position"),
            ["Blue (Live)", "Gone"]
        );
        assert_eq!(titles("SELECT title FROM queue_block"), ["Blue (Live)"]);
        // Unchanged, or gone: nothing to do.
        db.follow_album(id, &db.album_identity(id).unwrap().unwrap())
            .unwrap();
        db.follow_album(-1, &before).unwrap();
        assert_eq!(db.album_identity(-1).unwrap(), None);
    }

    #[test]
    fn a_written_edit_stays_revertable_until_it_expires() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(&mut db, "a.flac", &album());
        db.regroup().unwrap();
        let edited = db.edit(&[a], "album", &strings(&["Red"]), 100).unwrap();
        assert_eq!(edited.field, "ALBUM");
        assert_eq!(edited.tracks, [a], "to write");
        // The app stores the file as it reads after the write, then records it.
        let mut tags = album();
        tags[0].1 = "Red";
        store(&mut db, "a.flac", &tags);
        db.written(a, &edited, 200).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Red"]);
        let t = tag(&db, a, "ALBUM");
        assert_eq!(
            t.source,
            TagSource::Library {
                file: strings(&["Blue"]),
                written: true
            },
            "shows what a revert puts back"
        );

        // Saving what the file now holds isn't a new write, and keeps the edit (its original).
        let again = db.edit(&[a], "ALBUM", &strings(&["Red"]), 300).unwrap();
        assert_eq!(again.tracks, Vec::<i64>::new());
        // A plain revert leaves a written edit: the file needs its old value first.
        db.revert(&[a], None).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Red"]);
        let back = db.written_edits(&[a], Some("ALBUM")).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].original.values, strings(&["Blue"]));
        assert_eq!(back[0].value, strings(&["Red"]));
        store(&mut db, "a.flac", &album());
        db.unwritten(a, &back[0].original).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Blue"]);
        assert_eq!(tag(&db, a, "ALBUM").source, TagSource::File);

        // Past the window, a written edit goes and the file's value (the written one) stays.
        let edited = db.edit(&[a], "ALBUM", &strings(&["Green"]), 400).unwrap();
        tags[0].1 = "Green";
        store(&mut db, "a.flac", &tags);
        db.written(a, &edited, 500).unwrap();
        db.regroup().unwrap();
        db.expire_written(500).unwrap();
        db.regroup().unwrap();
        assert_eq!(db.written_edits(&[a], None).unwrap().len(), 1, "not yet");
        db.expire_written(501).unwrap();
        db.regroup().unwrap();
        assert_eq!(db.written_edits(&[a], None).unwrap(), []);
        assert_eq!(album_titles(&db), ["Green"]);
        assert_eq!(tag(&db, a, "ALBUM").source, TagSource::File);

        // Edited again without writing (writing off, or it failed): the file still holds
        // what groovist wrote, so the way back to what it had before stays.
        let edited = db.edit(&[a], "ALBUM", &strings(&["Grey"]), 600).unwrap();
        tags[0].1 = "Grey";
        store(&mut db, "a.flac", &tags);
        db.written(a, &edited, 700).unwrap();
        db.regroup().unwrap();
        db.edit(&[a], "ALBUM", &strings(&["Black"]), 800).unwrap();
        db.regroup().unwrap();
        // The file doesn't hold Black: the details mustn't say it does.
        assert_eq!(
            tag(&db, a, "ALBUM").source,
            TagSource::Library {
                file: strings(&["Green"]),
                written: false
            }
        );
        let back = db.written_edits(&[a], None).unwrap();
        assert_eq!(back[0].original.values, strings(&["Green"]));
        // Past the write's window, it stays as a library edit over what the file holds.
        assert_eq!(db.expire_written(701).unwrap(), 1);
        db.regroup().unwrap();
        assert_eq!(album_titles(&db), ["Black"]);
        assert_eq!(
            tag(&db, a, "ALBUM").source,
            TagSource::Library {
                file: strings(&["Grey"]),
                written: false
            }
        );
        assert_eq!(db.written_edits(&[a], None).unwrap(), []);
    }

    #[test]
    fn an_unwritten_edit_keeps_the_files_latest_value_to_revert_to() {
        let mut db = Db::open_in_memory().unwrap();
        let a = store(&mut db, "a.flac", &album());
        db.regroup().unwrap();
        db.edit(&[a], "ALBUM", &strings(&["X"]), 100).unwrap();
        db.regroup().unwrap();
        // Retagged elsewhere: the rescan reads Purple.
        let mut tags = album();
        tags[0].1 = "Purple";
        store(&mut db, "a.flac", &tags);
        db.regroup().unwrap();
        let edited = db.edit(&[a], "ALBUM", &strings(&["Y"]), 200).unwrap();
        tags[0].1 = "Y";
        store(&mut db, "a.flac", &tags);
        db.written(a, &edited, 300).unwrap();
        let back = db.written_edits(&[a], None).unwrap();
        assert_eq!(back[0].original.values, strings(&["Purple"]));
    }

    #[test]
    fn json_escapes_what_it_must() {
        assert_eq!(
            json(&strings(&["a\"b\\c", "\n"])),
            r#"["a\"b\\c","\u000a"]"#
        );
        assert_eq!(json(&[]), "[]");
    }
}
