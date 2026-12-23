// SPDX-License-Identifier: MIT
//! Library health (HLT-1, HLT-2): albums that look wrong, by issue, and the merges that
//! would make albums that should be one, one.
//!
//! - **No year**: no date to sort by (LIB-9); they sit under `undated`.
//! - **Split by album artist**: albums of one title whose tracks share a folder, filed
//!   under different album artists. Folders are only a hint here: grouping ignores them.
//!   Merged under the main artist (featured guests dropped) most of their tracks have.
//! - **Split discs**: albums of one title and album artist, from different folders, kept
//!   apart (their disc and track numbers collide), with different track titles. Merged by
//!   numbering their discs on from one another, in folder order.
//! - **Duplicate editions**: albums of one title and album artist whose tracks mostly share
//!   titles (" - Remastered"-style endings ignored): copies, or the same album released
//!   again. Nothing to merge.
//! - **No art**, and **no track numbers** (albums of more than one track with tracks that
//!   have none).
//!
//! A merge is offered only when grouping, run on the albums' tracks with its edits made,
//! gives one album: the set is listed as split only then. The unknown album is left out.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::OptionalExtension;

use crate::db::{Db, DbError};
use crate::group::{self, TrackTags, main_artist, number};

/// The issues found, each the albums it affects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    pub no_year: Vec<i64>,
    /// Each merges into one album under one album artist.
    pub artist_splits: Vec<Split>,
    /// Each merges into one album, its albums' discs in this order.
    pub split_discs: Vec<Split>,
    pub duplicates: Vec<Vec<i64>>,
    pub no_art: Vec<i64>,
    /// Each album with how many of its tracks have no track number.
    pub no_track_number: Vec<(i64, u32)>,
}

/// Albums that should be one, and the merge that makes them one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub albums: Vec<i64>,
    pub plan: Plan,
}

/// What a library-health merge does, as the screen says it (HLT-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    /// One album artist for every track.
    AlbumArtist(String),
    /// The albums' discs numbered on from one another: this many in all.
    Discs(u32),
}

/// A merge and the tag edits that make it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub merge: Merge,
    /// Each: these tracks get this field set to these values (none: taken away).
    pub edits: Vec<(Vec<i64>, String, Vec<String>)>,
}

struct Album<'a> {
    id: i64,
    title: String,
    artist: String,
    tracks: Vec<&'a TrackTags>,
}

impl Album<'_> {
    fn dirs(&self) -> BTreeSet<&str> {
        self.tracks.iter().map(|t| t.dir.as_str()).collect()
    }

    /// Its track titles, without " - Remastered"-style endings, lower case.
    fn titles(&self) -> BTreeSet<String> {
        self.tracks
            .iter()
            .filter_map(|t| t.first("TITLE"))
            .map(base_title)
            .collect()
    }
}

impl Db {
    /// The library's health (HLT-1).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn health(&self) -> Result<Health, DbError> {
        let tracks = group::load(&self.conn)?;
        let albums = self.health_albums(&tracks)?;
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
            for d in a.dirs() {
                by_dir
                    .entry((d, a.title.to_lowercase()))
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
        health.artist_splits = merge_overlapping(splits)
            .into_iter()
            .filter_map(|set| {
                let plan = artist_plan(&tracks, &albums, &set)?;
                Some(Split { albums: set, plan })
            })
            .collect();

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
                let (ta, tb) = (a.titles(), b.titles());
                2 * ta.intersection(&tb).count() >= ta.len().min(tb.len()).max(1)
            };
            let copies = same
                .iter()
                .enumerate()
                .any(|(i, a)| same[i + 1..].iter().any(|b| shared(a, b)));
            let ids: Vec<i64> = same.iter().map(|a| a.id).collect();
            if copies {
                health.duplicates.push(ids);
            } else if let Some(split) = disc_split(&tracks, &albums, &ids) {
                health.split_discs.push(split);
            }
        }
        Ok(health)
    }

    /// The merge that makes `albums` one (HLT-2): only for a set the health lists as split,
    /// as it is now. `None` otherwise.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn merge_plan(&self, albums: &[i64]) -> Result<Option<Plan>, DbError> {
        let mut sorted = albums.to_vec();
        sorted.sort_unstable();
        let health = self.health()?;
        Ok(health
            .artist_splits
            .into_iter()
            .chain(health.split_discs)
            .find(|s| {
                let mut ids = s.albums.clone();
                ids.sort_unstable();
                ids == sorted
            })
            .map(|s| s.plan))
    }

    /// The album track `track` is in, if any.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_of_track(&self, track: i64) -> Result<Option<i64>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT album_id FROM library.track WHERE id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Every album but the unknown one, by id, with its tracks.
    fn health_albums<'a>(
        &self,
        tracks: &'a [TrackTags],
    ) -> Result<BTreeMap<i64, Album<'a>>, DbError> {
        let by_id: HashMap<i64, &TrackTags> = tracks.iter().map(|t| (t.id, t)).collect();
        let mut albums: BTreeMap<i64, Album> = BTreeMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.title, a.artist, t.id
             FROM library.album a JOIN library.track t ON t.album_id = a.id
             WHERE a.release_type != '' AND a.title != ''",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (id, title, artist, track) = row?;
            let a = albums.entry(id).or_insert_with(|| Album {
                id,
                title,
                artist,
                tracks: Vec::new(),
            });
            a.tracks.extend(by_id.get(&track));
        }
        Ok(albums)
    }
}

/// The main album artist most of `set`'s tracks have, set on every track (its sort name
/// taken away, so it sorts by the new one), if that makes them one album.
fn artist_plan(all: &[TrackTags], albums: &BTreeMap<i64, Album>, set: &[i64]) -> Option<Plan> {
    let tracks: Vec<&TrackTags> = set
        .iter()
        .filter_map(|id| albums.get(id))
        .flat_map(|a| a.tracks.iter().copied())
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for t in &tracks {
        if let Some(artist) = t.first("ALBUMARTIST").or_else(|| t.first("ARTIST")) {
            *counts.entry(main_artist(artist)).or_default() += 1;
        }
    }
    let name = counts
        .into_iter()
        .filter(|(name, _)| !name.is_empty())
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))?
        .0
        .to_owned();
    let ids: Vec<i64> = tracks.iter().map(|t| t.id).collect();
    let mut edits = vec![(ids, "ALBUMARTIST".to_owned(), vec![name.clone()])];
    let sorted: Vec<i64> = tracks
        .iter()
        .filter(|t| t.first("ALBUMARTISTSORT").is_some())
        .map(|t| t.id)
        .collect();
    if !sorted.is_empty() {
        edits.push((sorted, "ALBUMARTISTSORT".to_owned(), Vec::new()));
    }
    let plan = Plan {
        merge: Merge::AlbumArtist(name),
        edits,
    };
    joins(all, &tracks, &plan).then_some(plan)
}

/// `ids` in folder order (natural, case ignored), with their discs numbered on from one
/// another, if that makes them one album.
fn disc_split(all: &[TrackTags], albums: &BTreeMap<i64, Album>, ids: &[i64]) -> Option<Split> {
    let folders: BTreeSet<&str> = ids
        .iter()
        .filter_map(|id| albums.get(id))
        .flat_map(Album::dirs)
        .collect();
    if folders.len() < 2 {
        return None;
    }
    let mut order: Vec<&Album> = ids.iter().filter_map(|id| albums.get(id)).collect();
    order.sort_by(|a, b| {
        natural(
            a.dirs().first().copied().unwrap_or(""),
            b.dirs().first().copied().unwrap_or(""),
        )
        .then(a.id.cmp(&b.id))
    });
    let mut edits = Vec::new();
    let mut tracks: Vec<&TrackTags> = Vec::new();
    let mut next = 1;
    for a in &order {
        let mut discs: BTreeMap<u32, Vec<i64>> = BTreeMap::new();
        for t in &a.tracks {
            let disc = number(t.first("DISCNUMBER")).unwrap_or(1);
            discs.entry(disc).or_default().push(t.id);
        }
        for ids in discs.into_values() {
            edits.push((ids, "DISCNUMBER".to_owned(), vec![next.to_string()]));
            next += 1;
        }
        tracks.extend(a.tracks.iter().copied());
    }
    let plan = Plan {
        merge: Merge::Discs(next - 1),
        edits,
    };
    joins(all, &tracks, &plan).then(|| Split {
        albums: order.iter().map(|a| a.id).collect(),
        plan,
    })
}

/// Whether grouping makes `tracks` one album of their own once `plan`'s edits are made:
/// run with every track of `all` that could join them (one of their album titles).
fn joins(all: &[TrackTags], tracks: &[&TrackTags], plan: &Plan) -> bool {
    let mine: BTreeSet<i64> = tracks.iter().map(|t| t.id).collect();
    let titles: BTreeSet<String> = tracks
        .iter()
        .filter_map(|t| t.first("ALBUM"))
        .map(str::to_lowercase)
        .collect();
    let edited: Vec<TrackTags> = all
        .iter()
        .filter(|t| {
            mine.contains(&t.id)
                || t.first("ALBUM")
                    .is_some_and(|a| titles.contains(&a.to_lowercase()))
        })
        .map(|t| {
            let mut t = t.clone();
            for (ids, field, values) in &plan.edits {
                if ids.contains(&t.id) {
                    t.tags.retain(|(f, _)| f != field);
                    t.tags
                        .extend(values.iter().map(|v| (field.clone(), v.clone())));
                }
            }
            t
        })
        .collect();
    let albums = group::group(&edited);
    let with_mine: Vec<&group::Album> = albums
        .iter()
        .filter(|a| a.tracks.iter().any(|(id, _, _)| mine.contains(id)))
        .collect();
    with_mine.len() == 1
        && with_mine[0]
            .tracks
            .iter()
            .all(|(id, _, _)| mine.contains(id))
}

/// A track title without a " - Remastered 2011"-style ending, lower case.
fn base_title(title: &str) -> String {
    let lower = title.to_lowercase();
    let cut = [" - ", " (", " ["]
        .iter()
        .filter_map(|m| lower.find(m))
        .filter(|&i| i > 0)
        .min();
    cut.map_or(lower.as_str(), |i| &lower[..i])
        .trim()
        .to_owned()
}

/// Compares names with runs of digits as numbers and case ignored: `CD2` before `CD10`.
pub(crate) fn natural(left: &str, right: &str) -> Ordering {
    let (mut left, mut right) = (left.chars().peekable(), right.chars().peekable());
    loop {
        let order = match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(l), Some(r)) if l.is_ascii_digit() && r.is_ascii_digit() => {
                let (l, r) = (digits(&mut left), digits(&mut right));
                l.len().cmp(&r.len()).then(l.cmp(&r))
            }
            (Some(l), Some(r)) => {
                left.next();
                right.next();
                l.to_lowercase().cmp(r.to_lowercase())
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// A run of digits taken from `chars`, without leading zeros.
fn digits(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut run = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        run.push(c);
    }
    run.trim_start_matches('0').to_owned()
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
        let h = db.health().unwrap();
        assert_eq!(h.artist_splits.len(), 1);
        assert_eq!(h.artist_splits[0].albums, split);
        let plan = db.merge_plan(&split).unwrap().unwrap();
        assert_eq!(
            plan.merge,
            Merge::AlbumArtist("Band".into()),
            "the main artist most tracks have, guests dropped"
        );
        assert_eq!(plan.edits.len(), 1);
        assert_eq!(plan.edits[0].0.len(), 3);
        assert_eq!(db.merge_plan(&[]).unwrap(), None);
        assert_eq!(
            db.merge_plan(&split[..1]).unwrap(),
            None,
            "not a listed set"
        );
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
        assert_eq!(h.split_discs.len(), 1);
        assert_eq!(h.split_discs[0].albums, [a(one), a(two)]);
        let plan = db.merge_plan(&[a(two), a(one)]).unwrap().unwrap();
        assert_eq!(plan.merge, Merge::Discs(2));
        assert_eq!(
            plan.edits,
            [
                (vec![one], "DISCNUMBER".to_owned(), vec!["1".to_owned()]),
                (vec![two], "DISCNUMBER".to_owned(), vec!["2".to_owned()])
            ]
        );
        assert_eq!(h.duplicates, [vec![a(copy), a(again)]]);
        assert_eq!(h.artist_splits, []);
        assert!(h.no_year.contains(&a(undated)) && h.no_year.contains(&a(one)));
        assert_eq!(h.no_year.len(), 5, "all but Fine");
        assert_eq!(h.no_track_number, [(a(undated), 1)]);
        assert_eq!(h.no_art.len(), 6, "no covers anywhere");
    }

    #[test]
    fn only_sets_a_merge_would_join_are_split() {
        let mut db = Db::open_in_memory().unwrap();
        // Different years: editions, which one album artist wouldn't join.
        let live = |artist, date| [("ALBUM", "Live"), ("ARTIST", artist), ("DATE", date)];
        store(&mut db, "Live/1.flac", &live("Band", "2001"));
        store(&mut db, "Live/2.flac", &live("Singer", "2003"));
        // Singles (no album tag) by different artists in one folder.
        store(
            &mut db,
            "Loose/1.flac",
            &[("ARTIST", "A"), ("TITLE", "Intro")],
        );
        store(
            &mut db,
            "Loose/2.flac",
            &[("ARTIST", "B"), ("TITLE", "Intro")],
        );
        // A remaster: the same songs with an ending on their titles.
        let tags = |title: &'static str| {
            [
                ("ALBUM", "Road"),
                ("ARTIST", "Band"),
                ("TITLE", title),
                ("TRACKNUMBER", "1"),
            ]
        };
        let road = store(&mut db, "Road/1.flac", &tags("Come Together"));
        let remaster = store(
            &mut db,
            "Road (Remastered)/1.flac",
            &tags("Come Together - Remastered 2009"),
        );
        db.regroup().unwrap();
        let h = db.health().unwrap();
        assert_eq!(h.artist_splits, []);
        assert_eq!(h.split_discs, []);
        assert_eq!(
            h.duplicates,
            [vec![album_of(&db, road), album_of(&db, remaster)]]
        );
    }

    #[test]
    fn discs_number_on_from_each_part_in_folder_order() {
        let mut db = Db::open_in_memory().unwrap();
        let t = |disc, title| {
            [
                ("ALBUM", "Box"),
                ("ARTIST", "Band"),
                ("DISCNUMBER", disc),
                ("TITLE", title),
                ("TRACKNUMBER", "1"),
            ]
        };
        // CD10 holds two discs of its own; CD2 one.
        let ten_a = store(&mut db, "Box/CD10/1.flac", &t("1", "j"));
        let ten_b = store(&mut db, "Box/CD10/2.flac", &t("2", "k"));
        let two = store(&mut db, "Box/CD2/1.flac", &t("1", "b"));
        db.regroup().unwrap();
        let h = db.health().unwrap();
        let (a10, a2) = (album_of(&db, ten_a), album_of(&db, two));
        assert_eq!(h.split_discs[0].albums, [a2, a10], "CD2 before CD10");
        let plan = db.merge_plan(&[a10, a2]).unwrap().unwrap();
        assert_eq!(plan.merge, Merge::Discs(3));
        assert_eq!(
            plan.edits,
            [
                (vec![two], "DISCNUMBER".to_owned(), vec!["1".to_owned()]),
                (vec![ten_a], "DISCNUMBER".to_owned(), vec!["2".to_owned()]),
                (vec![ten_b], "DISCNUMBER".to_owned(), vec!["3".to_owned()])
            ]
        );
    }

    #[test]
    fn an_artist_merge_takes_the_sort_names_away() {
        let mut db = Db::open_in_memory().unwrap();
        // One that joins only itself; its Singer track sorts as Singer.
        let mine = store(
            &mut db,
            "C/1.flac",
            &[("ALBUM", "Mine"), ("ARTIST", "Band"), ("TITLE", "m")],
        );
        let sorted = store(
            &mut db,
            "C/2.flac",
            &[
                ("ALBUM", "Mine"),
                ("ALBUMARTIST", "Singer"),
                ("ALBUMARTISTSORT", "Singer"),
                ("TITLE", "n"),
            ],
        );
        store(
            &mut db,
            "C/3.flac",
            &[("ALBUM", "Mine"), ("ARTIST", "Band"), ("TITLE", "o")],
        );
        db.regroup().unwrap();
        let h = db.health().unwrap();
        assert_eq!(h.artist_splits.len(), 1);
        let plan = &h.artist_splits[0].plan;
        assert_eq!(
            plan.edits[1],
            (vec![sorted], "ALBUMARTISTSORT".to_owned(), vec![])
        );
        assert!(plan.edits[0].0.contains(&mine));
    }

    #[test]
    fn a_merge_that_would_take_in_another_album_doesnt_join() {
        let t = |id, dir: &str, artist: &str, n: &str| TrackTags {
            id,
            dir: dir.to_owned(),
            tags: [("ALBUM", "Hits"), ("ARTIST", artist), ("TRACKNUMBER", n)]
                .map(|(f, v)| (f.to_owned(), v.to_owned()))
                .to_vec(),
        };
        let all = [
            t(1, "B", "Band", "1"),
            t(2, "B", "Singer", "2"),
            t(3, "A", "Band", "5"),
        ];
        let plan = Plan {
            merge: Merge::AlbumArtist("Band".into()),
            edits: vec![(vec![1, 2], "ALBUMARTIST".into(), vec!["Band".into()])],
        };
        assert!(
            !joins(&all, &[&all[0], &all[1]], &plan),
            "track 3 would join them"
        );
        assert!(joins(&all[..2], &[&all[0], &all[1]], &plan));
    }

    #[test]
    fn names_compare_naturally_and_titles_lose_their_endings() {
        assert_eq!(natural("CD2", "cd10"), Ordering::Less);
        assert_eq!(natural("Disc 03", "disc 3"), Ordering::Equal);
        assert_eq!(natural("a", "ab"), Ordering::Less);
        assert_eq!(natural("b", "a"), Ordering::Greater);
        assert_eq!(base_title("Song - Remastered 2011"), "song");
        assert_eq!(base_title("Song (Live)"), "song");
        assert_eq!(base_title("(Intro)"), "(intro)");
    }

    #[test]
    fn sets_that_share_an_album_join() {
        let sets = BTreeSet::from([vec![1, 2], vec![2, 3], vec![5, 6]]);
        assert_eq!(merge_overlapping(sets), [vec![1, 2, 3], vec![5, 6]]);
    }
}
