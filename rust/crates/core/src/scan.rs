// SPDX-License-Identifier: MIT
//! Scanning a picked folder (LIB-1 to LIB-4, design notes "Scanning").
//!
//! Kotlin lists the folder through Android's storage access framework and opens files; this
//! module does the rest. [`Db::plan_scan`] takes a folder's whole listing, forgets what is
//! gone and returns what must be read: new files, and files whose size or modified time
//! changed (LIB-3), and the folder images artwork uses (LIB-11, LIB-12). [`read`] reads one open file's tags and format with lofty; it touches no
//! database, so files can be read on several threads. [`Db::store_track`] saves the result.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};

use lofty::config::ParseOptions;
use lofty::file::FileType;
use lofty::file::TaggedFile;
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::picture::PictureType;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::TagType;
use rusqlite::{OptionalExtension, params};

use crate::db::{Db, DbError};

/// One file in a folder's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path below the picked folder, `/`-separated: the track's key with the folder
    /// (LIB-4).
    pub rel_path: String,
    pub size: u64,
    /// Last modified, in ms since 1970.
    pub mtime_ms: i64,
}

/// What [`read`] found in one file.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// `flac`, `pcm`, `alac`, `aac`, `mp3`, `vorbis`, `opus`, …
    pub codec: String,
    pub duration_ms: u64,
    pub sample_rate: Option<u32>,
    /// `None` for lossy codecs.
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    /// Average audio bitrate, bits per second.
    pub bitrate: Option<u32>,
    /// Every tag field, upper case, in the file's order; a multi-value field is several
    /// pairs with the same name.
    pub tags: Vec<(String, String)>,
    /// The content hash (LIB-4): core tags, duration and the first audio bytes.
    pub content_hash: Vec<u8>,
    /// The embedded cover as encoded in the file (front cover, else the first picture);
    /// not stored: its thumbnail is.
    pub picture: Option<Vec<u8>>,
    /// The embedded cover's thumbnail hash, once [`crate::art::Art::store`] made it.
    pub cover: Option<Vec<u8>>,
}

/// A file that couldn't be read as audio.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Parse(#[from] lofty::error::FileParseError),
}

impl ReadError {
    /// Whether reading failed for a reason that may pass (an I/O error from the storage, a
    /// card unmounted mid-read), so the file should be tried again on the next scan rather
    /// than remembered as unreadable. A file that ends too early is damaged, not transient.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        let transient = |e: &std::io::Error| e.kind() != std::io::ErrorKind::UnexpectedEof;
        match self {
            Self::Io(e) => transient(e),
            Self::Parse(p) => {
                let mut source = std::error::Error::source(p);
                while let Some(s) = source {
                    if let Some(io) = s.downcast_ref::<std::io::Error>() {
                        return transient(io);
                    }
                    source = s.source();
                }
                false
            }
        }
    }
}

/// The extensions of the formats groovist plays (LIB-2). Everything else in a folder is
/// skipped: cue sheets, logs, playlists, archives, images.
const AUDIO: &[&str] = &[
    "flac", "wav", "aif", "aiff", "aifc", "m4a", "mp3", "aac", "ogg", "oga", "opus",
];

/// The tags that say what a file is: with none of them, its path is asked (LIB-16).
pub(crate) const NAMING: &[&str] = &["TITLE", "ARTIST", "ALBUMARTIST", "ALBUM"];

/// Whether the scanner reads this file, by its extension.
#[must_use]
pub fn is_audio(rel_path: &str) -> bool {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    // Hidden files: macOS's `._` resource forks carry audio extensions but no audio.
    !name.starts_with('.')
        && name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| AUDIO.iter().any(|a| a.eq_ignore_ascii_case(ext)))
}

/// Reads `file`'s tags and format. Embedded pictures are left for the artwork step.
///
/// # Errors
/// If the file isn't audio lofty recognises, or is damaged.
pub fn read(mut file: File) -> Result<Track, ReadError> {
    let (tagged, codec) = match parse(&mut file, true) {
        Ok(parsed) => parsed,
        // lofty fails the whole tag over a picture frame it can't parse: the track still
        // reads without its pictures.
        Err(e) if !e.is_transient() => {
            file.seek(SeekFrom::Start(0))?;
            parse(&mut file, false)?
        }
        Err(e) => return Err(e),
    };
    let p = tagged.properties();
    let tags = tags(&tagged);
    let picture = picture(&tagged);
    let duration_ms = u64::try_from(p.duration().as_millis()).unwrap_or(u64::MAX);
    let content_hash = crate::hash::content_hash(&mut file, &tags, duration_ms)?;
    Ok(Track {
        codec: codec.to_owned(),
        duration_ms,
        sample_rate: p.sample_rate(),
        bit_depth: p.bit_depth(),
        channels: p.channels(),
        bitrate: p.audio_bitrate().map(|kbps| kbps.saturating_mul(1000)),
        tags,
        content_hash,
        picture,
        cover: None,
    })
}

/// Probes and parses `file` with lofty, pictures included or not; returns the codec too.
fn parse(file: &mut File, cover_art: bool) -> Result<(TaggedFile, &'static str), ReadError> {
    let options = ParseOptions::new().read_cover_art(cover_art);
    let probe = Probe::new(BufReader::new(file))
        .options(options)
        .guess_file_type()?;
    Ok(if probe.file_type() == Some(FileType::Mp4) {
        // An MP4 holds AAC or ALAC (or rarer codecs): only its own properties say which.
        let mut reader = probe.into_inner();
        let mp4 = Mp4File::read_from(&mut reader, options)?;
        let codec = match mp4.properties().codec() {
            Some(Mp4Codec::ALAC) => "alac",
            Some(Mp4Codec::FLAC) => "flac",
            Some(Mp4Codec::MP3) => "mp3",
            _ => "aac",
        };
        (TaggedFile::from(mp4), codec)
    } else {
        let tagged = probe.read()?;
        let codec = match tagged.file_type() {
            FileType::Flac => "flac",
            FileType::Wav | FileType::Aiff => "pcm",
            FileType::Mpeg => "mp3",
            FileType::Aac => "aac",
            FileType::Opus => "opus",
            FileType::Vorbis => "vorbis",
            FileType::Ape => "ape",
            FileType::WavPack => "wavpack",
            FileType::Mpc => "mpc",
            FileType::Speex => "speex",
            _ => "other",
        };
        (tagged, codec)
    })
}

/// The file's main tag as (field, value) pairs. Field names are Vorbis comment names
/// (`ALBUMARTIST`, `MUSICBRAINZ_ALBUMID`, …) whatever the format, so an MP3 and a FLAC
/// with the same tags read the same.
fn tags(tagged: &TaggedFile) -> Vec<(String, String)> {
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Vec::new();
    };
    let mut all = fields(tag);
    // ReplayGain from the file's other tags too: mp3gain writes an APE tag beside the
    // ID3v2 one. A field the main tag has wins.
    for other in tagged.tags() {
        for (name, value) in fields(other) {
            if crate::replaygain::is_gain_field(&name) && !all.iter().any(|(n, _)| *n == name) {
                all.push((name, value));
            }
        }
    }
    all
}

/// `tag`'s fields with values, by Vorbis comment name.
fn fields(tag: &lofty::tag::Tag) -> Vec<(String, String)> {
    tag.items()
        .filter_map(|item| {
            let value = item.value().text()?.trim();
            if value.is_empty() {
                return None;
            }
            // lofty's generic tag keeps only the fields it knows.
            let name = item.key().map_key(TagType::VorbisComments)?.to_uppercase();
            Some((name, value.to_owned()))
        })
        .collect()
}

/// The embedded front cover's bytes, else the first picture's, from any tag.
fn picture(tagged: &TaggedFile) -> Option<Vec<u8>> {
    let pictures = || tagged.tags().iter().flat_map(lofty::tag::Tag::pictures);
    pictures()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures().next())
        .map(|p| p.data().to_vec())
}

impl Db {
    /// Records the document IDs of `folder`'s whole listing (path, ID), replacing what was
    /// there: the player opens a track by its ID. Only audio files are kept.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn note_documents(
        &mut self,
        folder: &str,
        docs: &[(String, String)],
    ) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM library.document WHERE folder = ?1", [folder])?;
        {
            let mut insert = tx.prepare(
                "INSERT OR REPLACE INTO library.document (folder, rel_path, doc_id)
                 VALUES (?1, ?2, ?3)",
            )?;
            for (path, id) in docs.iter().filter(|(path, _)| is_audio(path)) {
                insert.execute([folder, path, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Where track `id`'s file is: its folder's key and its document ID. `None` if the
    /// track is gone, or its folder hasn't been listed since the IDs were first kept.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_document(&self, id: i64) -> Result<Option<(String, String)>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT t.folder, d.doc_id FROM library.track t
                 JOIN library.document d ON d.folder = t.folder AND d.rel_path = t.rel_path
                 WHERE t.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Track `id`'s path below its folder; `None` if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_rel_path(&self, id: i64) -> Result<Option<String>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT rel_path FROM library.track WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Takes the whole listing of `folder` (a picked folder's key): forgets the
    /// tracks no longer in it, and returns the audio (and `.lrc`) files to read, new or changed, in
    /// listing order.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn plan_scan(&mut self, folder: &str, entries: &[Entry]) -> Result<Vec<String>, DbError> {
        let tx = self.conn.transaction()?;
        // Size and mtime of what's stored; none for a track whose content hash was cleared
        // (stored before hashes, or by a migration that needs every file read again).
        let mut known: HashMap<String, Option<(i64, i64)>> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT rel_path, size, mtime_ms, content_hash IS NULL
                 FROM library.track WHERE folder = ?1
                 UNION ALL
                 SELECT rel_path, size, mtime_ms, 0 FROM library.unreadable WHERE folder = ?1
                 UNION ALL
                 SELECT rel_path, size, mtime_ms, 0 FROM library.image WHERE folder = ?1
                 UNION ALL
                 SELECT rel_path, size, mtime_ms, 0 FROM library.lyrics_file WHERE folder = ?1",
            )?;
            let rows = stmt.query_map([folder], |r| {
                let unhashed: bool = r.get(3)?;
                Ok((r.get(0)?, (!unhashed).then_some((r.get(1)?, r.get(2)?))))
            })?;
            for row in rows {
                let (path, stamp) = row?;
                known.insert(path, stamp);
            }
        }
        let mut read = Vec::new();
        {
            // Other images are only noted (unread) until an album turns out to need one.
            let mut note = tx.prepare(
                "INSERT INTO library.image (folder, rel_path, size, mtime_ms, hash)
                 VALUES (?1, ?2, ?3, ?4, NULL)
                 ON CONFLICT (folder, rel_path) DO UPDATE SET
                   size = excluded.size, mtime_ms = excluded.mtime_ms, hash = NULL",
            )?;
            let mut readable =
                tx.prepare("DELETE FROM library.unreadable WHERE folder = ?1 AND rel_path = ?2")?;
            for e in entries.iter().filter(|e| {
                is_audio(&e.rel_path)
                    || crate::art::is_image(&e.rel_path)
                    || crate::lyrics::is_lyrics_file(&e.rel_path)
            }) {
                let stamp = (i64::try_from(e.size).unwrap_or(i64::MAX), e.mtime_ms);
                if known.remove(&e.rel_path) == Some(Some(stamp)) {
                    continue;
                }
                if is_audio(&e.rel_path)
                    || crate::art::read_at_once(&e.rel_path)
                    || crate::lyrics::is_lyrics_file(&e.rel_path)
                {
                    read.push(e.rel_path.clone());
                } else {
                    readable.execute([folder, &e.rel_path])?;
                    note.execute(params![folder, e.rel_path, stamp.0, stamp.1])?;
                }
            }
        }
        {
            // What's left in `known` is gone from the folder.
            let mut track =
                tx.prepare("DELETE FROM library.track WHERE folder = ?1 AND rel_path = ?2")?;
            let mut bad =
                tx.prepare("DELETE FROM library.unreadable WHERE folder = ?1 AND rel_path = ?2")?;
            let mut image =
                tx.prepare("DELETE FROM library.image WHERE folder = ?1 AND rel_path = ?2")?;
            let mut lyrics =
                tx.prepare("DELETE FROM library.lyrics_file WHERE folder = ?1 AND rel_path = ?2")?;
            for path in known.keys() {
                track.execute([folder, path])?;
                bad.execute([folder, path])?;
                image.execute([folder, path])?;
                lyrics.execute([folder, path])?;
            }
        }
        tx.commit()?;
        Ok(read)
    }

    /// Saves what [`read`] found in `entry`, replacing what was there.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn store_track(
        &mut self,
        folder: &str,
        entry: &Entry,
        track: &Track,
    ) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM library.unreadable WHERE folder = ?1 AND rel_path = ?2",
            [folder, &entry.rel_path],
        )?;
        let id: i64 = tx.query_row(
            "INSERT INTO library.track
               (folder, rel_path, size, mtime_ms, duration_ms, codec, sample_rate, bit_depth,
                channels, bitrate, content_hash, cover)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT (folder, rel_path) DO UPDATE SET
               size = excluded.size, mtime_ms = excluded.mtime_ms,
               duration_ms = excluded.duration_ms, codec = excluded.codec,
               sample_rate = excluded.sample_rate, bit_depth = excluded.bit_depth,
               channels = excluded.channels, bitrate = excluded.bitrate,
               content_hash = excluded.content_hash, cover = excluded.cover
             RETURNING id",
            params![
                folder,
                entry.rel_path,
                i64::try_from(entry.size).unwrap_or(i64::MAX),
                entry.mtime_ms,
                i64::try_from(track.duration_ms).unwrap_or(i64::MAX),
                track.codec,
                track.sample_rate,
                track.bit_depth,
                track.channels,
                track.bitrate,
                track.content_hash,
                track.cover,
            ],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM library.tag WHERE track_id = ?1", [id])?;
        // Read afresh: the next regroup lays the user's edits over it again.
        tx.execute("DELETE FROM library.file_tag WHERE track_id = ?1", [id])?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO library.tag (track_id, field, ord, value, inferred)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut ords: HashMap<&str, i64> = HashMap::new();
            for (field, value) in &track.tags {
                let ord = ords.entry(field).or_insert(0);
                insert.execute(params![id, field, *ord, value, false])?;
                *ord += 1;
            }
            // The embedded cover, by its hash, as a field: an edit can replace it like any
            // other (MET-6), and art reads it from here.
            if let Some(hash) = &track.cover {
                insert.execute(params![
                    id,
                    crate::write::COVER,
                    0,
                    crate::art::hex(hash),
                    false
                ])?;
            }
            // A file with none of the tags that say what it is: what its path says (LIB-16).
            // Only fields the file lacks: its own TRACKNUMBER or DATE stays.
            if !track.tags.iter().any(|(f, _)| NAMING.contains(&f.as_str())) {
                for (field, value) in crate::from_path::tags(&entry.rel_path) {
                    if !ords.contains_key(field.as_str()) {
                        insert.execute(params![id, field, 0, value, true])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// How many tracks the library holds.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_count(&self) -> Result<u64, DbError> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM library.track", [], |r| r.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Records that `entry` isn't readable audio, so it isn't tried again until it changes.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn store_unreadable(&mut self, folder: &str, entry: &Entry) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM library.track WHERE folder = ?1 AND rel_path = ?2",
            [folder, &entry.rel_path],
        )?;
        tx.execute(
            "DELETE FROM library.image WHERE folder = ?1 AND rel_path = ?2",
            [folder, &entry.rel_path],
        )?;
        tx.execute(
            "DELETE FROM library.lyrics_file WHERE folder = ?1 AND rel_path = ?2",
            [folder, &entry.rel_path],
        )?;
        tx.execute(
            "INSERT INTO library.unreadable (folder, rel_path, size, mtime_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (folder, rel_path) DO UPDATE SET
               size = excluded.size, mtime_ms = excluded.mtime_ms",
            params![
                folder,
                entry.rel_path,
                i64::try_from(entry.size).unwrap_or(i64::MAX),
                entry.mtime_ms
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No paths.
    const NONE: [&str; 0] = [];

    fn data(name: &str) -> File {
        File::open(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data")
                .join(name),
        )
        .unwrap()
    }

    fn tag<'a>(t: &'a Track, field: &str) -> Vec<&'a str> {
        t.tags
            .iter()
            .filter(|(f, _)| f == field)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn entry(rel_path: &str, size: u64, mtime_ms: i64) -> Entry {
        Entry {
            rel_path: rel_path.to_owned(),
            size,
            mtime_ms,
        }
    }

    #[test]
    fn keeps_the_embedded_cover_to_thumbnail() {
        let art = read(data("art.flac")).unwrap();
        let png = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/cover.png"),
        )
        .unwrap();
        assert_eq!(art.picture.as_deref(), Some(&png[..]));
        assert_eq!(art.cover, None);
        assert_eq!(sample().picture, None);
    }

    #[test]
    fn a_bad_picture_frame_loses_the_picture_not_the_track() {
        fn frame(id: [u8; 4], body: &[u8]) -> Vec<u8> {
            let len = u32::try_from(body.len()).unwrap().to_be_bytes();
            [&id[..], &len, &[0, 0], body].concat()
        }
        // ID3v2.3: a title, then a picture whose text encoding (9) doesn't exist.
        let frames = [
            frame(*b"TIT2", b"\0Song"),
            frame(*b"APIC", b"\x09image/png\0\x03\0data"),
        ]
        .concat();
        let size = u32::try_from(frames.len()).unwrap();
        let synchsafe = [3, 2, 1, 0].map(|i| u8::try_from((size >> (7 * i)) & 0x7f).unwrap());
        let mp3 = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mp3.mp3"),
        )
        .unwrap();
        let audio =
            usize::try_from(crate::hash::audio_start(&mut std::io::Cursor::new(&mp3)).unwrap())
                .unwrap();
        let file = [&b"ID3\x03\0\0"[..], &synchsafe, &frames, &mp3[audio..]].concat();
        let path = std::env::temp_dir().join(format!("groovist-badpic-{}.mp3", std::process::id()));
        std::fs::write(&path, file).unwrap();
        // lofty refuses the tag with pictures on…
        assert!(parse(&mut File::open(&path).unwrap(), true).is_err());
        // …so the track is read without them.
        let t = read(File::open(&path).unwrap()).unwrap();
        assert_eq!(t.tags, [("TITLE".to_owned(), "Song".to_owned())]);
        assert_eq!(t.picture, None);
    }

    fn sample() -> Track {
        read(data("flac16.flac")).unwrap()
    }

    fn rows(db: &Db, sql: &str) -> Vec<String> {
        let mut stmt = db.conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn audio_is_chosen_by_extension() {
        for yes in [
            "a.flac",
            "x/y/b.FLAC",
            "c.wav",
            "d.aif",
            "e.aiff",
            "f.m4a",
            "g.mp3",
            "h.aac",
            "i.ogg",
            "j.oga",
            "k.opus",
        ] {
            assert!(is_audio(yes), "{yes}");
        }
        for no in [
            "a.cue",
            "b.log",
            "c.m3u",
            "d.zip",
            "Thumbs.db",
            "cover.jpg",
            "flac",
            "x/._a.flac",
            ".hidden.mp3",
        ] {
            assert!(!is_audio(no), "{no}");
        }
    }

    #[test]
    fn reads_every_format() {
        // (file, codec, rate, bits)
        let cases = [
            ("flac16.flac", "flac", 44_100, Some(16)),
            ("flac24.flac", "flac", 96_000, Some(24)),
            ("wav24.wav", "pcm", 44_100, Some(24)),
            ("aiff16.aiff", "pcm", 44_100, Some(16)),
            ("m4a-alac.m4a", "alac", 44_100, Some(16)),
            ("m4a-aac.m4a", "aac", 44_100, None),
            ("mp3.mp3", "mp3", 44_100, None),
            ("opus.opus", "opus", 48_000, None),
            ("vorbis.ogg", "vorbis", 44_100, None),
        ];
        for (file, codec, rate, bits) in cases {
            let t = read(data(file)).unwrap();
            assert_eq!(t.codec, codec, "{file}");
            assert_eq!(t.sample_rate, Some(rate), "{file}");
            assert_eq!(t.bit_depth, bits, "{file}");
            assert_eq!(t.channels, Some(2), "{file}");
            assert!(
                (200..300).contains(&t.duration_ms),
                "{file}: {}",
                t.duration_ms
            );
            assert_eq!(tag(&t, "TITLE"), ["Song"], "{file}");
            assert_eq!(tag(&t, "ALBUM"), ["Record"], "{file}");
            assert_eq!(tag(&t, "DATE"), ["1999"], "{file}");
        }
    }

    #[test]
    fn reads_an_untagged_file() {
        let t = read(data("adts.aac")).unwrap();
        assert_eq!(t.codec, "aac");
        assert_eq!(t.sample_rate, Some(44_100));
        assert_eq!(t.tags, Vec::<(String, String)>::new());
    }

    #[test]
    fn field_names_are_the_same_across_formats() {
        for file in [
            "flac24.flac",
            "aiff16.aiff",
            "m4a-alac.m4a",
            "mp3.mp3",
            "opus.opus",
        ] {
            let t = read(data(file)).unwrap();
            assert_eq!(tag(&t, "ALBUMARTIST"), ["Band"], "{file}");
            assert_eq!(tag(&t, "TRACKNUMBER"), ["3"], "{file}");
            assert_eq!(tag(&t, "TRACKTOTAL"), ["9"], "{file}");
            assert_eq!(tag(&t, "DISCNUMBER"), ["1"], "{file}");
        }
    }

    #[test]
    fn keeps_multi_value_fields_in_order() {
        let t = sample();
        assert_eq!(tag(&t, "ARTIST"), ["One", "Two"]);
        assert_eq!(
            tag(&t, "MUSICBRAINZ_ALBUMID"),
            ["0b0b0b0b-0000-4000-8000-000000000001"]
        );
    }

    #[test]
    fn rejects_what_isnt_audio() {
        assert!(matches!(
            read(data("broken.flac")),
            Err(ReadError::Parse(_))
        ));
    }

    #[test]
    fn io_errors_are_transient_but_damage_is_not() {
        use std::io::{Error, ErrorKind};
        assert!(ReadError::Io(Error::other("card gone")).is_transient());
        assert!(!ReadError::Io(Error::from(ErrorKind::UnexpectedEof)).is_transient());
        let wrapped = lofty::error::FileParseError::from(Error::other("card gone"));
        assert!(ReadError::Parse(wrapped).is_transient());
        let short = lofty::error::FileParseError::from(Error::from(ErrorKind::UnexpectedEof));
        assert!(!ReadError::Parse(short).is_transient());
        assert!(!read(data("broken.flac")).unwrap_err().is_transient());
        // A directory isn't a file: reading it fails with an I/O error.
        let dir = File::open(env!("CARGO_MANIFEST_DIR")).unwrap();
        assert!(read(dir).unwrap_err().is_transient());
    }

    #[test]
    fn plans_new_changed_and_forgets_gone() {
        let mut db = Db::open_in_memory().unwrap();
        let listing = [
            entry("a/1.flac", 10, 1),
            entry("a/2.mp3", 20, 2),
            entry("a/cover.jpg", 5, 1),
            entry("a/x.cue", 1, 1),
            entry("a/scan.png", 1, 1),
        ];
        // Audio, and the folder images artwork uses.
        assert_eq!(
            db.plan_scan("f", &listing).unwrap(),
            ["a/1.flac", "a/2.mp3", "a/cover.jpg"]
        );
        for e in &listing[..2] {
            db.store_track("f", e, &sample()).unwrap();
        }
        db.store_image("f", &listing[2], &[1; 16]).unwrap();
        // Other images: noted, not read.
        assert_eq!(
            rows(&db, "SELECT rel_path FROM library.image WHERE hash IS NULL"),
            ["a/scan.png"]
        );
        // Unchanged: nothing to read.
        assert_eq!(db.plan_scan("f", &listing).unwrap(), NONE);
        // One changed size, one changed time, one new; 2.mp3 kept.
        let later = [
            entry("a/1.flac", 11, 1),
            entry("a/2.mp3", 20, 2),
            entry("b/3.opus", 1, 1),
        ];
        assert_eq!(db.plan_scan("f", &later).unwrap(), ["a/1.flac", "b/3.opus"]);
        let touched = [entry("a/1.flac", 10, 9), entry("a/2.mp3", 20, 2)];
        assert_eq!(db.plan_scan("f", &touched).unwrap(), ["a/1.flac"]);
        // Stored before content hashes: read again.
        db.conn
            .execute(
                "UPDATE library.track SET content_hash = NULL WHERE rel_path = 'a/2.mp3'",
                [],
            )
            .unwrap();
        assert_eq!(
            db.plan_scan("f", &touched).unwrap(),
            ["a/1.flac", "a/2.mp3"]
        );
        // Gone from the listing: forgotten, with its tags.
        db.plan_scan("f", &[entry("a/2.mp3", 20, 2)]).unwrap();
        assert_eq!(rows(&db, "SELECT rel_path FROM library.track"), ["a/2.mp3"]);
        assert_eq!(db.track_count().unwrap(), 1);
        let tags: i64 = db
            .conn
            .query_row("SELECT count(*) FROM library.tag", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tags, i64::try_from(sample().tags.len()).unwrap());
    }

    #[test]
    fn a_tracks_document_is_from_the_latest_listing() {
        let mut db = Db::open_in_memory().unwrap();
        let docs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(p, d)| ((*p).to_owned(), (*d).to_owned()))
                .collect()
        };
        db.store_track("f", &entry("a/1.flac", 1, 1), &sample())
            .unwrap();
        db.store_track("g", &entry("a/1.flac", 1, 1), &sample())
            .unwrap();
        let id = |folder: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT id FROM library.track WHERE folder = ?1",
                    [folder],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let (f, g) = (id("f"), id("g"));
        // Not listed since the IDs were kept: unknown.
        assert_eq!(db.track_document(f).unwrap(), None);
        db.note_documents(
            "f",
            &docs(&[("a/1.flac", "primary:M/a/1.flac"), ("a/c.jpg", "x")]),
        )
        .unwrap();
        db.note_documents("g", &docs(&[("a/1.flac", "opaque-7")]))
            .unwrap();
        assert_eq!(
            db.track_document(f).unwrap(),
            Some(("f".to_owned(), "primary:M/a/1.flac".to_owned()))
        );
        assert_eq!(
            db.track_document(g).unwrap(),
            Some(("g".to_owned(), "opaque-7".to_owned()))
        );
        // Images aren't kept; a new listing replaces the folder's.
        assert_eq!(
            rows(
                &db,
                "SELECT rel_path FROM library.document WHERE folder = 'f'"
            ),
            ["a/1.flac"]
        );
        db.note_documents("f", &docs(&[("a/1.flac", "moved")]))
            .unwrap();
        assert_eq!(db.track_document(f).unwrap().unwrap().1, "moved");
        db.note_documents("f", &[]).unwrap();
        assert_eq!(db.track_document(f).unwrap(), None);
        assert_eq!(db.track_document(9999).unwrap(), None);
        // Removing the folder forgets them.
        db.remove_folder("g").unwrap();
        assert_eq!(rows(&db, "SELECT rel_path FROM library.document"), NONE);
    }

    #[test]
    fn folders_are_planned_apart() {
        let mut db = Db::open_in_memory().unwrap();
        db.store_track("f", &entry("1.flac", 1, 1), &sample())
            .unwrap();
        // Another folder's listing doesn't forget f's track.
        assert_eq!(
            db.plan_scan("g", &[entry("1.flac", 1, 1)]).unwrap(),
            ["1.flac"]
        );
        assert_eq!(db.plan_scan("f", &[entry("1.flac", 1, 1)]).unwrap(), NONE);
    }

    #[test]
    fn stores_a_track_and_replaces_it() {
        let mut db = Db::open_in_memory().unwrap();
        let e = entry("1.flac", 1, 1);
        db.store_track("f", &e, &sample()).unwrap();
        assert_eq!(
            rows(
                &db,
                "SELECT value FROM library.tag WHERE field = 'ARTIST' ORDER BY ord"
            ),
            ["One", "Two"]
        );
        let mut changed = sample();
        changed.tags = vec![("ARTIST".into(), "Three".into())];
        changed.codec = "mp3".into();
        db.store_track("f", &e, &changed).unwrap();
        assert_eq!(rows(&db, "SELECT value FROM library.tag"), ["Three"]);
        assert_eq!(rows(&db, "SELECT codec FROM library.track"), ["mp3"]);
    }

    #[test]
    fn unreadable_files_wait_until_they_change() {
        let mut db = Db::open_in_memory().unwrap();
        let e = entry("bad.flac", 10, 1);
        db.store_track("f", &e, &sample()).unwrap();
        // Now damaged: the track goes, the file is remembered.
        db.store_unreadable("f", &e).unwrap();
        assert_eq!(rows(&db, "SELECT rel_path FROM library.track"), NONE);
        assert_eq!(db.plan_scan("f", std::slice::from_ref(&e)).unwrap(), NONE);
        // Changed: read again, and once it reads it's a track again.
        let fixed = entry("bad.flac", 11, 1);
        assert_eq!(
            db.plan_scan("f", std::slice::from_ref(&fixed)).unwrap(),
            ["bad.flac"]
        );
        db.store_track("f", &fixed, &sample()).unwrap();
        assert_eq!(rows(&db, "SELECT rel_path FROM library.unreadable"), NONE);
        // Gone: forgotten.
        db.store_unreadable("f", &fixed).unwrap();
        db.plan_scan("f", &[]).unwrap();
        assert_eq!(rows(&db, "SELECT rel_path FROM library.unreadable"), NONE);
    }

    /// Reads every audio file under `$GROOVIST_LIBRARY` (e.g. the test library) and
    /// reports what doesn't read: `GROOVIST_LIBRARY=… cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a music library on disk"]
    fn reads_a_real_library() {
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
        let audio: Vec<_> = files
            .iter()
            .filter(|p| is_audio(&p.to_string_lossy()))
            .collect();
        let start = std::time::Instant::now();
        let mut failed = 0;
        let mut hashes = std::collections::HashMap::new();
        for p in &audio {
            match read(File::open(p).unwrap()) {
                Ok(t) => {
                    if t.tags.is_empty() {
                        println!("no tags: {}", p.display());
                    }
                    if let Some(other) = hashes.insert(t.content_hash, p) {
                        println!("same hash: {} and {}", other.display(), p.display());
                    }
                }
                Err(e) => {
                    failed += 1;
                    println!("failed: {}: {e}", p.display());
                }
            }
        }
        println!(
            "{} files, {} audio, {failed} failed, {} distinct hashes, {:?}",
            files.len(),
            audio.len(),
            hashes.len(),
            start.elapsed()
        );
        assert_eq!(failed, 0);
    }
}
