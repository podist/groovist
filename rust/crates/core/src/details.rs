// SPDX-License-Identifier: MIT
//! The details view's file facts (DET-1) and an album's format summary (DET-3).

use rusqlite::OptionalExtension;

use crate::db::{Db, DbError};
use crate::library::title_or_file_name;

/// A track's audio format.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackFormat {
    /// `flac`, `pcm`, `alac`, `mp3`, `aac`, `vorbis`, `opus`, …
    pub codec: Option<String>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
}

/// One file's facts (DET-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackFile {
    pub id: i64,
    pub title: String,
    pub album_id: Option<i64>,
    /// The picked folder's key, and the path inside it.
    pub folder: String,
    pub rel_path: String,
    /// `flac`, `wav`, `aiff`, `mp4`, `mp3`, `adts`, `ogg`: from the extension.
    pub container: Option<String>,
    pub format: TrackFormat,
    /// Whether the codec is lossless; unknown for a codec groovist doesn't name.
    pub lossless: Option<bool>,
    pub channels: Option<u32>,
    /// Average, bits per second.
    pub bitrate: Option<u32>,
    pub duration_ms: u64,
    pub size: u64,
}

/// An album's formats (DET-3): the one most of its tracks share, and every track's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumFormats {
    /// The most common format, and how many tracks have it (the first track's on a tie).
    pub common: TrackFormat,
    pub common_count: u32,
    /// Every track in album order, with its format.
    pub tracks: Vec<(i64, String, TrackFormat)>,
}

impl AlbumFormats {
    /// The tracks whose format isn't the common one.
    pub fn exceptions(&self) -> impl Iterator<Item = &(i64, String, TrackFormat)> {
        self.tracks.iter().filter(|(_, _, f)| *f != self.common)
    }
}

/// The container a file's extension names.
fn container(rel_path: &str) -> Option<&'static str> {
    let ext = rel_path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "flac" => "flac",
        "wav" => "wav",
        "aif" | "aiff" | "aifc" => "aiff",
        "m4a" | "mp4" => "mp4",
        "mp3" => "mp3",
        "aac" => "adts",
        "ogg" | "oga" | "opus" => "ogg",
        _ => return None,
    })
}

fn lossless(codec: Option<&str>) -> Option<bool> {
    match codec? {
        "flac" | "pcm" | "alac" => Some(true),
        "mp3" | "aac" | "vorbis" | "opus" => Some(false),
        _ => None,
    }
}

impl Db {
    /// Track `id`'s file facts; none if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_file(&self, id: i64) -> Result<Option<TrackFile>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT t.folder, t.rel_path, t.size, t.duration_ms, t.codec, t.bit_depth,
                        t.sample_rate, t.channels, t.bitrate, t.album_id,
                        (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                         ORDER BY ord LIMIT 1)
                 FROM library.track t WHERE t.id = ?1",
                [id],
                |r| {
                    let rel_path: String = r.get(1)?;
                    let codec: Option<String> = r.get(4)?;
                    Ok(TrackFile {
                        id,
                        title: title_or_file_name(r.get(10)?, &rel_path),
                        album_id: r.get(9)?,
                        folder: r.get(0)?,
                        container: container(&rel_path).map(str::to_owned),
                        lossless: lossless(codec.as_deref()),
                        format: TrackFormat {
                            codec,
                            bit_depth: r.get(5)?,
                            sample_rate: r.get(6)?,
                        },
                        channels: r.get(7)?,
                        bitrate: r.get(8)?,
                        duration_ms: u64::try_from(r.get::<_, Option<i64>>(3)?.unwrap_or(0))
                            .unwrap_or(0),
                        size: u64::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                        rel_path,
                    })
                },
            )
            .optional()?)
    }

    /// Album `id`'s formats; none if it's gone or has no tracks.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_formats(&self, id: i64) -> Result<Option<AlbumFormats>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.rel_path, t.codec, t.bit_depth, t.sample_rate,
                    (SELECT value FROM library.tag WHERE track_id = t.id AND field = 'TITLE'
                     ORDER BY ord LIMIT 1)
             FROM library.track t WHERE t.album_id = ?1
             ORDER BY coalesce(t.disc, 1), t.number IS NULL, t.number, t.rel_path COLLATE natural_order, t.rel_path",
        )?;
        let tracks = stmt
            .query_map([id], |r| {
                let rel_path: String = r.get(1)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    title_or_file_name(r.get(5)?, &rel_path),
                    TrackFormat {
                        codec: r.get(2)?,
                        bit_depth: r.get(3)?,
                        sample_rate: r.get(4)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        // The most common format; on a tie, the one that comes first.
        let mut best: Option<(&TrackFormat, u32)> = None;
        for (_, _, f) in &tracks {
            let n = u32::try_from(tracks.iter().filter(|(_, _, g)| g == f).count()).unwrap_or(0);
            if best.is_none_or(|(_, m)| n > m) {
                best = Some((f, n));
            }
        }
        let Some((common, common_count)) = best.map(|(f, n)| (f.clone(), n)) else {
            return Ok(None);
        };
        Ok(Some(AlbumFormats {
            common,
            common_count,
            tracks,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    fn track(codec: &str, bits: Option<u8>, rate: u32, title: Option<&str>) -> Track {
        Track {
            codec: codec.into(),
            duration_ms: 61_000,
            sample_rate: Some(rate),
            bit_depth: bits,
            channels: Some(2),
            bitrate: Some(900_000),
            tags: [
                ("ALBUM".to_owned(), "Record".to_owned()),
                ("ALBUMARTIST".to_owned(), "Band".to_owned()),
            ]
            .into_iter()
            .chain(title.map(|t| ("TITLE".to_owned(), t.to_owned())))
            .collect(),
            content_hash: title.unwrap_or("none").as_bytes().to_vec(),
            picture: None,
            cover: None,
        }
    }

    fn store(db: &mut Db, path: &str, t: &Track) {
        let e = Entry {
            rel_path: path.into(),
            size: 1234,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_track("f", &e, t).unwrap();
    }

    fn id_of(db: &Db, path: &str) -> i64 {
        db.conn
            .query_row(
                "SELECT id FROM library.track WHERE rel_path = ?1",
                [path],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn a_files_facts() {
        let mut db = Db::open_in_memory().unwrap();
        store(
            &mut db,
            "Band/01 A.flac",
            &track("flac", Some(24), 96_000, Some("A")),
        );
        store(&mut db, "Band/02 B.M4A", &track("aac", None, 44_100, None));
        let a = db
            .track_file(id_of(&db, "Band/01 A.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(a.title, "A");
        assert_eq!(a.container.as_deref(), Some("flac"));
        assert_eq!(a.lossless, Some(true));
        assert_eq!(
            a.format,
            TrackFormat {
                codec: Some("flac".into()),
                bit_depth: Some(24),
                sample_rate: Some(96_000)
            }
        );
        assert_eq!(
            (a.channels, a.bitrate, a.duration_ms, a.size),
            (Some(2), Some(900_000), 61_000, 1234)
        );
        assert_eq!(
            (a.folder.as_str(), a.rel_path.as_str()),
            ("f", "Band/01 A.flac")
        );
        let b = db.track_file(id_of(&db, "Band/02 B.M4A")).unwrap().unwrap();
        // No title: the file name.
        assert_eq!(b.title, "02 B");
        assert_eq!(b.container.as_deref(), Some("mp4"));
        assert_eq!(b.lossless, Some(false));
        assert_eq!(b.format.bit_depth, None);
        assert_eq!(db.track_file(-1).unwrap(), None);
    }

    #[test]
    fn containers_and_lossless_by_name() {
        for (path, c) in [
            ("a.wav", Some("wav")),
            ("a.aif", Some("aiff")),
            ("a.aifc", Some("aiff")),
            ("a.mp3", Some("mp3")),
            ("a.aac", Some("adts")),
            ("a.opus", Some("ogg")),
            ("a.oga", Some("ogg")),
            ("a.xyz", None),
            ("noext", None),
        ] {
            assert_eq!(container(path), c, "{path}");
        }
        assert_eq!(lossless(Some("pcm")), Some(true));
        assert_eq!(lossless(Some("opus")), Some(false));
        assert_eq!(lossless(Some("dsd")), None);
        assert_eq!(lossless(None), None);
    }

    #[test]
    fn an_album_summarises_its_formats() {
        let mut db = Db::open_in_memory().unwrap();
        store(
            &mut db,
            "r/01.flac",
            &track("flac", Some(16), 44_100, Some("One")),
        );
        store(
            &mut db,
            "r/02.flac",
            &track("flac", Some(24), 96_000, Some("Two")),
        );
        store(
            &mut db,
            "r/03.flac",
            &track("flac", Some(16), 44_100, Some("Three")),
        );
        db.regroup().unwrap();
        let album: i64 = db
            .conn
            .query_row("SELECT album_id FROM library.track LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let f = db.album_formats(album).unwrap().unwrap();
        assert_eq!(f.common.bit_depth, Some(16));
        assert_eq!(f.common_count, 2);
        assert_eq!(f.tracks.len(), 3);
        let odd: Vec<_> = f.exceptions().map(|(_, t, _)| t.as_str()).collect();
        assert_eq!(odd, ["Two"]);
        assert_eq!(db.album_formats(album + 100).unwrap(), None);
    }
}
