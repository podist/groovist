// SPDX-License-Identifier: MIT
//! Browsing the library: the album grid's sorts and section headers (BRW-3, BRW-4, design
//! notes "Library pivot").

use std::cmp::Ordering;
use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::db::{Db, DbError};

/// How the album grid is sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumSort {
    /// By sort date (LIB-9), headed by year; undated albums last either way.
    Year,
    /// By title, case and accents ignored, headed by first letter.
    Title,
    /// Grouped by first album artist's sort name; within a group, oldest first.
    Artist,
}

/// A section header in the album grid. Text the user reads is Kotlin's to word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Header {
    Year(u32),
    /// Albums with no date (“no year”).
    Undated,
    /// A title's first letter, upper case.
    Letter(String),
    /// Titles starting with a digit or a symbol (“#”).
    Symbol,
    /// An album artist's name as tagged, and the letter its sort name files under for the
    /// jump list (none for `#`).
    Artist(String, Option<String>),
    /// Compilations, which have no album artist (“Various Artists”).
    Compilations,
    /// Albums that aren't compilations but have no artist tag at all (“unknown artist”).
    UnknownArtist,
}

/// An album as a grid tile shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumTile {
    pub id: i64,
    pub title: String,
    /// The album artist(s) as shown.
    pub artist: String,
    pub year: Option<u32>,
    /// The cover's thumbnail hash (see [`crate::art::Art::path`]); none for the placeholder.
    pub cover: Option<Vec<u8>>,
    pub track_count: u32,
    pub duration_ms: u64,
}

/// One header and the albums under it, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub header: Header,
    pub albums: Vec<AlbumTile>,
}

/// An album and what it sorts by.
struct Row {
    tile: AlbumTile,
    /// The full sort date, for order within a year.
    date: Option<String>,
    title_key: String,
    /// First album artist: (id, name, folded sort name); none for a compilation or an
    /// untagged album.
    artist: Option<(i64, String, String)>,
    compilation: bool,
}

/// Lower case without accents: how titles and names compare.
pub(crate) fn fold(text: &str) -> String {
    // Lower case first: lowering some letters adds a mark ("İ" gives "i" and a dot above).
    text.to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}

/// The header a title files under.
fn letter(title_key: &str) -> Header {
    match title_key.trim_start().chars().next() {
        Some(c) if c.is_alphabetic() => Header::Letter(c.to_uppercase().collect()),
        _ => Header::Symbol,
    }
}

/// Undated last, then by date and title.
fn by_date(a: &Row, b: &Row, ascending: bool) -> Ordering {
    match (&a.date, &b.date) {
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (x, y) => {
            let dates = if ascending { x.cmp(y) } else { y.cmp(x) };
            dates.then_with(|| a.title_key.cmp(&b.title_key))
        }
    }
}

impl Db {
    /// Every album in the grid's order, in sections. `ascending` is the arrow: ↑ oldest
    /// first, A to Z; ↓ newest first, Z to A.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn albums(&self, sort: AlbumSort, ascending: bool) -> Result<Vec<Section>, DbError> {
        let mut rows = self.album_rows()?;
        match sort {
            AlbumSort::Year => rows.sort_by(|a, b| by_date(a, b, ascending)),
            AlbumSort::Title => rows.sort_by(|a, b| {
                // Every title under `#` together (symbols sort both before and after
                // letters), then by title.
                let group = |r: &Row| letter(&r.title_key) != Header::Symbol;
                let titles = (group(a), &a.title_key).cmp(&(group(b), &b.title_key));
                let titles = if ascending { titles } else { titles.reverse() };
                titles.then_with(|| by_date(a, b, true))
            }),
            AlbumSort::Artist => rows.sort_by(|a, b| {
                // Compilations sort as "various artists"; untagged albums last either way.
                let key = |r: &Row| match &r.artist {
                    Some((id, _, s)) => (s.clone(), *id),
                    None => ("various artists".to_owned(), -1),
                };
                let unknown = |r: &Row| r.artist.is_none() && !r.compilation;
                let groups = key(a).cmp(&key(b));
                let groups = if ascending { groups } else { groups.reverse() };
                unknown(a)
                    .cmp(&unknown(b))
                    .then(groups)
                    .then_with(|| by_date(a, b, true))
            }),
        }
        let mut sections: Vec<Section> = Vec::new();
        for row in rows {
            let header = match sort {
                AlbumSort::Year => row.tile.year.map_or(Header::Undated, Header::Year),
                AlbumSort::Title => letter(&row.title_key),
                AlbumSort::Artist => match &row.artist {
                    Some((_, name, key)) => Header::Artist(
                        name.clone(),
                        match letter(key) {
                            Header::Letter(l) => Some(l),
                            _ => None,
                        },
                    ),
                    None if row.compilation => Header::Compilations,
                    None => Header::UnknownArtist,
                },
            };
            match sections.last_mut() {
                Some(s) if s.header == header => s.albums.push(row.tile),
                _ => sections.push(Section {
                    header,
                    albums: vec![row.tile],
                }),
            }
        }
        Ok(sections)
    }

    fn album_rows(&self) -> Result<Vec<Row>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.title, a.artist, a.sort_date, a.cover, r.id, r.name, r.sort_name,
                    a.compilation, a.track_count, a.duration_ms
             FROM library.album a
             LEFT JOIN library.album_artist aa ON aa.album_id = a.id AND aa.ord = 0
             LEFT JOIN library.artist r ON r.id = aa.artist_id",
        )?;
        let rows = stmt.query_map([], |r| {
            let title: String = r.get(1)?;
            let date: Option<String> = r.get(3)?;
            let artist_id: Option<i64> = r.get(5)?;
            let artist = match artist_id {
                Some(id) => Some((id, r.get(6)?, fold(&r.get::<_, String>(7)?))),
                None => None,
            };
            Ok(Row {
                title_key: fold(&title),
                tile: AlbumTile {
                    id: r.get(0)?,
                    title,
                    artist: r.get(2)?,
                    year: year_of(date.as_deref()),
                    cover: r.get(4)?,
                    track_count: r.get(9)?,
                    duration_ms: u64::try_from(r.get::<_, i64>(10)?).unwrap_or(0),
                },
                date,
                artist,
                compilation: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// One track on an album page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRow {
    pub id: i64,
    /// The disc (1 when untagged) and the track number, if tagged.
    pub disc: u32,
    pub number: Option<u32>,
    /// TITLE, else the file name without its extension.
    pub title: String,
    /// The track's ARTIST values joined, when they differ from the album's artist.
    pub artist: Option<String>,
    pub duration_ms: u64,
}

/// The audio format the album's tracks share, for the format line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    /// The codec (`flac`, `mp3`, …), if every track has the same one.
    pub codec: Option<String>,
    /// Bit depth and sample rate, each if every track has the same.
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
}

/// An album page (BRW-7, BRW-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumPage {
    pub id: i64,
    pub title: String,
    pub artist: String,
    /// The first album artist, to open from the page; none for a compilation.
    pub artist_id: Option<i64>,
    /// A compilation's artist line reads “Various Artists”, and its tracks keep theirs.
    pub compilation: bool,
    /// The original year (the sort date's) and, for a reissue, this release's year.
    pub year: Option<u32>,
    pub release_year: Option<u32>,
    pub release_type: String,
    pub duration_ms: u64,
    pub cover: Option<Vec<u8>>,
    pub format: Format,
    /// In disc and track order.
    pub tracks: Vec<TrackRow>,
}

/// The year of a date (`1999`, `1999-05-01`).
fn year_of(date: Option<&str>) -> Option<u32> {
    date.and_then(|d| d.get(..4)?.parse().ok())
}

/// A track's title: its TITLE tag, else its file name without the extension.
pub(crate) fn title_or_file_name(title: Option<String>, rel_path: &str) -> String {
    title.unwrap_or_else(|| {
        let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
        file.rsplit_once('.').map_or(file, |(s, _)| s).to_owned()
    })
}

/// The value every item shares, if they all have the same one.
fn shared<T: PartialEq + Clone>(mut items: impl Iterator<Item = Option<T>>) -> Option<T> {
    let first = items.next()??;
    items.all(|x| x.as_ref() == Some(&first)).then_some(first)
}

/// An album's play order, for `ORDER BY` over `library.track t`: by disc, then track
/// number (unnumbered last), then path, numbers in it as numbers (`2 …` before `10 …`).
/// The album page and the queue share it.
pub(crate) const ALBUM_ORDER: &str =
    "coalesce(t.disc, 1), t.number IS NULL, t.number, t.rel_path COLLATE natural_order, t.rel_path";

impl Db {
    /// An album's page, or none if there's no such album (a rescan removed it).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_page(&self, id: i64) -> Result<Option<AlbumPage>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.title, a.artist, a.sort_date, a.release_date, a.release_type,
                    a.duration_ms, a.cover,
                    (SELECT artist_id FROM library.album_artist WHERE album_id = a.id AND ord = 0),
                    a.compilation
             FROM library.album a WHERE a.id = ?1",
        )?;
        let mut rows = stmt.query([id])?;
        let Some(r) = rows.next()? else {
            return Ok(None);
        };
        let sort_date: Option<String> = r.get(2)?;
        let release_date: Option<String> = r.get(3)?;
        let year = year_of(sort_date.as_deref());
        let release_year = year_of(release_date.as_deref()).filter(|y| Some(*y) != year);
        let artist: String = r.get(1)?;
        let mut page = AlbumPage {
            id,
            title: r.get(0)?,
            artist_id: r.get(7)?,
            compilation: r.get(8)?,
            year,
            release_year,
            release_type: r.get(4)?,
            duration_ms: u64::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
            cover: r.get(6)?,
            format: Format {
                codec: None,
                bit_depth: None,
                sample_rate: None,
            },
            tracks: Vec::new(),
            artist,
        };
        let mut formats = Vec::new();
        let mut stmt = self.conn.prepare(
            &("SELECT t.id, t.disc, t.number, t.rel_path, t.duration_ms, t.codec, t.bit_depth,
                    t.sample_rate,
                    (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                     ORDER BY ord LIMIT 1),
                    (SELECT group_concat(value, ', ') FROM
                       (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'ARTIST'
                        ORDER BY ord))
             FROM library.track t WHERE t.album_id = ?1
             ORDER BY "
                .to_owned()
                + ALBUM_ORDER),
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(3)?;
            let artist: Option<String> = r.get(9)?;
            formats.push((
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<u32>>(6)?,
                r.get::<_, Option<u32>>(7)?,
            ));
            page.tracks.push(TrackRow {
                id: r.get(0)?,
                disc: r.get::<_, Option<u32>>(1)?.unwrap_or(1),
                number: r.get(2)?,
                title: title_or_file_name(r.get(8)?, &path),
                artist: artist.filter(|a| page.compilation || fold(a) != fold(&page.artist)),
                duration_ms: u64::try_from(r.get::<_, Option<i64>>(4)?.unwrap_or(0)).unwrap_or(0),
            });
        }
        page.format = Format {
            codec: shared(formats.iter().map(|f| f.0.clone())),
            bit_depth: shared(formats.iter().map(|f| f.1)),
            sample_rate: shared(formats.iter().map(|f| f.2)),
        };
        Ok(Some(page))
    }
}

/// One row of the artists list (BRW-5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistRow {
    pub id: i64,
    pub name: String,
    /// The letter header it files under (as [`Header::Letter`] or [`Header::Symbol`]).
    pub header: Header,
    /// Albums with this album artist.
    pub album_count: u32,
    /// Its `artist` image's thumbnail hash (LIB-12).
    pub image: Option<Vec<u8>>,
    /// Up to four of its covers, newest first, for the mosaic when there's no image.
    pub covers: Vec<Vec<u8>>,
}

/// A section of an artist page: a release type, or the compilations it appears on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReleaseGroup {
    Albums,
    Eps,
    Singles,
    Live,
    Compilations,
    AppearsOn,
}

impl ReleaseGroup {
    fn of(release_type: &str, compilation: bool) -> Self {
        if compilation {
            return Self::Compilations;
        }
        match release_type {
            "ep" => Self::Eps,
            "single" => Self::Singles,
            "live" => Self::Live,
            "compilation" => Self::Compilations,
            // Albums, and the types without a section of their own (broadcast, other…).
            _ => Self::Albums,
        }
    }
}

/// An artist page (BRW-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistPage {
    pub id: i64,
    pub name: String,
    /// Release groups in order, each chronological in the chosen direction.
    pub sections: Vec<(ReleaseGroup, Vec<AlbumTile>)>,
    /// What `about` shows offline: its own albums (not ones it appears on), the first and
    /// last year among them, and their total length.
    pub album_count: u32,
    pub first_year: Option<u32>,
    pub last_year: Option<u32>,
    pub duration_ms: u64,
}

/// An album on an artist page, with what it sorts and groups by.
struct ArtistAlbum {
    row: Row,
    group: ReleaseGroup,
    duration_ms: u64,
}

impl Db {
    /// Every album artist, by sort name (LIB-13), with letter headers.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn artists(&self) -> Result<Vec<ArtistRow>, DbError> {
        let mut covers: HashMap<i64, Vec<Vec<u8>>> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT aa.artist_id, a.cover FROM library.album_artist aa
                 JOIN library.album a ON a.id = aa.album_id
                 WHERE a.cover IS NOT NULL
                 ORDER BY a.sort_date IS NULL, a.sort_date DESC, a.title",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let list = covers.entry(r.get(0)?).or_default();
                let cover: Vec<u8> = r.get(1)?;
                if list.len() < 4 && !list.contains(&cover) {
                    list.push(cover);
                }
            }
        }
        let mut stmt = self.conn.prepare(
            // A local image first, then a photo artist info found (ONL-5).
            "SELECT r.id, r.name, r.sort_name,
                    coalesce(r.image, (SELECT hash FROM library.artist_photo p WHERE p.name = r.name)),
                    (SELECT count(*) FROM library.album_artist WHERE artist_id = r.id)
             FROM library.artist r",
        )?;
        let rows = stmt.query_map([], |r| {
            let id: i64 = r.get(0)?;
            let sort: String = r.get(2)?;
            Ok((
                fold(&sort),
                ArtistRow {
                    id,
                    name: r.get(1)?,
                    header: letter(&fold(&sort)),
                    album_count: r.get(4)?,
                    image: r.get(3)?,
                    covers: Vec::new(),
                },
            ))
        })?;
        let mut artists: Vec<(String, ArtistRow)> = rows.collect::<Result<_, _>>()?;
        // `#` first, then by letter, as in the album grid. The letter comes before the sort
        // name so each letter's artists stay together even where upper-casing moves a letter
        // (`ı` files under I but sorts after z).
        artists.sort_by(|(a, x), (b, y)| {
            let group = |h: &Header| match h {
                Header::Letter(l) => Some(l.clone()),
                _ => None,
            };
            (group(&x.header), a, &x.name).cmp(&(group(&y.header), b, &y.name))
        });
        Ok(artists
            .into_iter()
            .map(|(_, mut row)| {
                row.covers = covers.remove(&row.id).unwrap_or_default();
                row
            })
            .collect())
    }

    /// An artist's page, or none if there's no such artist. `ascending` is the order
    /// toggle: oldest first, else newest first (undated last either way).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn artist_page(&self, id: i64, ascending: bool) -> Result<Option<ArtistPage>, DbError> {
        let Some(row) = self.artists()?.into_iter().find(|a| a.id == id) else {
            return Ok(None);
        };
        let wanted = fold(&row.name);
        let mut albums: Vec<ArtistAlbum> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT a.id, a.title, a.artist, a.sort_date, a.cover, a.release_type,
                        a.compilation, a.duration_ms,
                        EXISTS (SELECT 1 FROM library.album_artist
                                WHERE album_id = a.id AND artist_id = ?1),
                        a.track_count
                 FROM library.album a",
            )?;
            let mut rows = stmt.query([id])?;
            let mut appears = self.conn.prepare(
                "SELECT g.value FROM library.track t JOIN library.tag g ON g.track_id = t.id
                 WHERE t.album_id = ?1 AND g.field = 'ARTIST'",
            )?;
            while let Some(r) = rows.next()? {
                let album_id: i64 = r.get(0)?;
                let own: bool = r.get(8)?;
                let compilation: bool = r.get(6)?;
                let group = if own {
                    ReleaseGroup::of(&r.get::<_, String>(5)?, compilation)
                } else if compilation {
                    // LIB-8: a compilation lists under each of its track artists.
                    let names: Vec<String> = appears
                        .query_map([album_id], |t| t.get(0))?
                        .collect::<Result<_, _>>()?;
                    if !names
                        .iter()
                        .any(|n| fold(crate::group::main_artist(n)) == wanted)
                    {
                        continue;
                    }
                    ReleaseGroup::AppearsOn
                } else {
                    continue;
                };
                let title: String = r.get(1)?;
                let date: Option<String> = r.get(3)?;
                albums.push(ArtistAlbum {
                    row: Row {
                        title_key: fold(&title),
                        tile: AlbumTile {
                            id: album_id,
                            title,
                            artist: r.get(2)?,
                            year: year_of(date.as_deref()),
                            cover: r.get(4)?,
                            track_count: r.get(9)?,
                            duration_ms: u64::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
                        },
                        date,
                        artist: None,
                        compilation,
                    },
                    group,
                    duration_ms: u64::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
                });
            }
        }
        albums.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then_with(|| by_date(&a.row, &b.row, ascending))
        });
        let own: Vec<&ArtistAlbum> = albums
            .iter()
            .filter(|a| a.group != ReleaseGroup::AppearsOn)
            .collect();
        let years: Vec<u32> = own.iter().filter_map(|a| a.row.tile.year).collect();
        let mut page = ArtistPage {
            id,
            album_count: u32::try_from(own.len()).unwrap_or(u32::MAX),
            first_year: years.iter().min().copied(),
            last_year: years.iter().max().copied(),
            duration_ms: own.iter().map(|a| a.duration_ms).sum(),
            name: row.name,
            sections: Vec::new(),
        };
        for a in albums {
            match page.sections.last_mut() {
                Some((g, list)) if *g == a.group => list.push(a.row.tile),
                _ => page.sections.push((a.group, vec![a.row.tile])),
            }
        }
        Ok(Some(page))
    }
}

/// A track found by search: tapping it opens its album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackHit {
    pub id: i64,
    pub title: String,
    /// The track's artists, else its album's.
    pub artist: String,
    pub album_id: i64,
    pub album_title: String,
    pub cover: Option<Vec<u8>>,
}

/// What a search finds, each group best first (BRW-11).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchResults {
    pub albums: Vec<AlbumTile>,
    pub artists: Vec<ArtistRow>,
    pub tracks: Vec<TrackHit>,
}

/// What “play X” plays (AUT-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    /// No X: the library's albums, shuffled.
    Library,
    Album(i64),
    /// An artist's albums, shuffled.
    Artist(i64),
    /// A song's album, from that song.
    Track {
        album: i64,
        track: i64,
    },
}

/// The most of each group a search returns.
const SEARCH_LIMIT: usize = 50;

/// One searchable item: its folded text, that text's words, and its sort key.
#[derive(Debug)]
struct Indexed<T> {
    text: String,
    words: Vec<String>,
    key: String,
    item: T,
}

impl<T> Indexed<T> {
    fn new(text: &str, key: String, item: T) -> Self {
        let text = fold(text);
        let words = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
        Self {
            text,
            words,
            key,
            item,
        }
    }

    /// None unless each query word starts a word of the text ("the" finds "Where the Heart
    /// Is", not "Weather"; a word with symbols, "ac/dc", is matched as it is), else whether
    /// the text starts with the whole query (those rank first).
    fn rank(&self, query: &str, words: &[String]) -> Option<bool> {
        words
            .iter()
            .all(|w| {
                if w.chars().all(char::is_alphanumeric) {
                    self.words.iter().any(|s| s.starts_with(w.as_str()))
                } else {
                    self.text.contains(w.as_str())
                }
            })
            .then(|| !self.text.starts_with(query))
    }
}

/// Everything search looks through, folded once: built on the first search after a
/// regroup, dropped by the next regroup (every change to the library ends in one).
#[derive(Debug, Default)]
pub(crate) struct SearchIndex {
    albums: Vec<Indexed<AlbumTile>>,
    artists: Vec<Indexed<ArtistRow>>,
    tracks: Vec<Indexed<TrackHit>>,
}

/// The best [`SEARCH_LIMIT`] entries matching the query: those starting with it first,
/// then by key.
fn best<T: Clone>(entries: &[Indexed<T>], query: &str, words: &[String]) -> Vec<T> {
    let mut hits: Vec<(bool, &Indexed<T>)> = entries
        .iter()
        .filter_map(|e| e.rank(query, words).map(|late| (late, e)))
        .collect();
    hits.sort_by(|a, b| (a.0, &a.1.key).cmp(&(b.0, &b.1.key)));
    hits.into_iter()
        .take(SEARCH_LIMIT)
        .map(|(_, e)| e.item.clone())
        .collect()
}

impl Db {
    /// Albums (by title or artist), album artists and tracks (by title or artist) whose
    /// words start with every word of `query`, case and accents ignored. A blank query finds
    /// nothing.
    ///
    /// # Errors
    /// If SQLite fails building the index.
    pub fn search(&mut self, query: &str) -> Result<SearchResults, DbError> {
        let query = fold(query.trim());
        let words: Vec<String> = query.split_whitespace().map(str::to_owned).collect();
        if words.is_empty() {
            return Ok(SearchResults::default());
        }
        if self.search.is_none() {
            self.search = Some(self.search_index()?);
        }
        let index = self.search.get_or_insert_with(SearchIndex::default);
        Ok(SearchResults {
            albums: best(&index.albums, &query, &words),
            artists: best(&index.artists, &query, &words),
            tracks: best(&index.tracks, &query, &words),
        })
    }

    /// What “play X” plays (AUT-7): an album titled X, else an artist named X, else an album
    /// whose title starts with X's words, else the best artist, else the best album (found by
    /// its artist and title together), else the best song. None if nothing matches.
    ///
    /// # Errors
    /// If SQLite fails building the index.
    pub fn voice(&mut self, query: &str) -> Result<Option<Voice>, DbError> {
        let folded = fold(query.trim());
        if folded.is_empty() {
            return Ok(Some(Voice::Library));
        }
        let found = self.search(query)?;
        let titled = |whole: bool| {
            found.albums.iter().find(|a| {
                let title = fold(&a.title);
                match title.strip_prefix(folded.as_str()) {
                    Some(rest) if whole => rest.is_empty(),
                    // X ends at a word's end: "red" is not "Redemption".
                    Some(rest) => !rest.starts_with(char::is_alphanumeric),
                    None => false,
                }
            })
        };
        let named = found.artists.iter().find(|a| fold(&a.name) == folded);
        Ok(titled(true)
            .map(|a| Voice::Album(a.id))
            .or_else(|| named.map(|a| Voice::Artist(a.id)))
            .or_else(|| titled(false).map(|a| Voice::Album(a.id)))
            .or_else(|| found.artists.first().map(|a| Voice::Artist(a.id)))
            .or_else(|| found.albums.first().map(|a| Voice::Album(a.id)))
            .or_else(|| {
                found.tracks.first().map(|t| Voice::Track {
                    album: t.album_id,
                    track: t.id,
                })
            }))
    }

    fn search_index(&self) -> Result<SearchIndex, DbError> {
        let albums = self
            .album_rows()?
            .into_iter()
            .map(|r| {
                Indexed::new(
                    &format!("{} {}", r.tile.title, r.tile.artist),
                    r.title_key,
                    r.tile,
                )
            })
            .collect();
        let artists = self
            .artists()?
            .into_iter()
            .map(|a| {
                let name = a.name.clone();
                Indexed::new(&name, fold(&name), a)
            })
            .collect();
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.rel_path, a.id, a.title, a.artist, a.cover,
                    (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                     ORDER BY ord LIMIT 1),
                    (SELECT group_concat(value, ', ') FROM
                       (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'ARTIST'
                        ORDER BY ord))
             FROM library.track t JOIN library.album a ON a.id = t.album_id",
        )?;
        let mut rows = stmt.query([])?;
        let mut tracks = Vec::new();
        while let Some(r) = rows.next()? {
            let path: String = r.get(1)?;
            let title = r.get::<_, Option<String>>(6)?.unwrap_or_else(|| {
                let file = path.rsplit('/').next().unwrap_or(&path);
                file.rsplit_once('.').map_or(file, |(s, _)| s).to_owned()
            });
            let artist = r
                .get::<_, Option<String>>(7)?
                .unwrap_or(r.get::<_, String>(4)?);
            tracks.push(Indexed::new(
                &format!("{title} {artist}"),
                fold(&title),
                TrackHit {
                    id: r.get(0)?,
                    title,
                    artist,
                    album_id: r.get(2)?,
                    album_title: r.get(3)?,
                    cover: r.get(5)?,
                },
            ));
        }
        Ok(SearchIndex {
            albums,
            artists,
            tracks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    /// Stores a one-track album.
    fn album(db: &mut Db, path: &str, tags: &[(&str, &str)]) {
        let t = Track {
            codec: "flac".into(),
            duration_ms: 1,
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
        db.store_track("f", &e, &t).unwrap();
    }

    fn library() -> Db {
        let mut db = Db::open_in_memory().unwrap();
        let a = |db: &mut Db, p, title, artist, date| {
            album(
                db,
                p,
                &[("ALBUM", title), ("ALBUMARTIST", artist), ("DATE", date)],
            );
        };
        a(&mut db, "1.flac", "Échos", "The Band", "2001-05-01");
        a(&mut db, "2.flac", "alpha", "Zed", "2001-01-01");
        a(&mut db, "3.flac", "Beta", "The Band", "1999");
        a(&mut db, "4.flac", "1999 Mix", "Zed", "2010");
        album(
            &mut db,
            "7.flac",
            &[("ALBUM", "“Heroes”"), ("DATE", "1977")],
        );
        album(
            &mut db,
            "5.flac",
            &[("ALBUM", "Undated"), ("ALBUMARTIST", "Ace")],
        );
        album(
            &mut db,
            "6.flac",
            &[
                ("ALBUM", "Hits"),
                ("COMPILATION", "1"),
                ("ALBUMARTIST", "Various Artists"),
                ("DATE", "1995"),
            ],
        );
        db.regroup().unwrap();
        db
    }

    /// Each section's header and titles.
    fn shape(sections: &[Section]) -> Vec<(Header, Vec<&str>)> {
        sections
            .iter()
            .map(|s| {
                (
                    s.header.clone(),
                    s.albums.iter().map(|a| a.title.as_str()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn year_sorts_newest_first_with_undated_last() {
        let db = library();
        assert_eq!(
            shape(&db.albums(AlbumSort::Year, false).unwrap()),
            [
                (Header::Year(2010), vec!["1999 Mix"]),
                (Header::Year(2001), vec!["Échos", "alpha"]),
                (Header::Year(1999), vec!["Beta"]),
                (Header::Year(1995), vec!["Hits"]),
                (Header::Year(1977), vec!["“Heroes”"]),
                (Header::Undated, vec!["Undated"]),
            ]
        );
        let up = db.albums(AlbumSort::Year, true).unwrap();
        assert_eq!(up[0].header, Header::Year(1977));
        assert_eq!(shape(&up)[3], (Header::Year(2001), vec!["alpha", "Échos"]));
        assert_eq!(up.last().unwrap().header, Header::Undated);
        assert_eq!(up[1].albums[0].year, Some(1995));
    }

    #[test]
    fn title_sorts_ignoring_case_and_accents() {
        let db = library();
        assert_eq!(
            shape(&db.albums(AlbumSort::Title, true).unwrap()),
            [
                (Header::Symbol, vec!["1999 Mix", "“Heroes”"]),
                (Header::Letter("A".into()), vec!["alpha"]),
                (Header::Letter("B".into()), vec!["Beta"]),
                (Header::Letter("E".into()), vec!["Échos"]),
                (Header::Letter("H".into()), vec!["Hits"]),
                (Header::Letter("U".into()), vec!["Undated"]),
            ]
        );
        let down = db.albums(AlbumSort::Title, false).unwrap();
        assert_eq!(down[0].header, Header::Letter("U".into()));
        assert_eq!(down.last().unwrap().header, Header::Symbol);
    }

    #[test]
    fn artist_groups_by_sort_name_oldest_first_within() {
        let db = library();
        assert_eq!(
            shape(&db.albums(AlbumSort::Artist, true).unwrap()),
            [
                (
                    Header::Artist("Ace".into(), Some("A".into())),
                    vec!["Undated"]
                ),
                // "The Band" sorts as "band".
                (
                    Header::Artist("The Band".into(), Some("B".into())),
                    vec!["Beta", "Échos"]
                ),
                (Header::Compilations, vec!["Hits"]),
                (
                    Header::Artist("Zed".into(), Some("Z".into())),
                    vec!["alpha", "1999 Mix"]
                ),
                (Header::UnknownArtist, vec!["“Heroes”"]),
            ]
        );
        let down = db.albums(AlbumSort::Artist, false).unwrap();
        let down = shape(&down);
        assert_eq!(
            down[0],
            (
                Header::Artist("Zed".into(), Some("Z".into())),
                vec!["alpha", "1999 Mix"]
            )
        );
    }

    #[test]
    fn an_album_page_has_its_tracks_in_order_and_a_shared_format() {
        let mut db = Db::open_in_memory().unwrap();
        let t = |db: &mut Db, path: &str, extra: &[(&str, &str)]| {
            let mut tags = vec![
                ("ALBUM", "Live"),
                ("ALBUMARTIST", "Band"),
                ("DATE", "2011"),
                ("ORIGINALDATE", "1973"),
            ];
            tags.extend_from_slice(extra);
            album(db, path, &tags);
        };
        t(
            &mut db,
            "a/2-01 x.flac",
            &[
                ("DISCNUMBER", "2"),
                ("TRACKNUMBER", "1"),
                ("TITLE", "Encore"),
            ],
        );
        t(
            &mut db,
            "a/1-02.flac",
            &[
                ("TRACKNUMBER", "2"),
                ("ARTIST", "band"),
                ("TITLE", "Second"),
            ],
        );
        t(
            &mut db,
            "a/1-01 Opener.flac",
            &[
                ("TRACKNUMBER", "1"),
                ("ARTIST", "Band"),
                ("ARTIST", "Guest"),
            ],
        );
        db.regroup().unwrap();
        let id = db.albums(AlbumSort::Year, true).unwrap()[0].albums[0].id;
        let page = db.album_page(id).unwrap().unwrap();
        assert_eq!(
            (page.title.as_str(), page.artist.as_str()),
            ("Live", "Band")
        );
        assert!(page.artist_id.is_some());
        assert_eq!((page.year, page.release_year), (Some(1973), Some(2011)));
        assert_eq!(page.duration_ms, 3);
        let rows: Vec<(u32, Option<u32>, &str, Option<&str>)> = page
            .tracks
            .iter()
            .map(|t| (t.disc, t.number, t.title.as_str(), t.artist.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                (1, Some(1), "1-01 Opener", Some("Band, Guest")),
                (1, Some(2), "Second", None),
                (2, Some(1), "Encore", None),
            ]
        );
        assert_eq!(
            page.format,
            Format {
                codec: Some("flac".into()),
                bit_depth: None,
                sample_rate: None
            }
        );
        assert!(!page.compilation);
        assert_eq!(db.album_page(id + 100).unwrap(), None);
    }

    #[test]
    fn a_compilation_page_keeps_every_track_artist() {
        let mut db = Db::open_in_memory().unwrap();
        album(
            &mut db,
            "1.flac",
            &[("ALBUM", "Hits"), ("COMPILATION", "1"), ("ARTIST", "Band")],
        );
        db.regroup().unwrap();
        let id = db.albums(AlbumSort::Year, true).unwrap()[0].albums[0].id;
        let page = db.album_page(id).unwrap().unwrap();
        assert!(page.compilation);
        assert_eq!(page.artist_id, None);
        assert_eq!(page.tracks[0].artist.as_deref(), Some("Band"));
    }

    #[test]
    fn artists_keep_a_letter_together_where_case_moves_it() {
        let mut db = Db::open_in_memory().unwrap();
        for (p, name) in [("1.flac", "Ilhan"), ("2.flac", "Zed"), ("3.flac", "ılık")] {
            album(&mut db, p, &[("ALBUM", p), ("ALBUMARTIST", name)]);
        }
        db.regroup().unwrap();
        let names: Vec<String> = db.artists().unwrap().into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["Ilhan", "ılık", "Zed"]);
    }

    #[test]
    fn search_finds_every_word_across_title_and_artist() {
        let mut db = Db::open_in_memory().unwrap();
        album(
            &mut db,
            "1.flac",
            &[
                ("ALBUM", "Human After All"),
                ("ALBUMARTIST", "Daft Punk"),
                ("TITLE", "Technologic"),
            ],
        );
        album(
            &mut db,
            "2.flac",
            &[
                ("ALBUM", "Alive"),
                ("ALBUMARTIST", "Daft Punk"),
                ("TITLE", "Human"),
            ],
        );
        album(
            &mut db,
            "3.flac",
            &[("ALBUM", "Échos"), ("ALBUMARTIST", "Zed")],
        );
        db.regroup().unwrap();
        let titles =
            |r: &SearchResults| r.albums.iter().map(|a| a.title.clone()).collect::<Vec<_>>();
        // Both words, across the album's title and artist.
        let found = db.search("daft HUMAN").unwrap();
        assert_eq!(titles(&found), ["Human After All"]);
        assert_eq!(
            found
                .tracks
                .iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>(),
            ["Human"]
        );
        assert_eq!(found.tracks[0].album_title, "Alive");
        assert_eq!(found.artists, []);
        // What starts with the query ranks first; accents are ignored.
        assert_eq!(
            titles(&db.search("al").unwrap()),
            ["Alive", "Human After All"]
        );
        assert_eq!(titles(&db.search("echos").unwrap()), ["Échos"]);
        assert_eq!(db.search("punk").unwrap().artists[0].name, "Daft Punk");
        // Words match from their start.
        assert_eq!(titles(&db.search("ter").unwrap()), Vec::<String>::new());
        assert_eq!(titles(&db.search("aft").unwrap()), ["Human After All"]);
        // An untitled track is found by its file name.
        assert_eq!(db.search("3").unwrap().tracks[0].title, "3");
        assert_eq!(db.search("  ").unwrap(), SearchResults::default());
    }

    #[test]
    fn unnumbered_tracks_play_in_their_names_number_order() {
        let mut db = Db::open_in_memory().unwrap();
        for name in ["10. Ten", "2. Two", "1. One"] {
            album(
                &mut db,
                &format!("Band - Record/{name}.mp3"),
                &[("ARTIST", "Band"), ("ALBUM", "Record")],
            );
        }
        db.regroup().unwrap();
        let id = db.albums(AlbumSort::Title, true).unwrap()[0].albums[0].id;
        let page = db.album_page(id).unwrap().unwrap();
        let titles: Vec<&str> = page.tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["1. One", "2. Two", "10. Ten"], "not 1, 10, 2");
    }

    #[test]
    fn files_with_no_tags_are_named_by_their_path() {
        let mut db = Db::open_in_memory().unwrap();
        let dir = "Heaven's Gate - Heaven's Gate 3-16/Heaven's Gate - Heaven's Gate 3-16";
        album(
            &mut db,
            &format!("{dir} - 02 The Tomato Town Massacre.wav"),
            &[],
        );
        album(&mut db, &format!("{dir} - 01 Sonic Drift '02.wav"), &[]);
        album(&mut db, "Messages/20250607_190706.mp3", &[]);
        // Only a track number of its own: it keeps it, and the path gives the rest.
        album(
            &mut db,
            "Band - Record/07 Song.wav",
            &[("TRACKNUMBER", "3")],
        );
        // Its own tags win: nothing is taken from the path.
        album(
            &mut db,
            "Other - Thing - 01 Named.flac",
            &[("TITLE", "Tagged"), ("ARTIST", "Someone")],
        );
        db.regroup().unwrap();
        let sections = db.albums(AlbumSort::Title, true).unwrap();
        let tiles: Vec<(&str, &str, u32)> = sections
            .iter()
            .flat_map(|s| &s.albums)
            .map(|a| (a.title.as_str(), a.artist.as_str(), a.track_count))
            .collect();
        assert_eq!(
            tiles,
            [
                ("Heaven's Gate 3-16", "Heaven's Gate", 2),
                ("Record", "Band", 1),
                ("Tagged", "Someone", 1)
            ]
        );
        let id = sections
            .iter()
            .flat_map(|s| &s.albums)
            .find(|a| a.title == "Heaven's Gate 3-16")
            .unwrap()
            .id;
        let page = db.album_page(id).unwrap().unwrap();
        let numbered: Vec<(Option<u32>, &str)> = page
            .tracks
            .iter()
            .map(|t| (t.number, t.title.as_str()))
            .collect();
        assert_eq!(
            numbered,
            [
                (Some(1), "Sonic Drift '02"),
                (Some(2), "The Tomato Town Massacre")
            ]
        );
        let inferred: i64 = db
            .conn
            .query_row("SELECT count(*) FROM library.tag WHERE inferred", [], |r| {
                r.get(0)
            })
            .unwrap();
        // Title, artist, album and number for each of the two; the third, all but its number.
        assert_eq!(inferred, 11);
        let numbers: Vec<u32> = db
            .conn
            .prepare("SELECT number FROM library.track WHERE rel_path LIKE 'Band - Record/%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(numbers, [3]);
    }

    #[test]
    fn voice_plays_a_named_album_else_an_artist_else_a_song() {
        let mut db = Db::open_in_memory().unwrap();
        album(
            &mut db,
            "1.flac",
            &[
                ("ALBUM", "Blue Hour"),
                ("ALBUMARTIST", "Real Friends"),
                ("TITLE", "Waiting Room"),
            ],
        );
        album(
            &mut db,
            "2.flac",
            &[
                ("ALBUM", "Red"),
                ("ALBUMARTIST", "Blue Band"),
                ("TITLE", "Orange"),
            ],
        );
        db.regroup().unwrap();
        let blue_hour = db.search("blue hour").unwrap().albums[0].id;
        let red = db.search("red").unwrap().albums[0].id;
        let friends = db.search("real friends").unwrap().artists[0].id;
        let blue_band = db.search("blue band").unwrap().artists[0].id;
        assert_eq!(
            db.voice("Blue Hour").unwrap(),
            Some(Voice::Album(blue_hour))
        );
        // An album found only by its artist's name: the artist instead.
        assert_eq!(
            db.voice("real friends").unwrap(),
            Some(Voice::Artist(friends))
        );
        // Words from both: the album.
        assert_eq!(db.voice("red blue band").unwrap(), Some(Voice::Album(red)));
        let orange = db.search("orange").unwrap().tracks[0].id;
        assert_eq!(
            db.voice("orange").unwrap(),
            Some(Voice::Track {
                album: red,
                track: orange
            })
        );
        assert_eq!(db.voice(" ").unwrap(), Some(Voice::Library));
        // The start of a title's words: the album, before an artist only partly named.
        assert_eq!(db.voice("blue").unwrap(), Some(Voice::Album(blue_hour)));
        assert_eq!(
            db.voice("blue band").unwrap(),
            Some(Voice::Artist(blue_band))
        );
        assert_eq!(db.voice("zzz").unwrap(), None);
    }

    #[test]
    fn voice_prefers_an_exact_name_to_a_longer_title() {
        let mut db = Db::open_in_memory().unwrap();
        album(
            &mut db,
            "1.flac",
            &[("ALBUM", "Queen II"), ("ALBUMARTIST", "Queen")],
        );
        album(
            &mut db,
            "2.flac",
            &[("ALBUM", "Redemption"), ("ALBUMARTIST", "Other")],
        );
        album(
            &mut db,
            "3.flac",
            &[("ALBUM", "Red"), ("ALBUMARTIST", "Taylor")],
        );
        db.regroup().unwrap();
        let queen = db.search("queen").unwrap().artists[0].id;
        let red = db.search("red taylor").unwrap().albums[0].id;
        assert_eq!(db.voice("queen").unwrap(), Some(Voice::Artist(queen)));
        assert_eq!(db.voice("Red").unwrap(), Some(Voice::Album(red)));
    }

    #[test]
    fn search_keeps_the_best_few() {
        let entries: Vec<Indexed<usize>> = (0..SEARCH_LIMIT + 5)
            .map(|i| {
                Indexed::new(
                    &format!("{} x", if i % 2 == 0 { "b" } else { "x" }),
                    format!("{i:03}"),
                    i,
                )
            })
            .collect();
        let kept = best(&entries, "x", &["x".to_owned()]);
        assert_eq!(kept.len(), SEARCH_LIMIT);
        // Those starting with the query first.
        assert_eq!(kept[0], 1);
    }

    #[test]
    fn search_folds_a_dotted_capital_i() {
        let mut db = Db::open_in_memory().unwrap();
        album(
            &mut db,
            "1.flac",
            &[("ALBUM", "Record"), ("ALBUMARTIST", "İlhan")],
        );
        db.regroup().unwrap();
        assert_eq!(db.search("ilhan").unwrap().artists[0].name, "İlhan");
    }

    #[test]
    fn a_regroup_refreshes_search() {
        let mut db = Db::open_in_memory().unwrap();
        album(&mut db, "1.flac", &[("ALBUM", "First")]);
        db.regroup().unwrap();
        assert_eq!(db.search("second").unwrap().albums, []);
        album(&mut db, "2.flac", &[("ALBUM", "Second")]);
        db.regroup().unwrap();
        assert_eq!(db.search("second").unwrap().albums[0].title, "Second");
    }

    #[test]
    fn shared_needs_every_value_equal() {
        assert_eq!(shared([Some(1), Some(1)].into_iter()), Some(1));
        assert_eq!(shared([Some(1), Some(2)].into_iter()), None);
        assert_eq!(shared([Some(1), None].into_iter()), None);
        assert_eq!(shared(std::iter::empty::<Option<u8>>()), None);
    }

    #[test]
    fn artists_list_by_sort_name_with_counts_and_letters() {
        let db = library();
        let rows: Vec<(String, Header, u32)> = db
            .artists()
            .unwrap()
            .into_iter()
            .map(|a| (a.name, a.header, a.album_count))
            .collect();
        assert_eq!(
            rows,
            [
                ("Ace".into(), Header::Letter("A".into()), 1),
                ("The Band".into(), Header::Letter("B".into()), 2),
                ("Zed".into(), Header::Letter("Z".into()), 2),
            ]
        );
    }

    #[test]
    fn an_artist_page_groups_releases_and_the_compilations_it_appears_on() {
        let mut db = Db::open_in_memory().unwrap();
        let a = |db: &mut Db, p: &str, extra: &[(&str, &str)]| {
            let mut tags = vec![("ALBUMARTIST", "Band")];
            tags.extend_from_slice(extra);
            album(db, p, &tags);
        };
        a(&mut db, "1.flac", &[("ALBUM", "First"), ("DATE", "2001")]);
        a(&mut db, "2.flac", &[("ALBUM", "Second"), ("DATE", "2005")]);
        a(
            &mut db,
            "3.flac",
            &[("ALBUM", "Small"), ("DATE", "2003"), ("RELEASETYPE", "ep")],
        );
        a(
            &mut db,
            "4.flac",
            &[
                ("ALBUM", "Alive"),
                ("DATE", "2004"),
                ("RELEASETYPE", "album; live"),
            ],
        );
        a(&mut db, "5.flac", &[("ALBUM", "Lost")]);
        album(
            &mut db,
            "6.flac",
            &[
                ("ALBUM", "Hits"),
                ("COMPILATION", "1"),
                ("ARTIST", "band feat. Guest"),
                ("DATE", "1999"),
            ],
        );
        album(
            &mut db,
            "7.flac",
            &[
                ("ALBUM", "Other Hits"),
                ("COMPILATION", "1"),
                ("ARTIST", "Nobody"),
            ],
        );
        db.regroup().unwrap();
        let id = db.artists().unwrap()[0].id;
        let page = db.artist_page(id, true).unwrap().unwrap();
        let shape: Vec<(ReleaseGroup, Vec<&str>)> = page
            .sections
            .iter()
            .map(|(g, l)| (*g, l.iter().map(|t| t.title.as_str()).collect()))
            .collect();
        assert_eq!(
            shape,
            [
                (ReleaseGroup::Albums, vec!["First", "Second", "Lost"]),
                (ReleaseGroup::Eps, vec!["Small"]),
                (ReleaseGroup::Live, vec!["Alive"]),
                (ReleaseGroup::AppearsOn, vec!["Hits"]),
            ]
        );
        assert_eq!(
            (page.album_count, page.first_year, page.last_year),
            (5, Some(2001), Some(2005))
        );
        assert_eq!(page.duration_ms, 5);
        let newest = db.artist_page(id, false).unwrap().unwrap();
        assert_eq!(newest.sections[0].1[0].title, "Second");
        assert_eq!(db.artist_page(id + 100, true).unwrap(), None);
    }

    #[test]
    fn release_groups_follow_type_and_the_compilation_flag() {
        assert_eq!(ReleaseGroup::of("single", false), ReleaseGroup::Singles);
        assert_eq!(
            ReleaseGroup::of("compilation", false),
            ReleaseGroup::Compilations
        );
        assert_eq!(ReleaseGroup::of("album", true), ReleaseGroup::Compilations);
        assert_eq!(ReleaseGroup::of("broadcast", false), ReleaseGroup::Albums);
    }

    #[test]
    fn an_empty_library_has_no_sections() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.albums(AlbumSort::Year, false).unwrap(), []);
    }
}
