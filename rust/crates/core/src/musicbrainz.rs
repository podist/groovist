// SPDX-License-Identifier: MIT
//! `update album info` (MET-6, MET-7): MusicBrainz's answers read, an album's tracks paired
//! with a release's, and the tag edits that make the album match it. Requests are the FFI's.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use rusqlite::params;
use serde::Deserialize;

use crate::db::{Db, DbError};
use crate::group::number;

/// MusicBrainz's Various Artists, whose releases are compilations.
const VARIOUS_ARTISTS: &str = "89ad4ac3-39f7-470e-963a-56509c546377";

/// An answer that isn't what the web service sends.
#[derive(Debug, thiserror::Error)]
#[error("unexpected answer from MusicBrainz: {0}")]
pub struct ParseError(#[from] serde_json::Error);

/// A release a search found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub date: String,
    pub country: String,
    /// Its media's formats, as "2×CD".
    pub format: String,
    pub track_count: u32,
    /// The search's own score, 0 to 100.
    pub score: u8,
}

/// A release, with its tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub id: String,
    pub title: String,
    pub artist: Credit,
    pub date: String,
    pub group_id: String,
    pub original_date: String,
    /// The primary type then the secondary ones, lower case.
    pub types: Vec<String>,
    /// Disc by disc, in order.
    pub discs: Vec<Vec<ReleaseTrack>>,
    /// Whether the Cover Art Archive has its front cover.
    pub front: bool,
}

/// A release's track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseTrack {
    pub id: String,
    pub recording_id: String,
    pub title: String,
    pub artist: Credit,
    pub length_ms: Option<u32>,
}

/// An artist credit, as shown and as sorted, and its artists' IDs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Credit {
    pub name: String,
    pub sort: String,
    pub ids: Vec<String>,
}

#[derive(Deserialize)]
struct SearchJson {
    #[serde(default)]
    releases: Vec<ReleaseJson>,
}

#[derive(Deserialize)]
struct ReleaseJson {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    score: Option<u8>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default, rename = "track-count")]
    track_count: Option<u32>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<CreditJson>,
    #[serde(default, rename = "release-group")]
    release_group: Option<GroupJson>,
    #[serde(default)]
    media: Vec<MediumJson>,
    #[serde(default, rename = "cover-art-archive")]
    cover_art_archive: Option<ArchiveJson>,
}

#[derive(Deserialize)]
struct ArchiveJson {
    #[serde(default)]
    front: bool,
}

#[derive(Deserialize)]
struct CreditJson {
    #[serde(default)]
    name: String,
    #[serde(default)]
    joinphrase: String,
    artist: ArtistJson,
}

#[derive(Deserialize)]
struct ArtistJson {
    id: String,
    #[serde(default, rename = "sort-name")]
    sort_name: String,
}

#[derive(Deserialize)]
struct GroupJson {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "first-release-date")]
    first_release_date: Option<String>,
    #[serde(default, rename = "primary-type")]
    primary_type: Option<String>,
    #[serde(default, rename = "secondary-types")]
    secondary_types: Vec<String>,
}

#[derive(Deserialize)]
struct MediumJson {
    #[serde(default)]
    format: Option<String>,
    #[serde(default, rename = "track-count")]
    track_count: u32,
    #[serde(default)]
    tracks: Vec<TrackJson>,
}

#[derive(Deserialize)]
struct TrackJson {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    length: Option<u32>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<CreditJson>,
    recording: RecordingJson,
}

#[derive(Deserialize)]
struct RecordingJson {
    id: String,
    #[serde(default)]
    length: Option<u32>,
}

fn credit(parts: &[CreditJson]) -> Credit {
    let mut c = Credit::default();
    for p in parts {
        c.name.push_str(&p.name);
        c.name.push_str(&p.joinphrase);
        c.sort.push_str(&p.artist.sort_name);
        c.sort.push_str(&p.joinphrase);
        c.ids.push(p.artist.id.clone());
    }
    c
}

/// `s` percent-encoded for a query string.
pub(crate) fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// `s` as a quoted search phrase.
pub(crate) fn phrase(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The search, at `MusicBrainz` server `host`, for releases called `title` by `artist`
/// (empty: any artist). It sends only those two (PRV-3).
#[must_use]
pub fn search_url(host: &str, artist: &str, title: &str) -> String {
    let mut query = format!("release:{}", phrase(title));
    if !artist.trim().is_empty() {
        let _ = write!(query, " AND artist:{}", phrase(artist));
    }
    format!(
        "https://{host}/ws/2/release/?query={}&limit=25&fmt=json",
        encode(&query)
    )
}

/// Release `id`'s lookup at `MusicBrainz` server `host`, with its tracks, credits and
/// release group.
#[must_use]
pub fn release_url(host: &str, id: &str) -> String {
    format!(
        "https://{host}/ws/2/release/{}?inc=recordings+artist-credits+release-groups&fmt=json",
        encode(id)
    )
}

/// Release `id`'s front cover at the Cover Art Archive, 1200 px on its longest side
/// (ONL-4). It sends only the release ID.
#[must_use]
pub fn front_cover_url(id: &str) -> String {
    format!(
        "https://coverartarchive.org/release/{}/front-1200",
        encode(id)
    )
}

/// A search's releases, best first: those with `track_count` tracks before the rest, then
/// by the search's score.
///
/// # Errors
/// If `body` isn't a search answer.
pub fn candidates(body: &[u8], track_count: u32) -> Result<Vec<Candidate>, ParseError> {
    let json: SearchJson = serde_json::from_slice(body)?;
    let mut out: Vec<Candidate> = json
        .releases
        .into_iter()
        .map(|r| {
            let mut formats: Vec<(String, u32)> = Vec::new();
            for m in &r.media {
                let f = m.format.clone().unwrap_or_default();
                match formats.iter_mut().find(|(g, _)| *g == f) {
                    Some((_, n)) => *n += 1,
                    None => formats.push((f, 1)),
                }
            }
            let format = formats
                .into_iter()
                .filter(|(f, _)| !f.is_empty())
                .map(|(f, n)| if n > 1 { format!("{n}×{f}") } else { f })
                .collect::<Vec<_>>()
                .join(" + ");
            Candidate {
                track_count: r
                    .track_count
                    .unwrap_or_else(|| r.media.iter().map(|m| m.track_count).sum()),
                artist: credit(&r.artist_credit).name,
                id: r.id,
                title: r.title,
                date: r.date.unwrap_or_default(),
                country: r.country.unwrap_or_default(),
                format,
                score: r.score.unwrap_or(0),
            }
        })
        .collect();
    out.sort_by_key(|c| (c.track_count != track_count, std::cmp::Reverse(c.score)));
    Ok(out)
}

/// A release lookup's answer.
///
/// # Errors
/// If `body` isn't one.
pub fn release(body: &[u8]) -> Result<Release, ParseError> {
    let r: ReleaseJson = serde_json::from_slice(body)?;
    let group = r.release_group;
    let mut types = Vec::new();
    if let Some(g) = &group {
        types.extend(g.primary_type.iter().map(|t| t.to_lowercase()));
        types.extend(g.secondary_types.iter().map(|t| t.to_lowercase()));
    }
    Ok(Release {
        front: r.cover_art_archive.is_some_and(|a| a.front),
        artist: credit(&r.artist_credit),
        id: r.id,
        title: r.title,
        date: r.date.unwrap_or_default(),
        group_id: group.as_ref().map_or_else(String::new, |g| g.id.clone()),
        original_date: group.and_then(|g| g.first_release_date).unwrap_or_default(),
        types,
        discs: r
            .media
            .into_iter()
            .map(|m| {
                m.tracks
                    .into_iter()
                    .map(|t| ReleaseTrack {
                        artist: credit(&t.artist_credit),
                        id: t.id,
                        recording_id: t.recording.id,
                        title: t.title,
                        length_ms: t.length.or(t.recording.length),
                    })
                    .collect()
            })
            .collect(),
    })
}

/// The fields whose absence from a track's tags makes its album one `fix all` looks at.
pub const GAP_FIELDS: [&str; 5] = [
    "MUSICBRAINZ_ALBUMID",
    "ALBUMARTIST",
    "DATE",
    "TRACKNUMBER",
    crate::write::COVER,
];

/// An album with a gap a match could fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapAlbum {
    pub id: i64,
    /// One of its tracks, which finds it again once albums regroup.
    pub track: i64,
    pub title: String,
    pub artist: String,
}

/// An album's track as matching sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTrack {
    pub id: i64,
    /// Its path within its folder.
    pub path: String,
    pub disc: u32,
    pub number: u32,
    pub duration_ms: u32,
    /// Every tag field, upper case, values in order.
    pub tags: BTreeMap<String, Vec<String>>,
}

impl LocalTrack {
    fn value(&self, field: &str) -> String {
        self.tags
            .get(field)
            .map_or_else(String::new, |v| v.join("; "))
    }

    /// Its title as matching sees it: its TITLE, else its file name as the library shows
    /// it, less a leading track number (`01 - `, `1. `).
    fn title(&self) -> String {
        let title = crate::library::title_or_file_name(
            self.tags.get("TITLE").and_then(|v| v.first()).cloned(),
            &self.path,
        );
        if self.tags.contains_key("TITLE") {
            return title;
        }
        let rest = title.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() < title.len() {
            rest.trim_start_matches(|c: char| c.is_whitespace() || "-._)".contains(c))
                .to_owned()
        } else {
            title
        }
    }
}

/// The artists to search for an album by, in turn while no release fits: its album
/// artist, then its tracks' most common artist if that's another (an album artist tag can
/// be wrong), then none (the title alone).
#[must_use]
pub fn search_artists(album_artist: &str, tracks: &[LocalTrack]) -> Vec<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in tracks {
        let artist = t.value("ARTIST");
        if !artist.trim().is_empty() {
            *counts.entry(artist).or_default() += 1;
        }
    }
    let mut out = vec![album_artist.to_owned()];
    if let Some((artist, _)) = counts
        .into_iter()
        .max_by_key(|(a, n)| (*n, std::cmp::Reverse(a.clone())))
        && !artist.eq_ignore_ascii_case(album_artist)
    {
        out.push(artist);
    }
    if !album_artist.trim().is_empty() {
        out.push(String::new());
    }
    out
}

/// One field of the album's, now and after the match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub field: String,
    /// What the tracks hold now, if they all hold the same; else `None`.
    pub now: Option<String>,
    pub new: String,
}

/// One track's title and artist, now and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackChange {
    pub track: i64,
    pub disc: u32,
    pub number: u32,
    pub title: (String, String),
    pub artist: (String, String),
    /// How far the release's length is from the file's, if it has one.
    pub off_ms: Option<u32>,
}

/// What a match changes, as the preview shows it, and the edits that make it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub album: Vec<FieldChange>,
    pub tracks: Vec<TrackChange>,
    /// The furthest any track's length is from the release's.
    pub most_off_ms: Option<u32>,
    /// How many tracks' titles are the release's (see [`same_title`]).
    pub titles_matched: u32,
    /// Sure enough to apply unasked (`update all album info`): every title matches, or every
    /// length is within [`SURE_MS`].
    pub sure: bool,
    pub edits: Vec<(Vec<i64>, String, Vec<String>)>,
}

/// The furthest every track's length may be from the release's for a match to be sure on
/// lengths alone.
pub const SURE_MS: u32 = 2000;

/// Whether two track titles name the same song: the same once only letters and digits
/// count (case, spaces and punctuation aside, so "Roller Coaster" is "Rollercoaster"), or
/// a slip apart (one letter in five: "Reckless Abadon" is "Reckless Abandon").
#[must_use]
pub fn same_title(a: &str, b: &str) -> bool {
    let (a, b) = (plain(a), plain(b));
    if a.is_empty() || b.is_empty() {
        return a == b;
    }
    distance(&a, &b) <= a.len().max(b.len()) / 5
}

/// A title with only its letters and digits, lower case, less the word "version" (so
/// "(Instrumental Version)" is "(instrumental)").
fn plain(s: &str) -> Vec<char> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| *word != "version")
        .flat_map(str::chars)
        .collect()
}

/// The fewest single-letter changes that make `a` into `b` (Levenshtein).
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != cb));
            diagonal = above;
        }
    }
    row[b.len()]
}

/// How well tracks in order `mine` fit the release's `theirs`: titles matched, then (less
/// is better) the furthest length off, with an unknown length the worst.
fn fit(
    mine: &[&LocalTrack],
    theirs: &[(u32, u32, &ReleaseTrack)],
) -> (u32, std::cmp::Reverse<u32>) {
    let titles = mine
        .iter()
        .zip(theirs)
        .filter(|(t, (_, _, r))| same_title(&t.title(), &r.title))
        .count();
    let most_off = mine
        .iter()
        .zip(theirs)
        .map(|(t, (_, _, r))| r.length_ms.map_or(u32::MAX, |l| l.abs_diff(t.duration_ms)))
        .max()
        .unwrap_or(u32::MAX);
    (
        u32::try_from(titles).unwrap_or(u32::MAX),
        std::cmp::Reverse(most_off),
    )
}

/// Tracks `mine` in the release's order by title: each of its tracks takes the one with
/// its title (the same first, then a close one), and those left fill the rest in order.
fn by_titles<'a>(
    mine: &[&'a LocalTrack],
    theirs: &[(u32, u32, &ReleaseTrack)],
) -> Vec<&'a LocalTrack> {
    let titles: Vec<String> = mine.iter().map(|t| t.title()).collect();
    let mut taken = vec![false; mine.len()];
    let mut slots: Vec<Option<usize>> = vec![None; theirs.len()];
    for close in [false, true] {
        let same = |a: &str, b: &str| {
            if close {
                same_title(a, b)
            } else {
                plain(a) == plain(b)
            }
        };
        for (slot, (_, _, r)) in slots.iter_mut().zip(theirs) {
            if slot.is_some() {
                continue;
            }
            let found = titles
                .iter()
                .enumerate()
                .find(|&(i, t)| !taken[i] && same(t, &r.title));
            if let Some((i, _)) = found {
                taken[i] = true;
                *slot = Some(i);
            }
        }
    }
    let mut left = (0..mine.len()).filter(|&i| !taken[i]);
    slots
        .into_iter()
        .filter_map(|slot| slot.or_else(|| left.next()))
        .map(|i| mine[i])
        .collect()
}

/// Tracks `mine` in the release's order by length, for files whose titles and numbers
/// are both wrong: the closest pair of lengths first, and so on; those left (a release
/// track with no length) fill the rest in order.
fn by_lengths<'a>(
    mine: &[&'a LocalTrack],
    theirs: &[(u32, u32, &ReleaseTrack)],
) -> Vec<&'a LocalTrack> {
    let mut pairs: Vec<(u32, usize, usize)> = theirs
        .iter()
        .enumerate()
        .filter_map(|(k, (_, _, r))| r.length_ms.map(|l| (k, l)))
        .flat_map(|(k, l)| {
            mine.iter()
                .enumerate()
                .map(move |(i, t)| (l.abs_diff(t.duration_ms), k, i))
        })
        .collect();
    pairs.sort_unstable();
    let mut taken = vec![false; mine.len()];
    let mut slots: Vec<Option<usize>> = vec![None; theirs.len()];
    for (_, k, i) in pairs {
        if slots[k].is_none() && !taken[i] {
            taken[i] = true;
            slots[k] = Some(i);
        }
    }
    let mut left = (0..mine.len()).filter(|&i| !taken[i]);
    slots
        .into_iter()
        .filter_map(|slot| slot.or_else(|| left.next()))
        .map(|i| mine[i])
        .collect()
}

/// `s` as a field's values: none if it's empty.
fn one(s: &str) -> Vec<String> {
    if s.is_empty() {
        Vec::new()
    } else {
        vec![s.to_owned()]
    }
}

/// The fields a match sets on every track (MET-7), with the release's values.
fn album_fields(r: &Release) -> Vec<(&'static str, Vec<String>)> {
    let various = r.artist.ids.iter().any(|id| id == VARIOUS_ARTISTS);
    vec![
        ("ALBUM", one(&r.title)),
        ("ALBUMARTIST", one(&r.artist.name)),
        ("ALBUMARTISTSORT", one(&r.artist.sort)),
        ("DATE", one(&r.date)),
        ("ORIGINALDATE", one(&r.original_date)),
        ("RELEASETYPE", r.types.clone()),
        ("COMPILATION", if various { one("1") } else { Vec::new() }),
        ("MUSICBRAINZ_ALBUMID", one(&r.id)),
        ("MUSICBRAINZ_RELEASEGROUPID", one(&r.group_id)),
        ("MUSICBRAINZ_ALBUMARTISTID", r.artist.ids.clone()),
    ]
}

/// How `tracks` would match `r`: paired in disc and track order, if they're as many.
#[must_use]
pub fn match_release(tracks: &[LocalTrack], r: &Release) -> Option<Match> {
    let theirs: Vec<(u32, u32, &ReleaseTrack)> = r
        .discs
        .iter()
        .zip(1..)
        .flat_map(|(d, disc)| d.iter().zip(1..).map(move |(t, n)| (disc, n, t)))
        .collect();
    if theirs.len() != tracks.len() || tracks.is_empty() {
        return None;
    }
    // In path order, or in disc and track order if every track has its own pair of
    // numbers (not missing, nor starting again on each disc with no disc number):
    // whichever fits the release better, as numbers can be wrong.
    let mut mine: Vec<&LocalTrack> = tracks.iter().collect();
    mine.sort_by(|a, b| crate::health::natural(&a.path, &b.path));
    let mut pairs: Vec<(u32, u32)> = mine.iter().map(|t| (t.disc, t.number)).collect();
    pairs.sort_unstable();
    pairs.dedup();
    if pairs.len() == mine.len() && mine.iter().all(|t| t.number > 0) {
        let mut numbered = mine.clone();
        numbered.sort_by_key(|a| (a.disc, a.number));
        if fit(&numbered, &theirs) >= fit(&mine, &theirs) {
            mine = numbered;
        }
    }
    // Or by title, if that fits better still: numbers and names can disagree with the
    // release's order. Tracks whose titles don't match keep the order chosen so far.
    let titled = by_titles(&mine, &theirs);
    if fit(&titled, &theirs) > fit(&mine, &theirs) {
        mine = titled;
    }
    // Or by length, when titles and numbers are no help: only if that makes every length
    // fit and the order so far doesn't, so near-equal lengths can't swap right numbers.
    let timed = by_lengths(&mine, &theirs);
    let lengths_fit = |o: &[&LocalTrack]| fit(o, &theirs).1.0 <= SURE_MS;
    if lengths_fit(&timed) && !lengths_fit(&mine) && fit(&timed, &theirs).0 >= fit(&mine, &theirs).0
    {
        mine = timed;
    }
    let (titles_matched, _) = fit(&mine, &theirs);
    let ids: Vec<i64> = mine.iter().map(|t| t.id).collect();
    let mut edits = Vec::new();
    let mut album = Vec::new();
    for (field, values) in album_fields(r) {
        let mut now: Vec<String> = mine.iter().map(|t| t.value(field)).collect();
        now.dedup();
        album.push(FieldChange {
            field: field.to_owned(),
            now: (now.len() == 1).then(|| now.remove(0)),
            new: values.join("; "),
        });
        edits.push((ids.clone(), field.to_owned(), values));
    }
    let discs = r.discs.len() > 1;
    let mut changes = Vec::new();
    for (t, &(disc, n, theirs)) in mine.iter().zip(&theirs) {
        let off_ms = theirs.length_ms.map(|l| l.abs_diff(t.duration_ms));
        let per_track = [
            ("TITLE", one(&theirs.title)),
            ("ARTIST", one(&theirs.artist.name)),
            ("ARTISTSORT", one(&theirs.artist.sort)),
            ("TRACKNUMBER", vec![n.to_string()]),
            (
                "DISCNUMBER",
                if discs {
                    vec![disc.to_string()]
                } else {
                    Vec::new()
                },
            ),
            ("MUSICBRAINZ_TRACKID", one(&theirs.recording_id)),
            ("MUSICBRAINZ_RELEASETRACKID", one(&theirs.id)),
            ("MUSICBRAINZ_ARTISTID", theirs.artist.ids.clone()),
        ];
        for (field, values) in per_track {
            edits.push((vec![t.id], field.to_owned(), values));
        }
        changes.push(TrackChange {
            track: t.id,
            disc,
            number: n,
            title: (t.value("TITLE"), theirs.title.clone()),
            artist: (t.value("ARTIST"), theirs.artist.name.clone()),
            off_ms,
        });
    }
    let most_off_ms = changes.iter().filter_map(|c| c.off_ms).max();
    let all_lengths = changes.iter().all(|c| c.off_ms.is_some());
    Some(Match {
        sure: titles_matched as usize == changes.len()
            || (all_lengths && most_off_ms.is_some_and(|ms| ms <= SURE_MS)),
        titles_matched,
        most_off_ms,
        album,
        tracks: changes,
        edits,
    })
}

impl Db {
    /// The albums `fix all` looks at (MET-6): those with a title (to search by) where some
    /// track lacks one of [`GAP_FIELDS`] from its tags (a value from its path doesn't
    /// count), by title.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn albums_with_gaps(&self) -> Result<Vec<GapAlbum>, DbError> {
        let wanted = GAP_FIELDS.map(|f| format!("'{f}'")).join(", ");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT a.id, MIN(t.id), a.title, a.artist FROM library.album a
             JOIN library.track t ON t.album_id = a.id
             WHERE a.title <> ''
             GROUP BY a.id
             HAVING SUM((SELECT COUNT(DISTINCT g.field) FROM library.tag g
                         WHERE g.track_id = t.id AND g.inferred = 0
                           AND g.field IN ({wanted})) < {}) > 0
             ORDER BY a.title COLLATE NOCASE, a.id",
            GAP_FIELDS.len()
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(GapAlbum {
                id: r.get(0)?,
                track: r.get(1)?,
                title: r.get(2)?,
                artist: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Album `album`'s tracks as matching sees them.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn local_tracks(&self, album: i64) -> Result<Vec<LocalTrack>, DbError> {
        let mut tracks: BTreeMap<i64, LocalTrack> = BTreeMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.duration_ms, g.field, g.value, t.rel_path
             FROM library.track t LEFT JOIN library.tag g ON g.track_id = t.id
             WHERE t.album_id = ?1 ORDER BY t.id, g.field, g.ord",
        )?;
        let rows = stmt.query_map(params![album], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (id, duration, field, value, path) = row?;
            let t = tracks.entry(id).or_insert_with(|| LocalTrack {
                id,
                path,
                disc: 1,
                number: 0,
                duration_ms: duration.and_then(|d| u32::try_from(d).ok()).unwrap_or(0),
                tags: BTreeMap::new(),
            });
            if let (Some(field), Some(value)) = (field, value) {
                t.tags.entry(field).or_default().push(value);
            }
        }
        Ok(tracks
            .into_values()
            .map(|mut t| {
                let first = |f: &str| t.tags.get(f).and_then(|v| v.first()).map(String::as_str);
                t.disc = number(first("DISCNUMBER")).unwrap_or(1);
                t.number = number(first("TRACKNUMBER")).unwrap_or(0);
                t
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = r#"{"releases":[
      {"id":"r1","score":100,"title":"Hits","date":"2001-05-01","country":"GB","track-count":3,
       "artist-credit":[{"name":"Band","joinphrase":"","artist":{"id":"a1","sort-name":"Band, The"}}],
       "media":[{"format":"CD","track-count":3}]},
      {"id":"r2","score":100,"title":"Hits","track-count":4,"artist-credit":[],
       "media":[{"format":"CD","track-count":2},{"format":"CD","track-count":2}]},
      {"id":"r3","score":90,"title":"Hits","track-count":3,"artist-credit":[],"media":[]}
    ]}"#;

    const RELEASE: &str = r#"{"id":"r1","title":"Hits","date":"2001-05-01",
      "artist-credit":[{"name":"Band","joinphrase":" & ","artist":{"id":"a1","sort-name":"Band, The"}},
                       {"name":"Singer","joinphrase":"","artist":{"id":"a2","sort-name":"Singer"}}],
      "release-group":{"id":"g1","first-release-date":"1999","primary-type":"Album","secondary-types":["Live"]},
      "cover-art-archive":{"front":true,"count":2},
      "media":[{"track-count":2,"tracks":[
        {"id":"t1","title":"One","length":180000,"artist-credit":[{"name":"Band","joinphrase":"","artist":{"id":"a1","sort-name":"Band, The"}}],"recording":{"id":"c1"}},
        {"id":"t2","title":"Two","artist-credit":[{"name":"Band","joinphrase":"","artist":{"id":"a1","sort-name":"Band, The"}}],"recording":{"id":"c2","length":200000}}]}]}"#;

    #[test]
    fn searches_send_only_the_artist_and_title() {
        assert_eq!(
            search_url("musicbrainz.org", "AC/DC", "Back \"in\" Black"),
            "https://musicbrainz.org/ws/2/release/?query=release%3A%22Back%20%5C%22in%5C%22%20Black%22%20AND%20artist%3A%22AC%2FDC%22&limit=25&fmt=json"
        );
        assert!(!search_url("musicbrainz.org", " ", "X").contains("artist"));
        assert_eq!(
            release_url("musicbrainz.org", "r1"),
            "https://musicbrainz.org/ws/2/release/r1?inc=recordings+artist-credits+release-groups&fmt=json"
        );
    }

    #[test]
    fn candidates_with_the_albums_track_count_come_first() {
        let c = candidates(SEARCH.as_bytes(), 3).unwrap();
        let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["r1", "r3", "r2"]);
        assert_eq!((c[0].artist.as_str(), c[0].format.as_str()), ("Band", "CD"));
        assert_eq!(c[2].format, "2×CD");
        assert!(candidates(b"<html>", 3).is_err());
    }

    #[test]
    fn tracks_with_repeated_numbers_pair_in_path_order() {
        let r = release(RELEASE.as_bytes()).unwrap();
        // Two discs' first tracks, no disc numbers: numbers repeat, so paths decide.
        let mut b = local(1, 1, 200_000, "b");
        b.path = "CD2/01.flac".into();
        let mut a = local(2, 1, 180_000, "a");
        a.path = "CD1/01.flac".into();
        let m = match_release(&[b, a], &r).unwrap();
        assert_eq!(m.tracks[0].track, 2, "CD1 first");
        assert_eq!(m.most_off_ms, Some(0));
    }

    #[test]
    fn wrong_track_numbers_give_way_to_paths_that_fit() {
        let r = release(RELEASE.as_bytes()).unwrap();
        // Tagged the wrong way round: "01" says track 2.
        let mut one = local(1, 2, 180_000, "One");
        one.path = "01 One.flac".into();
        let mut two = local(2, 1, 200_000, "Two");
        two.path = "02 Two.flac".into();
        let m = match_release(&[one, two], &r).unwrap();
        assert_eq!(m.tracks[0].track, 1, "paths fit");
        assert_eq!(
            (m.titles_matched, m.most_off_ms, m.sure),
            (2, Some(0), true)
        );
    }

    #[test]
    fn titles_make_a_match_sure_when_lengths_differ() {
        let r = release(RELEASE.as_bytes()).unwrap();
        // A hidden track makes the second file a minute longer.
        let m = match_release(
            &[local(1, 1, 180_000, "one"), local(2, 2, 260_000, "Two!")],
            &r,
        )
        .unwrap();
        assert_eq!((m.titles_matched, m.sure), (2, true));
        let m = match_release(
            &[local(1, 1, 180_000, "one"), local(2, 2, 260_000, "Other")],
            &r,
        )
        .unwrap();
        assert_eq!((m.titles_matched, m.sure), (1, false));
    }

    #[test]
    fn tracks_pair_by_title_when_their_order_differs_from_the_release() {
        let r = release(RELEASE.as_bytes()).unwrap();
        // Numbered and named the other way round from the release.
        let mut two = local(1, 1, 200_000, "Two");
        two.path = "01 Two.flac".into();
        let mut one = local(2, 2, 180_000, "One");
        one.path = "02 One.flac".into();
        let m = match_release(&[two, one], &r).unwrap();
        assert_eq!(m.tracks[0].track, 2, "One first, as the release has it");
        assert_eq!(
            (m.titles_matched, m.most_off_ms, m.sure),
            (2, Some(0), true)
        );
    }

    #[test]
    fn tracks_with_wrong_titles_and_numbers_pair_by_length() {
        let r = release(RELEASE.as_bytes()).unwrap();
        // Titled and numbered as nothing on the release, in the wrong order.
        let mut a = local(1, 1, 200_500, "Track 1");
        a.path = "a.flac".into();
        let mut b = local(2, 2, 179_000, "Track 2");
        b.path = "b.flac".into();
        let m = match_release(&[a, b], &r).unwrap();
        assert_eq!(m.tracks[0].track, 2, "the 3:00 file is the 3:00 track");
        assert_eq!(
            (m.titles_matched, m.most_off_ms, m.sure),
            (0, Some(1000), true)
        );
    }

    #[test]
    fn lengths_dont_swap_right_numbers_for_a_hair() {
        let r = release(RELEASE.as_bytes()).unwrap();
        // Titles in another script; numbers right; lengths 2.5 s off at most.
        let a = local(1, 1, 182_500, "ワン");
        let b = local(2, 2, 199_000, "ツー");
        let m = match_release(&[a.clone(), b.clone()], &r).unwrap();
        assert_eq!(m.tracks[0].track, 1, "numbers kept");
        assert!(!m.sure);
        // Only when lengths make it fit does their order win.
        let m = match_release(
            &[local(1, 1, 200_000, "ワン"), local(2, 2, 180_000, "ツー")],
            &r,
        )
        .unwrap();
        assert_eq!((m.tracks[0].track, m.sure), (2, true));
    }

    #[test]
    fn a_track_with_no_title_is_matched_by_its_file_name() {
        let r = release(RELEASE.as_bytes()).unwrap();
        let mut one = local(1, 0, 150_000, "x");
        one.tags.remove("TITLE");
        one.path = "Hits/1. One.mp3".into();
        let mut two = local(2, 0, 150_000, "x");
        two.tags.remove("TITLE");
        two.path = "Hits/02 - Two.mp3".into();
        assert_eq!(
            (one.title(), two.title()),
            ("One".to_owned(), "Two".to_owned())
        );
        let m = match_release(&[two, one], &r).unwrap();
        assert_eq!(
            (m.titles_matched, m.sure),
            (2, true),
            "lengths are off, titles aren't"
        );
        assert_eq!(
            m.tracks[0].title.0, "",
            "the preview shows it has no title tag"
        );
    }

    #[test]
    fn a_wrong_album_artist_is_searched_past() {
        let mut t = local(1, 1, 1, "x");
        t.tags
            .insert("ARTIST".into(), vec!["Third Eye Blind".into()]);
        assert_eq!(
            search_artists("Dopamine", &[t.clone()]),
            ["Dopamine", "Third Eye Blind", ""]
        );
        assert_eq!(
            search_artists("third eye blind", &[t]),
            ["third eye blind", ""]
        );
        assert_eq!(search_artists("", &[]), [""]);
    }

    #[test]
    fn titles_match_through_spacing_punctuation_and_slips() {
        assert!(same_title("Rollercoaster", "Roller Coaster"));
        assert!(same_title(
            "Happy Holidays You Bastard",
            "Happy Holidays, You Bastard"
        ));
        assert!(same_title("Reckless Abadon", "Reckless Abandon"));
        assert!(same_title(
            "Don't Tell Me It's Over",
            "Don’t Tell Me It’s Over"
        ));
        assert!(!same_title("Time to Break Up", "What Went Wrong"));
        assert!(!same_title("One", "Two"));
        assert!(!same_title("", "One"));
        assert!(same_title("", "!"));
        assert!(same_title(
            "Tidal (Instrumental Version)",
            "Tidal (instrumental)"
        ));
        assert!(!same_title("Diversion", "Di"), "only the word");
        assert!(!same_title("Conversion", "Con"));
    }

    fn local(id: i64, number: u32, duration_ms: u32, title: &str) -> LocalTrack {
        let mut tags = BTreeMap::new();
        tags.insert("TITLE".to_owned(), vec![title.to_owned()]);
        tags.insert("ALBUM".to_owned(), vec!["hits".to_owned()]);
        LocalTrack {
            id,
            path: format!("{number:02}.flac"),
            disc: 1,
            number,
            duration_ms,
            tags,
        }
    }

    #[test]
    fn tracks_pair_in_order_and_get_every_field() {
        let r = release(RELEASE.as_bytes()).unwrap();
        assert_eq!(r.artist.name, "Band & Singer");
        assert_eq!(r.artist.sort, "Band, The & Singer");
        assert_eq!(r.types, ["album", "live"]);
        assert!(r.front);
        assert_eq!(
            front_cover_url("r1"),
            "https://coverartarchive.org/release/r1/front-1200"
        );
        let tracks = [local(7, 2, 203_000, "two"), local(5, 1, 181_000, "one")];
        let m = match_release(&tracks, &r).unwrap();
        assert_eq!(m.most_off_ms, Some(3000));
        assert_eq!(m.tracks[0].track, 5);
        assert_eq!(m.tracks[0].title, ("one".to_owned(), "One".to_owned()));
        let album = &m.album[0];
        assert_eq!(
            (album.now.as_deref(), album.new.as_str()),
            (Some("hits"), "Hits")
        );
        let field = |track: i64, f: &str| {
            m.edits
                .iter()
                .find(|(ids, field, _)| ids.contains(&track) && field == f)
                .map(|e| e.2.clone())
                .unwrap()
        };
        assert_eq!(field(7, "MUSICBRAINZ_ALBUMARTISTID"), ["a1", "a2"]);
        assert_eq!(field(7, "RELEASETYPE"), ["album", "live"]);
        assert_eq!(field(7, "ORIGINALDATE"), ["1999"]);
        assert_eq!(field(7, "TRACKNUMBER"), ["2"]);
        assert_eq!(field(7, "MUSICBRAINZ_TRACKID"), ["c2"]);
        assert_eq!(field(7, "DISCNUMBER"), Vec::<String>::new(), "one disc");
        assert_eq!(field(7, "COMPILATION"), Vec::<String>::new());
        assert!(
            match_release(&tracks[..1], &r).is_none(),
            "track counts differ"
        );
    }

    #[test]
    fn an_albums_tracks_load_with_their_numbers() {
        use crate::scan::{Entry, Track};
        let mut db = Db::open_in_memory().unwrap();
        db.picked("f");
        for (path, n) in [("A/1.flac", "1/2"), ("A/2.flac", "2")] {
            let track = Track {
                codec: "flac".into(),
                duration_ms: 1000,
                sample_rate: None,
                bit_depth: None,
                channels: None,
                bitrate: None,
                tags: [("ALBUM", "X"), ("ARTIST", "Y"), ("TRACKNUMBER", n)]
                    .map(|(f, v)| (f.to_owned(), v.to_owned()))
                    .to_vec(),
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
        }
        db.regroup().unwrap();
        let album: i64 = db
            .conn
            .query_row("SELECT id FROM library.album WHERE title = 'X'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let tracks = db.local_tracks(album).unwrap();
        let numbers: Vec<u32> = tracks.iter().map(|t| t.number).collect();
        assert_eq!(numbers, [1, 2]);
        assert_eq!(tracks[0].duration_ms, 1000);
        assert_eq!(tracks[0].value("ARTIST"), "Y");
        // Both lack an album ID, album artist, date and cover: the album has gaps.
        let gaps = db.albums_with_gaps().unwrap();
        assert_eq!(gaps.len(), 1);
        assert_eq!((gaps[0].id, gaps[0].title.as_str()), (album, "X"));
        assert_eq!(gaps[0].track, tracks[0].id);
        // Filled in on every track: no gaps left.
        let tx = db.conn.transaction().unwrap();
        for t in &tracks {
            for (f, v) in [
                ("MUSICBRAINZ_ALBUMID", "r"),
                ("ALBUMARTIST", "Y"),
                ("DATE", "2001"),
                (crate::write::COVER, "00"),
            ] {
                tx.execute(
                    "INSERT INTO library.tag (track_id, field, ord, value, inferred)
                     VALUES (?1, ?2, 0, ?3, 0)",
                    params![t.id, f, v],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
        assert_eq!(db.albums_with_gaps().unwrap(), []);
        // A value from its path isn't one from its tags.
        db.conn
            .execute(
                "UPDATE library.tag SET inferred = 1 WHERE field = 'DATE' AND track_id = ?1",
                [tracks[1].id],
            )
            .unwrap();
        assert_eq!(db.albums_with_gaps().unwrap().len(), 1);
    }
}
