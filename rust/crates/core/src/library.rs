// SPDX-License-Identifier: MIT
//! Browsing the library: the album grid's sorts and section headers (BRW-3, BRW-4, design
//! notes "Library pivot").

use std::cmp::Ordering;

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
    /// An album artist's name as tagged.
    Artist(String),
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
fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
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
                    Some((_, name, _)) => Header::Artist(name.clone()),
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
                    a.compilation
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
                    year: date.as_deref().and_then(|d| d.get(..4)?.parse().ok()),
                    cover: r.get(4)?,
                },
                date,
                artist,
                compilation: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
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
                (Header::Artist("Ace".into()), vec!["Undated"]),
                // "The Band" sorts as "band".
                (Header::Artist("The Band".into()), vec!["Beta", "Échos"]),
                (Header::Compilations, vec!["Hits"]),
                (Header::Artist("Zed".into()), vec!["alpha", "1999 Mix"]),
                (Header::UnknownArtist, vec!["“Heroes”"]),
            ]
        );
        let down = db.albums(AlbumSort::Artist, false).unwrap();
        let down = shape(&down);
        assert_eq!(
            down[0],
            (Header::Artist("Zed".into()), vec!["alpha", "1999 Mix"])
        );
    }

    #[test]
    fn an_empty_library_has_no_sections() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.albums(AlbumSort::Year, false).unwrap(), []);
    }
}
