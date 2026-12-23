// SPDX-License-Identifier: MIT
//! Library health (HLT-1, HLT-2): albums that look wrong, by issue, and what a merge would
//! do for the ones that should be one album.
//!
//! - **No year**: no date to sort by (LIB-9); they sit under `undated`.
//! - **Split by album artist**: albums of one title whose tracks share a folder, filed
//!   under different album artists. Folders are only a hint here: grouping ignores them.
//!   Merged under the main artist (featured guests dropped) most of their tracks have.
//! - **Split discs**: albums of one title and album artist, from different folders, kept
//!   apart because their disc and track numbers collide, with different track titles.
//!   Merged by numbering their discs 1, 2, … in folder order.
//! - **Duplicate editions**: albums of one title and album artist whose tracks mostly share
//!   titles: copies, or the same album released again. Nothing to merge.
//! - **No art**, and **no track numbers** (albums of more than one track with tracks that
//!   have none).
//!
//! The unknown album (no title, no artist) is left out.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::db::{Db, DbError};
use crate::group::main_artist;

/// The issues found, each the albums it affects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    pub no_year: Vec<i64>,
    /// Each set should be one album.
    pub artist_splits: Vec<Vec<i64>>,
    /// Each set should be one album, its discs in this order.
    pub split_discs: Vec<Vec<i64>>,
    pub duplicates: Vec<Vec<i64>>,
    pub no_art: Vec<i64>,
    /// Each album with how many of its tracks have no track number.
    pub no_track_number: Vec<(i64, u32)>,
}

/// What a library-health merge sets on every track of a set of albums (HLT-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    /// One album artist for them all.
    AlbumArtist(String),
    /// Album `albums[i]` becomes disc `i + 1`.
    Discs(Vec<i64>),
}

struct Album {
    id: i64,
    title: String,
    artist: String,
    year: Option<String>,
    /// Its tracks' folders.
    dirs: BTreeSet<String>,
    /// Its tracks' titles, lower case.
    titles: BTreeSet<String>,
    /// Its tracks' album artists (else artists), one per track.
    artists: Vec<String>,
}

impl Db {
    /// The library's health (HLT-1).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn health(&self) -> Result<Health, DbError> {
        let albums = self.health_albums()?;
        let mut health = Health::default();
        let mut stmt = self.conn.prepare(
            "SELECT id, sort_date IS NULL, cover IS NULL FROM library.album
             WHERE release_type != '' ORDER BY title COLLATE NOCASE, id",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })? {
            let (id, undated, no_art) = row?;
            if undated {
                health.no_year.push(id);
            }
            if no_art {
                health.no_art.push(id);
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT a.id, count(*) FROM library.album a JOIN library.track t ON t.album_id = a.id
             WHERE a.release_type != '' AND a.track_count > 1 AND NOT EXISTS (
               SELECT 1 FROM library.tag g WHERE g.track_id = t.id AND g.field = 'TRACKNUMBER')
             GROUP BY a.id ORDER BY a.title COLLATE NOCASE, a.id",
        )?;
        health.no_track_number = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;

        // One title, one folder, several album artists.
        let mut by_dir: BTreeMap<(&str, String), BTreeSet<i64>> = BTreeMap::new();
        for a in albums.values() {
            for d in &a.dirs {
                by_dir
                    .entry((d.as_str(), a.title.to_lowercase()))
                    .or_default()
                    .insert(a.id);
            }
        }
        let mut splits: BTreeSet<Vec<i64>> = BTreeSet::new();
        for ids in by_dir.values() {
            let artists: BTreeSet<String> = ids
                .iter()
                .map(|id| albums[id].artist.to_lowercase())
                .collect();
            if artists.len() > 1 {
                splits.insert(ids.iter().copied().collect());
            }
        }
        health.artist_splits = merge_overlapping(splits);

        // One title and album artist, several albums.
        let mut by_key: BTreeMap<(String, String), Vec<&Album>> = BTreeMap::new();
        for a in albums.values() {
            by_key
                .entry((a.title.to_lowercase(), a.artist.to_lowercase()))
                .or_default()
                .push(a);
        }
        for same in by_key.values().filter(|v| v.len() > 1) {
            let shared = |a: &Album, b: &Album| {
                let common = a.titles.intersection(&b.titles).count();
                2 * common >= a.titles.len().min(b.titles.len()).max(1)
            };
            let copies = same
                .iter()
                .enumerate()
                .any(|(i, a)| same[i + 1..].iter().any(|b| shared(a, b)));
            let years: BTreeSet<&String> = same.iter().filter_map(|a| a.year.as_ref()).collect();
            let folders: BTreeSet<&String> = same.iter().flat_map(|a| &a.dirs).collect();
            if copies {
                health.duplicates.push(same.iter().map(|a| a.id).collect());
            } else if years.len() <= 1 && folders.len() > 1 {
                let mut discs: Vec<&&Album> = same.iter().collect();
                discs.sort_by(|a, b| a.dirs.first().cmp(&b.dirs.first()).then(a.id.cmp(&b.id)));
                health
                    .split_discs
                    .push(discs.iter().map(|a| a.id).collect());
            }
        }
        Ok(health)
    }

    /// What merging `albums` would set (HLT-2): their discs numbered if they're a split
    /// album's discs, else the main album artist most of their tracks have. `None` if
    /// they're not albums.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn merge(&self, albums: &[i64]) -> Result<Option<Merge>, DbError> {
        let health = self.health()?;
        let mut sorted = albums.to_vec();
        sorted.sort_unstable();
        if let Some(discs) = health.split_discs.iter().find(|d| {
            let mut s = (*d).clone();
            s.sort_unstable();
            s == sorted
        }) {
            return Ok(Some(Merge::Discs(discs.clone())));
        }
        let all = self.health_albums()?;
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for a in albums.iter().filter_map(|id| all.get(id)) {
            for artist in &a.artists {
                *counts.entry(main_artist(artist)).or_default() += 1;
            }
        }
        Ok(counts
            .into_iter()
            .filter(|(name, _)| !name.is_empty())
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
            .map(|(name, _)| Merge::AlbumArtist(name.to_owned())))
    }

    /// Every album but the unknown one, by id, with its tracks' folders, titles and artists.
    fn health_albums(&self) -> Result<BTreeMap<i64, Album>, DbError> {
        let mut albums: BTreeMap<i64, Album> = BTreeMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.title, a.artist, substr(a.release_date, 1, 4), t.folder, t.rel_path,
                    (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                     ORDER BY ord LIMIT 1),
                    coalesce(
                      (SELECT value FROM library.tag WHERE track_id = t.id
                       AND field = 'ALBUMARTIST' ORDER BY ord LIMIT 1),
                      (SELECT value FROM library.tag WHERE track_id = t.id
                       AND field = 'ARTIST' ORDER BY ord LIMIT 1))
             FROM library.album a JOIN library.track t ON t.album_id = a.id
             WHERE a.release_type != '' AND a.title != ''",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?;
        for row in rows {
            let (id, title, artist, year, folder, path, track_title, track_artist) = row?;
            let a = albums.entry(id).or_insert_with(|| Album {
                id,
                title,
                artist,
                year,
                dirs: BTreeSet::new(),
                titles: BTreeSet::new(),
                artists: Vec::new(),
            });
            let parent = path.rsplit_once('/').map_or("", |(d, _)| d);
            a.dirs.insert(format!("{folder}/{parent}"));
            a.titles.extend(track_title.map(|t| t.to_lowercase()));
            a.artists.extend(track_artist);
        }
        Ok(albums)
    }
}

/// Joins sets that share an album, so each album is in one set.
fn merge_overlapping(sets: BTreeSet<Vec<i64>>) -> Vec<Vec<i64>> {
    let mut out: Vec<BTreeSet<i64>> = Vec::new();
    for set in sets {
        let mut set: BTreeSet<i64> = set.into_iter().collect();
        out.retain(|o| {
            if o.is_disjoint(&set) {
                true
            } else {
                set.extend(o);
                false
            }
        });
        out.push(set);
    }
    let mut out: Vec<Vec<i64>> = out.into_iter().map(|s| s.into_iter().collect()).collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    fn store(db: &mut Db, path: &str, tags: &[(&str, &str)]) -> i64 {
        db.picked("f");
        let track = Track {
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
            content_hash: path.bytes().collect(),
            picture: None,
            cover: None,
        };
        let entry = Entry {
            rel_path: path.to_owned(),
            size: 1,
            mtime_ms: 1,
        };
        db.store_track("f", &entry, &track).unwrap();
        db.conn
            .query_row(
                "SELECT id FROM library.track WHERE rel_path = ?1",
                [path],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn album_of(db: &Db, track: i64) -> i64 {
        db.conn
            .query_row(
                "SELECT album_id FROM library.track WHERE id = ?1",
                [track],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn albums_split_by_their_artists_tags_merge_under_the_main_one() {
        let mut db = Db::open_in_memory().unwrap();
        let tags = |artist, title| [("ALBUM", "Split"), ("ARTIST", artist), ("TITLE", title)];
        let band = store(&mut db, "Split/1.flac", &tags("Band", "a"));
        let singer = store(&mut db, "Split/2.flac", &tags("Singer", "b"));
        store(&mut db, "Split/3.flac", &tags("Band feat. Other", "c"));
        // Two unrelated albums of one title in different folders: no issue.
        store(
            &mut db,
            "Hits A/1.flac",
            &[("ALBUM", "Hits"), ("ARTIST", "A"), ("TITLE", "h")],
        );
        store(
            &mut db,
            "Hits B/1.flac",
            &[("ALBUM", "Hits"), ("ARTIST", "B"), ("TITLE", "i")],
        );
        db.regroup().unwrap();
        let mut split = vec![album_of(&db, band), album_of(&db, singer)];
        split.sort_unstable();
        assert_eq!(db.health().unwrap().artist_splits, [split.clone()]);
        assert_eq!(
            db.merge(&split).unwrap(),
            Some(Merge::AlbumArtist("Band".into())),
            "the main artist most tracks have, guests dropped"
        );
        assert_eq!(db.merge(&[]).unwrap(), None);
    }

    #[test]
    fn split_discs_copies_and_the_rest() {
        let mut db = Db::open_in_memory().unwrap();
        let tags = |album, title, number| {
            [
                ("ALBUM", album),
                ("ARTIST", "Band"),
                ("TITLE", title),
                ("TRACKNUMBER", number),
            ]
        };
        store(
            &mut db,
            "Fine/1.flac",
            &[
                ("ALBUM", "Fine"),
                ("ARTIST", "Band"),
                ("DATE", "2001"),
                ("TRACKNUMBER", "1"),
            ],
        );
        let undated = store(&mut db, "Undated/1.flac", &tags("Undated", "a", "1"));
        store(
            &mut db,
            "Undated/2.flac",
            &[("ALBUM", "Undated"), ("ARTIST", "Band")],
        );
        // Two discs in two folders, both tagged track 1.
        let one = store(&mut db, "Double/CD1/1.flac", &tags("Double", "x", "1"));
        let two = store(&mut db, "Double/CD2/1.flac", &tags("Double", "y", "1"));
        // The same album twice.
        let copy = store(&mut db, "Copy/1.flac", &tags("Copy", "z", "1"));
        let again = store(&mut db, "Copy (2)/1.flac", &tags("Copy", "Z", "1"));
        db.regroup().unwrap();
        let a = |t| album_of(&db, t);
        let h = db.health().unwrap();
        assert_eq!(h.split_discs, [vec![a(one), a(two)]]);
        assert_eq!(
            db.merge(&[a(two), a(one)]).unwrap(),
            Some(Merge::Discs(vec![a(one), a(two)]))
        );
        assert_eq!(h.duplicates, [vec![a(copy), a(again)]]);
        assert_eq!(h.artist_splits, Vec::<Vec<i64>>::new());
        assert!(h.no_year.contains(&a(undated)) && h.no_year.contains(&a(one)));
        assert_eq!(h.no_year.len(), 5, "all but Fine");
        assert_eq!(h.no_track_number, [(a(undated), 1)]);
        assert_eq!(h.no_art.len(), 6, "no covers anywhere");
    }

    #[test]
    fn sets_that_share_an_album_join() {
        let sets = BTreeSet::from([vec![1, 2], vec![2, 3], vec![5, 6]]);
        assert_eq!(merge_overlapping(sets), [vec![1, 2, 3], vec![5, 6]]);
    }
}
