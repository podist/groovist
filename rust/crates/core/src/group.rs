// SPDX-License-Identifier: MIT
//! Grouping tracks into albums and album artists (LIB-5 to LIB-13, design notes
//! "Grouping"). [`Db::regroup`] rebuilds `library.album` and `library.artist` from every
//! track's tags; [`group`] is the rule itself, with no database.
//!
//! - **Album key.** The `MusicBrainz` release ID when present; otherwise album title plus
//!   album artist, falling back to the first artist (case ignored).
//! - **Editions.** Tracks with the same key but different years (DATE) are separate albums,
//!   unless they share a release ID; a track with no year joins whichever edition it fits.
//!   Each directory's tracks join the first album whose disc and track numbers they don't
//!   collide with; folders decide nothing else (LIB-6, LIB-7, LIB-14).
//! - **No album tag.** Provisional: such a track is a single of its own, titled by its title.
//! - **No album and no artist** (files saved from messages, voice notes): every such track
//!   goes in one album, unknown: no title, no artist, never split into editions. A regroup
//!   leaves it out unless the user shows it (settings, [`SHOW_UNKNOWN`]).

use std::collections::{BTreeMap, HashMap};

use rusqlite::{OptionalExtension, params};

use crate::db::{Db, DbError};

/// The setting that shows the unknown album: `"1"` shows it; hidden otherwise.
pub const SHOW_UNKNOWN: &str = "show_unknown";

/// What grouping needs from one track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackTags {
    pub id: i64,
    /// The directory the file sits in: the folder's key, then the path's directories.
    pub dir: String,
    /// Every tag field, upper case, in file order.
    pub tags: Vec<(String, String)>,
}

impl TrackTags {
    fn all(&self, field: &str) -> impl Iterator<Item = &str> {
        self.tags
            .iter()
            .filter(move |(f, _)| f == field)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn first(&self, field: &str) -> Option<&str> {
        self.all(field).next()
    }

    /// No album, no release ID, no artist of any kind, not a compilation.
    fn unknown(&self) -> bool {
        ["ALBUM", "MUSICBRAINZ_ALBUMID", "ALBUMARTIST", "ARTIST"]
            .iter()
            .all(|f| self.first(f).is_none())
            && !self.compilation()
    }

    /// The release date: DATE, else YEAR.
    fn date(&self) -> Option<String> {
        date(self.first("DATE")).or_else(|| date(self.first("YEAR")))
    }

    /// Whether the tags mark a compilation: the flag, or a Various Artists album artist.
    fn compilation(&self) -> bool {
        self.first("COMPILATION").is_some_and(|v| v.trim() == "1")
            || self
                .all("ALBUMARTIST")
                .any(|n| n.trim().eq_ignore_ascii_case(VARIOUS))
    }
}

/// One album as grouping built it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    pub title: String,
    /// The album artists in tag order (empty for a compilation).
    pub artists: Vec<Artist>,
    /// As shown: the album artists joined, or the tag's own text for a compilation.
    pub artist: String,
    pub mb_release_id: Option<String>,
    pub compilation: bool,
    pub sort_date: Option<String>,
    pub release_date: Option<String>,
    pub release_type: String,
    /// The album of tracks with no album and no artist (see the module's notes).
    pub unknown: bool,
    /// The tracks: (id, disc, number), ordered by disc then number.
    pub tracks: Vec<(i64, u32, Option<u32>)>,
}

/// An album artist and how it sorts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artist {
    pub name: String,
    pub sort_name: String,
    /// Whether [`Self::sort_name`] came from a sort tag (it then wins over a derived one).
    pub sort_tagged: bool,
}

/// The leading number of a "3", "03" or "3/12" tag.
pub(crate) fn number(value: Option<&str>) -> Option<u32> {
    let v = value?.trim();
    let digits: String = v.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// A date tag as `YYYY`, `YYYY-MM` or `YYYY-MM-DD`; None if it doesn't start with a year.
fn date(value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    let year = v.get(..4)?;
    if !year.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = v.get(4..).unwrap_or("");
    let more: String = rest
        .chars()
        .take(6)
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    Some(format!("{year}{}", more.trim_end_matches('-')))
}

/// An artist without its featured guests: "Band feat. Guest", "Band (ft. Guest)" and
/// "Band featuring Guest" are all "Band". Featured artists belong to the track; they don't
/// change which artist an album or single is filed under.
pub(crate) fn main_artist(name: &str) -> &str {
    const MARKS: &[&str] = &[
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
        " (feat",
        " [feat",
        " (ft",
        " [ft",
        " (featuring",
        " [featuring",
    ];
    // ASCII case only: the marks are ASCII, and offsets stay those of `name`.
    let lower = name.to_ascii_lowercase();
    let cut = MARKS.iter().filter_map(|m| lower.find(m)).min();
    cut.map_or(name, |i| &name[..i]).trim()
}

/// LIB-13: the sort tag when there is one, else the name without a leading "The", case
/// ignored.
fn sort_name(name: &str, tag: Option<&str>) -> String {
    let base = tag.map_or(name, str::trim);
    let lower = base.to_lowercase();
    lower
        .strip_prefix("the ")
        .filter(|_| tag.is_none())
        .map_or(lower.clone(), str::to_owned)
}

const VARIOUS: &str = "various artists";

/// The kind of the unknown album's key.
const UNKNOWN: &str = "unknown";

/// An album key: (kind, then one or two values), case folded.
type AlbumKey = (String, String, String);

/// The album key and the pieces an album is built from, for one track.
struct Keyed<'a> {
    track: &'a TrackTags,
    key: AlbumKey,
    year: Option<String>,
    disc: u32,
    number: Option<u32>,
}

/// Groups tracks into albums (see the module's notes). Albums come out in the order of
/// their first track in `tracks`.
#[must_use]
pub fn group(tracks: &[TrackTags]) -> Vec<Album> {
    let mut keyed: Vec<Keyed> = Vec::with_capacity(tracks.len());
    for t in tracks {
        // A compilation's tracks have their own artists: they key on Various Artists.
        let artist = if t.compilation() {
            VARIOUS.to_owned()
        } else {
            main_artist(
                t.first("ALBUMARTIST")
                    .or_else(|| t.first("ARTIST"))
                    .unwrap_or(""),
            )
            .to_lowercase()
        };
        let mb = t.first("MUSICBRAINZ_ALBUMID").map(str::to_lowercase);
        let key = match (mb, t.first("ALBUM")) {
            (Some(id), _) => ("mb".to_owned(), id, String::new()),
            (None, Some(title)) => ("tag".to_owned(), title.to_lowercase(), artist),
            (None, None) if t.unknown() => (UNKNOWN.to_owned(), String::new(), String::new()),
            (None, None) => ("single".to_owned(), t.id.to_string(), String::new()),
        };
        let year = if key.0 == "mb" || key.0 == UNKNOWN {
            None
        } else {
            t.date().map(|d| d[..4].to_owned())
        };
        keyed.push(Keyed {
            track: t,
            key,
            year,
            disc: number(t.first("DISCNUMBER")).unwrap_or(1),
            number: number(t.first("TRACKNUMBER")),
        });
    }

    // Tracks by album key, in first-seen order.
    let mut index: HashMap<&AlbumKey, usize> = HashMap::new();
    let mut groups: Vec<Vec<&Keyed>> = Vec::new();
    for k in &keyed {
        let i = *index.entry(&k.key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[i].push(k);
    }
    let mut albums = Vec::new();
    for members in groups {
        if members[0].key.0 == UNKNOWN {
            albums.push(album(&members));
            continue;
        }
        // Chunks of one directory and one year, dated ones first, each in path order. Each
        // joins the first edition it doesn't collide with whose year it shares; a chunk
        // with no year fits any year, so a missing DATE never splits an album.
        let mut chunks: BTreeMap<(bool, &str, &Option<String>), Vec<&Keyed>> = BTreeMap::new();
        for k in members {
            chunks
                .entry((k.year.is_none(), k.track.dir.as_str(), &k.year))
                .or_default()
                .push(k);
        }
        let mut editions: Vec<(Option<&String>, Vec<&Keyed>)> = Vec::new();
        for ((_, _, year), here) in chunks {
            let fits = |(y, e): &&mut (Option<&String>, Vec<&Keyed>)| {
                (year.is_none() || y.is_none() || *y == year.as_ref()) && !collides(e, &here)
            };
            match editions.iter_mut().find(fits) {
                Some((y, e)) => {
                    if y.is_none() {
                        *y = year.as_ref();
                    }
                    e.extend(here);
                }
                None => editions.push((year.as_ref(), here)),
            }
        }
        albums.extend(editions.iter().map(|(_, e)| album(e)));
    }
    albums
}

/// Whether two sets of tracks share a disc and track number.
fn collides(a: &[&Keyed], b: &[&Keyed]) -> bool {
    b.iter()
        .any(|y| y.number.is_some() && a.iter().any(|x| x.disc == y.disc && x.number == y.number))
}

/// Builds one album from its tracks (all with the same key).
fn album(tracks: &[&Keyed]) -> Album {
    let mut sorted: Vec<&&Keyed> = tracks.iter().collect();
    sorted.sort_by_key(|k| (k.disc, k.number.unwrap_or(u32::MAX), k.track.id));
    // The first track by disc and number spells the title and album artists.
    let first = sorted[0].track;
    // The album artists, else the first artist; each with its own sort tag.
    let (names, sorts): (Vec<&str>, Vec<&str>) = {
        let tagged: Vec<&str> = first.all("ALBUMARTIST").map(main_artist).collect();
        if tagged.is_empty() {
            (
                first.first("ARTIST").map(main_artist).into_iter().collect(),
                first.first("ARTISTSORT").into_iter().collect(),
            )
        } else {
            (tagged, first.all("ALBUMARTISTSORT").collect())
        }
    };
    let compilation = tracks.iter().any(|k| k.track.compilation());
    let unknown = tracks[0].key.0 == UNKNOWN;
    let artists = if compilation {
        Vec::new()
    } else {
        names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let tag = sorts.get(i).copied().filter(|_| sorts.len() == names.len());
                Artist {
                    name: n.trim().to_owned(),
                    sort_name: sort_name(n, tag),
                    sort_tagged: tag.is_some(),
                }
            })
            .collect()
    };
    let title = if unknown {
        String::new()
    } else {
        first
            .first("ALBUM")
            .or_else(|| first.first("TITLE"))
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    // The primary type, unless a secondary type says what kind of album it is ("album;
    // live" is a live album).
    // Picard writes several types as separate values in Vorbis comments, or as one value
    // joined with ";" or "/" in ID3: take them all from the first track that has the tag.
    let types = tracks
        .iter()
        .map(|k| k.track.all("RELEASETYPE").collect::<Vec<_>>().join(";"))
        .find(|v| !v.is_empty());
    let release_type = types
        .map(|v| {
            let tokens: Vec<String> = v
                .split([';', '/', ','])
                .map(|t| t.trim().to_lowercase())
                .filter(|t| !t.is_empty())
                .collect();
            let secondary = ["live", "compilation"]
                .into_iter()
                .find(|s| tokens.iter().skip(1).any(|t| t == s));
            match (tokens.first(), secondary) {
                (Some(p), Some(s)) if p == "album" => s.to_owned(),
                (Some(p), _) => p.clone(),
                (None, _) => String::new(),
            }
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            if first.first("ALBUM").is_none() && first.first("MUSICBRAINZ_ALBUMID").is_none() {
                "single".to_owned()
            } else {
                "album".to_owned()
            }
        });
    // Not a release at all: no type.
    let release_type = if unknown { String::new() } else { release_type };
    let release_date = tracks.iter().find_map(|k| k.track.date());
    Album {
        title,
        artist: names.join(", "),
        artists,
        mb_release_id: first.first("MUSICBRAINZ_ALBUMID").map(str::to_owned),
        compilation,
        sort_date: tracks
            .iter()
            .find_map(|k| date(k.track.first("ORIGINALDATE")))
            .or_else(|| release_date.clone()),
        release_date,
        release_type,
        unknown,
        tracks: sorted
            .iter()
            .map(|k| (k.track.id, k.disc, k.number))
            .collect(),
    }
}

impl Db {
    /// Rebuilds the albums and album artists from every track's tags. Run after a scan.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn regroup(&mut self) -> Result<(), DbError> {
        self.search = None;
        let tx = self.conn.transaction()?;
        forget_unpicked(&tx)?;
        crate::edit::sync(&tx)?;
        let tracks = load(&tx)?;
        // A hidden unknown album's tracks are in no album: no page, list or search has them.
        let show_unknown = shows_unknown(&tx)?;
        let albums: Vec<Album> = group(&tracks)
            .into_iter()
            .filter(|a| show_unknown || !a.unknown)
            .collect();

        // Albums and artists keep their ids across a regroup, so a page or a saved reference
        // still names the same one: an album keeps the old id most of its tracks had, an
        // artist its name's. New ones get ids above every old one.
        let (old_album, old_artist) = old_ids(&tx)?;
        let mut next_album: i64 = tx.query_row(
            "SELECT coalesce(max(id), 0) + 1 FROM library.album",
            [],
            |r| r.get(0),
        )?;
        let mut next_artist: i64 = tx.query_row(
            "SELECT coalesce(max(id), 0) + 1 FROM library.artist",
            [],
            |r| r.get(0),
        )?;
        let mut taken = std::collections::HashSet::new();

        tx.execute("DELETE FROM library.album_artist", [])?;
        tx.execute("DELETE FROM library.album", [])?;
        tx.execute("DELETE FROM library.artist", [])?;
        {
            // Each artist's id, and whether its sort name came from a tag.
            let mut artist_ids: HashMap<String, (i64, bool)> = HashMap::new();
            let mut resort =
                tx.prepare("UPDATE library.artist SET sort_name = ?1 WHERE id = ?2")?;
            let mut add_artist =
                tx.prepare("INSERT INTO library.artist (id, name, sort_name) VALUES (?1, ?2, ?3)")?;
            let mut add_album = tx.prepare(
                "INSERT INTO library.album (id, title, artist, mb_release_id, compilation,
                   sort_date, release_date, release_type, track_count, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)",
            )?;
            let mut link = tx.prepare(
                "INSERT INTO library.album_artist (album_id, artist_id, ord) VALUES (?1, ?2, ?3)",
            )?;
            let mut place = tx.prepare(
                "UPDATE library.track SET album_id = ?1, disc = ?2, number = ?3 WHERE id = ?4",
            )?;
            let kept = keep_ids(&albums, &old_album);
            for (i, a) in albums.iter().enumerate() {
                let album_id = match kept.get(&i) {
                    Some(&id) if taken.insert(id) => id,
                    _ => {
                        next_album += 1;
                        next_album - 1
                    }
                };
                add_album.execute(params![
                    album_id,
                    a.title,
                    a.artist,
                    a.mb_release_id,
                    a.compilation,
                    a.sort_date,
                    a.release_date,
                    a.release_type,
                    i64::try_from(a.tracks.len()).unwrap_or(i64::MAX),
                ])?;
                for (ord, artist) in a.artists.iter().enumerate() {
                    // One artist per name, case ignored: the first spelling wins, and the
                    // first sort tag wins over a sort name made from the name (LIB-13).
                    let name_key = artist.name.to_lowercase();
                    let artist_id = if let Some(&(id, tagged)) = artist_ids.get(&name_key) {
                        if artist.sort_tagged && !tagged {
                            resort.execute(params![artist.sort_name, id])?;
                            artist_ids.insert(name_key, (id, true));
                        }
                        id
                    } else {
                        let id = old_artist.get(&name_key).copied().unwrap_or_else(|| {
                            next_artist += 1;
                            next_artist - 1
                        });
                        add_artist.execute(params![id, artist.name, artist.sort_name])?;
                        artist_ids.insert(name_key, (id, artist.sort_tagged));
                        id
                    };
                    link.execute(params![
                        album_id,
                        artist_id,
                        i64::try_from(ord).unwrap_or(i64::MAX)
                    ])?;
                }
                for &(track, disc, number) in &a.tracks {
                    place.execute(params![album_id, disc, number, track])?;
                }
            }
        }
        tx.execute(
            "UPDATE library.album SET duration_ms = (
               SELECT coalesce(sum(duration_ms), 0) FROM library.track WHERE album_id = album.id)",
            [],
        )?;
        crate::art::assign(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

/// Whether the user shows the unknown album ([`SHOW_UNKNOWN`]).
fn shows_unknown(tx: &rusqlite::Transaction) -> Result<bool, DbError> {
    let value: Option<String> = tx
        .query_row(
            "SELECT value FROM main.setting WHERE key = ?1",
            [SHOW_UNKNOWN],
            |r| r.get(0),
        )
        .optional()?;
    Ok(value.as_deref() == Some("1"))
}

/// The ids before a regroup: each track's album, and each artist's by lower-case name.
type OldIds = (HashMap<i64, i64>, HashMap<String, i64>);

/// Which old album id each new album (by index) keeps: an old album's id goes to the new
/// album holding most of its tracks, so a track edited into another album, even its first,
/// doesn't take the album's id with it. Biggest overlaps first; on a tie, the earlier album.
fn keep_ids(albums: &[Album], old: &HashMap<i64, i64>) -> HashMap<usize, i64> {
    let mut shared: HashMap<(usize, i64), usize> = HashMap::new();
    for (i, a) in albums.iter().enumerate() {
        for (track, _, _) in &a.tracks {
            if let Some(&id) = old.get(track) {
                *shared.entry((i, id)).or_default() += 1;
            }
        }
    }
    let mut pairs: Vec<((usize, i64), usize)> = shared.into_iter().collect();
    pairs
        .sort_by(|((ai, aid), an), ((bi, bid), bn)| bn.cmp(an).then(ai.cmp(bi)).then(aid.cmp(bid)));
    let mut kept: HashMap<usize, i64> = HashMap::new();
    let mut used = std::collections::HashSet::new();
    for ((i, id), _) in pairs {
        if !kept.contains_key(&i) && used.insert(id) {
            kept.insert(i, id);
        }
    }
    kept
}

fn old_ids(tx: &rusqlite::Transaction) -> Result<OldIds, DbError> {
    let album = tx
        .prepare("SELECT id, album_id FROM library.track WHERE album_id IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let artist = tx
        .prepare("SELECT name, id FROM library.artist")?
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?.to_lowercase(), r.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok((album, artist))
}

/// Deletes the files of folders that aren't picked. Removing a folder deletes its rows, but
/// the library commits without waiting on the disk (db.rs) while the folder list does, so a
/// power cut can bring them back, and no scan would ever drop them again.
fn forget_unpicked(tx: &rusqlite::Transaction) -> Result<(), DbError> {
    for table in ["track", "unreadable", "image", "lyrics_file"] {
        tx.execute(
            &format!(
                "DELETE FROM library.{table} WHERE folder NOT IN (SELECT doc_id FROM main.folder)"
            ),
            [],
        )?;
    }
    Ok(())
}

/// Every track's id, directory and tags, in folder and path order.
pub(crate) fn load(tx: &rusqlite::Connection) -> Result<Vec<TrackTags>, DbError> {
    let mut by_id: HashMap<i64, TrackTags> = HashMap::new();
    let mut ids = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT t.id, t.folder, t.rel_path, g.field, g.value
         FROM library.track t LEFT JOIN library.tag g ON g.track_id = t.id
         ORDER BY t.folder, t.rel_path, g.field, g.ord",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let t = by_id.entry(id).or_insert_with(|| {
            ids.push(id);
            TrackTags {
                id,
                ..TrackTags::default()
            }
        });
        if t.dir.is_empty() {
            let folder: String = r.get(1)?;
            let path: String = r.get(2)?;
            let parent = path.rsplit_once('/').map_or("", |(d, _)| d);
            t.dir = format!("{folder}\u{0}{parent}");
        }
        if let (Some(field), Some(value)) = (
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
        ) {
            t.tags.push((field, value));
        }
    }
    Ok(ids.into_iter().filter_map(|id| by_id.remove(&id)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    fn t(id: i64, dir: &str, tags: &[(&str, &str)]) -> TrackTags {
        TrackTags {
            id,
            dir: dir.to_owned(),
            tags: tags
                .iter()
                .map(|(f, v)| ((*f).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    fn ids(a: &Album) -> Vec<i64> {
        a.tracks.iter().map(|(id, _, _)| *id).collect()
    }

    const REC: (&str, &str) = ("ALBUM", "Record");
    const BAND: (&str, &str) = ("ALBUMARTIST", "Band");

    #[test]
    fn groups_by_title_and_album_artist_ignoring_case() {
        let albums = group(&[
            t(1, "a", &[REC, BAND, ("TRACKNUMBER", "2")]),
            t(
                2,
                "a",
                &[
                    ("ALBUM", "RECORD"),
                    ("ALBUMARTIST", "band"),
                    ("TRACKNUMBER", "1/9"),
                ],
            ),
            t(3, "a", &[REC, ("ALBUMARTIST", "Other")]),
        ]);
        assert_eq!(albums.len(), 2);
        assert_eq!(ids(&albums[0]), [2, 1]);
        // Track 1 spells it.
        assert_eq!(albums[0].title, "RECORD");
        assert_eq!(albums[0].artist, "band");
        assert_eq!(ids(&albums[1]), [3]);
    }

    #[test]
    fn falls_back_to_the_artist() {
        let albums = group(&[
            t(1, "a", &[REC, ("ARTIST", "Band")]),
            t(2, "b", &[REC, ("ARTIST", "Band"), ("TRACKNUMBER", "2")]),
            t(3, "a", &[REC, ("ARTIST", "Else")]),
        ]);
        assert_eq!(
            albums.iter().map(ids).collect::<Vec<_>>(),
            // Unnumbered tracks come after numbered ones.
            [vec![2, 1], vec![3]]
        );
        assert_eq!(albums[0].artists[0].name, "Band");
    }

    #[test]
    fn a_release_id_decides_whatever_the_title_or_year() {
        let id = ("MUSICBRAINZ_ALBUMID", "0B0B");
        let albums = group(&[
            t(
                1,
                "a",
                &[REC, BAND, id, ("DATE", "1999"), ("TRACKNUMBER", "1")],
            ),
            t(
                2,
                "b",
                &[
                    ("ALBUM", "Record (Deluxe)"),
                    BAND,
                    ("MUSICBRAINZ_ALBUMID", "0b0b"),
                    ("DATE", "2001"),
                    ("TRACKNUMBER", "2"),
                ],
            ),
        ]);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].mb_release_id.as_deref(), Some("0B0B"));
    }

    #[test]
    fn different_years_are_different_editions() {
        let albums = group(&[
            t(1, "a", &[REC, BAND, ("DATE", "1973"), ("TRACKNUMBER", "1")]),
            t(
                2,
                "a",
                &[REC, BAND, ("DATE", "2011-05-02"), ("TRACKNUMBER", "2")],
            ),
        ]);
        assert_eq!(albums.len(), 2);
    }

    #[test]
    fn a_missing_year_doesnt_split_an_album() {
        let albums = group(&[
            t(1, "a", &[REC, BAND, ("DATE", "2013"), ("TRACKNUMBER", "2")]),
            t(2, "a", &[REC, BAND, ("TRACKNUMBER", "1")]),
            t(3, "b", &[REC, BAND, ("DATE", "2020"), ("TRACKNUMBER", "1")]),
        ]);
        assert_eq!(
            albums.iter().map(ids).collect::<Vec<_>>(),
            [vec![2, 1], vec![3]]
        );
    }

    #[test]
    fn folders_split_only_on_colliding_numbers() {
        let albums = group(&[
            // Two discs in two folders: one album, disc 1 first.
            t(
                1,
                "x/CD2",
                &[REC, BAND, ("DISCNUMBER", "2"), ("TRACKNUMBER", "1")],
            ),
            t(
                2,
                "x/CD1",
                &[REC, BAND, ("DISCNUMBER", "1/2"), ("TRACKNUMBER", "1")],
            ),
            // The same album again elsewhere: a second edition.
            t(
                3,
                "y",
                &[REC, BAND, ("DISCNUMBER", "1"), ("TRACKNUMBER", "1")],
            ),
            // Untagged numbers never collide.
            t(4, "z", &[REC, BAND]),
        ]);
        assert_eq!(
            albums.iter().map(ids).collect::<Vec<_>>(),
            // Disc 1 (an untagged disc counts as 1), then disc 2.
            [vec![2, 4, 1], vec![3]]
        );
        assert_eq!(albums[0].tracks[0], (2, 1, Some(1)));
        assert_eq!(albums[0].tracks[2], (1, 2, Some(1)));
    }

    #[test]
    fn duplicates_in_one_folder_stay_together() {
        let albums = group(&[
            t(1, "a", &[REC, BAND, ("TRACKNUMBER", "1")]),
            t(2, "a", &[REC, BAND, ("TRACKNUMBER", "1")]),
        ]);
        assert_eq!(albums.len(), 1);
    }

    #[test]
    fn compilations_have_no_album_artist() {
        let albums = group(&[
            t(
                1,
                "a",
                &[
                    ("ALBUM", "Hits"),
                    ("ALBUMARTIST", "Various Artists"),
                    ("ARTIST", "One"),
                ],
            ),
            t(
                2,
                "b",
                &[("ALBUM", "Mix"), ("ARTIST", "Two"), ("COMPILATION", "1")],
            ),
            t(
                3,
                "c",
                &[("ALBUM", "Solo"), ("ARTIST", "Three"), ("COMPILATION", "0")],
            ),
        ]);
        assert!(albums[0].compilation && albums[0].artists.is_empty());
        assert_eq!(albums[0].artist, "Various Artists");
        assert!(albums[1].compilation && albums[1].artists.is_empty());
        assert!(!albums[2].compilation);
    }

    #[test]
    fn a_flagged_compilation_stays_one_album() {
        let albums = group(&[
            t(
                1,
                "a",
                &[
                    ("ALBUM", "Mix"),
                    ("ARTIST", "A"),
                    ("COMPILATION", "1"),
                    ("TRACKNUMBER", "1"),
                ],
            ),
            t(
                2,
                "a",
                &[
                    ("ALBUM", "Mix"),
                    ("ARTIST", "B"),
                    ("COMPILATION", "1"),
                    ("TRACKNUMBER", "2"),
                ],
            ),
        ]);
        assert_eq!(albums.len(), 1);
        assert!(albums[0].compilation);
    }

    #[test]
    fn year_falls_back_to_the_year_tag() {
        let albums = group(&[
            t(1, "a", &[REC, BAND, ("YEAR", "1999"), ("TRACKNUMBER", "1")]),
            t(2, "b", &[REC, BAND, ("YEAR", "2011"), ("TRACKNUMBER", "1")]),
        ]);
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].sort_date.as_deref(), Some("1999"));
    }

    #[test]
    fn an_artist_fallback_uses_the_artist_sort_tag() {
        let a = &group(&[t(
            1,
            "a",
            &[
                REC,
                ("ARTIST", "Miles Davis"),
                ("ARTISTSORT", "Davis, Miles"),
            ],
        )])[0];
        assert_eq!(a.artists[0].sort_name, "davis, miles");
        assert!(a.artists[0].sort_tagged);
    }

    #[test]
    fn featured_artists_dont_change_the_album_artist() {
        let albums = group(&[
            t(1, "a", &[REC, ("ARTIST", "Band"), ("TRACKNUMBER", "1")]),
            t(
                2,
                "a",
                &[REC, ("ARTIST", "Band feat. Guest"), ("TRACKNUMBER", "2")],
            ),
            t(
                3,
                "a",
                &[REC, ("ARTIST", "band (ft. Other)"), ("TRACKNUMBER", "3")],
            ),
        ]);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].artist, "Band");
        let single = &group(&[t(
            1,
            "a",
            &[("TITLE", "Hit"), ("ALBUMARTIST", "Band featuring Guest")],
        )])[0];
        assert_eq!(single.artists[0].name, "Band");
        assert_eq!(main_artist("Feather [feat. X]"), "Feather");
        assert_eq!(main_artist("Ünïcode feat. X"), "Ünïcode");
        assert_eq!(main_artist("İstanbul FEAT. X"), "İstanbul");
    }

    #[test]
    fn a_track_with_no_album_is_its_own_single() {
        let albums = group(&[
            t(1, "a", &[("TITLE", "Song"), ("ARTIST", "Band")]),
            t(2, "a", &[("TITLE", "Other"), ("ARTIST", "Band")]),
        ]);
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].title, "Song");
        assert_eq!(albums[0].release_type, "single");
    }

    #[test]
    fn sorts_by_original_date_then_date() {
        let a = &group(&[t(
            1,
            "a",
            &[REC, BAND, ("ORIGINALDATE", "1973-03-01"), ("DATE", "2011")],
        )])[0];
        assert_eq!(a.sort_date.as_deref(), Some("1973-03-01"));
        assert_eq!(a.release_date.as_deref(), Some("2011"));
        let b = &group(&[t(1, "a", &[REC, BAND, ("DATE", "2011-05-02T00:00:00")])])[0];
        assert_eq!(b.sort_date.as_deref(), Some("2011-05-02"));
        let c = &group(&[t(1, "a", &[REC, BAND, ("DATE", "unknown")])])[0];
        assert_eq!(c.sort_date, None);
        assert_eq!(date(Some("1999-")), Some("1999".to_owned()));
        assert_eq!(date(Some("99")), None);
    }

    #[test]
    fn release_type_from_its_tag_else_album() {
        let ty = |tags: &[(&str, &str)]| group(&[t(1, "a", tags)])[0].release_type.clone();
        assert_eq!(ty(&[REC, BAND, ("RELEASETYPE", "EP")]), "ep");
        assert_eq!(ty(&[REC, BAND, ("RELEASETYPE", "album; live")]), "live");
        assert_eq!(
            ty(&[REC, BAND, ("RELEASETYPE", "album/compilation")]),
            "compilation"
        );
        assert_eq!(ty(&[REC, BAND, ("RELEASETYPE", "ep; live")]), "ep");
        assert_eq!(
            ty(&[REC, BAND, ("RELEASETYPE", "album; soundtrack")]),
            "album"
        );
        assert_eq!(ty(&[REC, BAND]), "album");
        // Vorbis comments: one value per type.
        assert_eq!(
            ty(&[REC, BAND, ("RELEASETYPE", "album"), ("RELEASETYPE", "live")]),
            "live"
        );
    }

    #[test]
    fn artists_sort_by_tag_or_without_the() {
        let a = &group(&[t(
            1,
            "a",
            &[REC, ("ALBUMARTIST", "The Band"), ("ALBUMARTIST", "Two")],
        )])[0];
        assert_eq!(a.artist, "The Band, Two");
        assert_eq!(
            a.artists,
            [
                Artist {
                    name: "The Band".into(),
                    sort_name: "band".into(),
                    sort_tagged: false,
                },
                Artist {
                    name: "Two".into(),
                    sort_name: "two".into(),
                    sort_tagged: false,
                },
            ]
        );
        let b = &group(&[t(
            1,
            "a",
            &[
                REC,
                ("ALBUMARTIST", "The The"),
                ("ALBUMARTISTSORT", "The The"),
            ],
        )])[0];
        assert_eq!(b.artists[0].sort_name, "the the");
    }

    #[test]
    fn reads_leading_numbers() {
        assert_eq!(number(Some("03")), Some(3));
        assert_eq!(number(Some(" 3/12")), Some(3));
        assert_eq!(number(Some("A1")), None);
        assert_eq!(number(None), None);
    }

    fn store(db: &mut Db, path: &str, ms: u64, tags: &[(&str, &str)]) {
        let track = Track {
            codec: "flac".into(),
            duration_ms: ms,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            tags: tags
                .iter()
                .map(|(f, v)| ((*f).to_owned(), (*v).to_owned()))
                .collect(),
            content_hash: Vec::new(),
            picture: None,
            cover: None,
        };
        let e = Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_track("f", &e, &track).unwrap();
    }

    fn rows(db: &Db, sql: &str) -> Vec<String> {
        let mut stmt = db.conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn albums_and_artists_keep_their_ids_across_a_regroup() {
        let mut db = Db::open_in_memory().unwrap();
        store(
            &mut db,
            "Z/1.flac",
            1,
            &[("ALBUM", "Zed"), ("ALBUMARTIST", "Zee")],
        );
        db.regroup().unwrap();
        let before = rows(
            &db,
            "SELECT a.id || '|' || r.id FROM library.album a
                                JOIN library.album_artist aa ON aa.album_id = a.id
                                JOIN library.artist r ON r.id = aa.artist_id",
        );
        // An album and artist that group first now, then one removed.
        store(
            &mut db,
            "A/1.flac",
            1,
            &[("ALBUM", "Alpha"), ("ALBUMARTIST", "Ace")],
        );
        store(
            &mut db,
            "B/1.flac",
            1,
            &[("ALBUM", "Beta"), ("ALBUMARTIST", "Bee")],
        );
        db.regroup().unwrap();
        let ids = |db: &Db, title: &str| {
            rows(db, &format!("SELECT a.id || '|' || r.id FROM library.album a
                               JOIN library.album_artist aa ON aa.album_id = a.id
                               JOIN library.artist r ON r.id = aa.artist_id WHERE a.title = '{title}'"))
        };
        assert_eq!(ids(&db, "Zed"), before);
        let beta = ids(&db, "Beta");
        db.conn
            .execute("DELETE FROM library.track WHERE rel_path = 'A/1.flac'", [])
            .unwrap();
        db.regroup().unwrap();
        assert_eq!((ids(&db, "Zed"), ids(&db, "Beta")), (before, beta));
    }

    #[test]
    fn regroup_rebuilds_albums_artists_and_track_order() {
        let mut db = Db::open_in_memory().unwrap();
        store(
            &mut db,
            "Band/Record/02.flac",
            100,
            // Listed first, but track 1 spells the album.
            &[
                REC,
                ("ALBUMARTIST", "band"),
                ("TRACKNUMBER", "2"),
                ("DATE", "1999"),
            ],
        );
        store(
            &mut db,
            "Band/Record/01.flac",
            50,
            &[REC, BAND, ("TRACKNUMBER", "1"), ("DATE", "1999")],
        );
        store(
            &mut db,
            "Hits/01.flac",
            10,
            &[("ALBUM", "Hits"), ("ALBUMARTIST", "Various Artists")],
        );
        for _ in 0..2 {
            db.regroup().unwrap();
            assert_eq!(
                rows(
                    &db,
                    "SELECT title || '|' || artist || '|' || compilation || '|' || track_count || '|' || duration_ms FROM library.album ORDER BY title"
                ),
                ["Hits|Various Artists|1|1|10", "Record|Band|0|2|150"]
            );
            assert_eq!(rows(&db, "SELECT name FROM library.artist"), ["Band"]);
            assert_eq!(
                rows(&db, "SELECT t.rel_path FROM library.track t JOIN library.album a ON a.id = t.album_id
                           WHERE a.title = 'Record' ORDER BY t.disc, t.number"),
                ["Band/Record/01.flac", "Band/Record/02.flac"]
            );
        }
        // A later album's sort tag wins over the derived sort name; the same artist is
        // reused whatever the case, spelled as first seen ("Band/Record" before "Band/Zed").
        store(
            &mut db,
            "Band/Zed/01.flac",
            1,
            &[
                ("ALBUM", "Later"),
                ("ALBUMARTIST", "BAND"),
                ("ALBUMARTISTSORT", "Band, The"),
            ],
        );
        db.regroup().unwrap();
        assert_eq!(
            rows(&db, "SELECT name || '|' || sort_name FROM library.artist"),
            ["Band|band, the"]
        );
        assert_eq!(
            rows(&db, "SELECT count(*) || '' FROM library.album_artist"),
            ["2"]
        );
        // A track with an artist but no album is a single, titled by its title; ones with
        // no album and no artist are the unknown album, hidden unless shown.
        store(
            &mut db,
            "solo.flac",
            1,
            &[("ARTIST", "Solo"), ("TITLE", "Demo")],
        );
        store(&mut db, "loose.flac", 1, &[]);
        store(
            &mut db,
            "note.m4a",
            1,
            &[("TITLE", "Voice note"), ("DATE", "2020")],
        );
        store(
            &mut db,
            "clip.m4a",
            1,
            &[("TITLE", "Clip"), ("DATE", "2024")],
        );
        db.regroup().unwrap();
        let unknown = "SELECT title || '|' || track_count FROM library.album
                       WHERE title IN ('', 'Demo') ORDER BY title";
        assert_eq!(rows(&db, unknown), ["Demo|1"]);
        assert_eq!(
            rows(
                &db,
                "SELECT count(*) || '' FROM library.track WHERE album_id IS NULL"
            ),
            ["3"]
        );
        db.set_setting(SHOW_UNKNOWN, "1").unwrap();
        db.regroup().unwrap();
        // One album, whatever their years, of no release type.
        assert_eq!(rows(&db, unknown), ["|3", "Demo|1"]);
        assert_eq!(
            rows(
                &db,
                "SELECT release_type FROM library.album WHERE title = ''"
            ),
            [""]
        );
    }

    /// Groups every audio file under `$GROOVIST_LIBRARY` and prints the albums:
    /// `GROOVIST_LIBRARY=… cargo test -p groovist-core prints_a_real_library -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a music library on disk"]
    fn prints_a_real_library() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let root = std::path::PathBuf::from(std::env::var("GROOVIST_LIBRARY").unwrap());
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut db = Db::open_in_memory().unwrap();
        for p in files {
            let rel = p
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if !crate::scan::is_audio(&rel) {
                continue;
            }
            let track = crate::scan::read(std::fs::File::open(&p).unwrap()).unwrap();
            let e = Entry {
                rel_path: rel,
                size: 1,
                mtime_ms: 1,
            };
            db.picked("f");
            db.store_track("f", &e, &track).unwrap();
        }
        db.regroup().unwrap();
        for row in rows(
            &db,
            "SELECT coalesce(sort_date, 'undated') || '  ' || title || ' — ' || artist || '  [' ||
               release_type || (CASE compilation WHEN 1 THEN ', compilation' ELSE '' END) ||
               '] ' || track_count || ' tracks'
             FROM library.album ORDER BY sort_date IS NULL, sort_date, title",
        ) {
            println!("{row}");
        }
        println!(
            "artists: {:?}",
            rows(&db, "SELECT name FROM library.artist ORDER BY sort_name")
        );
    }
}
