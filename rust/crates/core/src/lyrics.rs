// SPDX-License-Identifier: MIT
//! Lyrics (PLY-14, ONL-11): the file's own (its lyrics tag, or a `.lrc` file beside it),
//! LRC parsing, and LRCLIB's query and answer. The FFI's `lyrics` puts them in order.

use std::fmt::Write as _;

use rusqlite::OptionalExtension;
use serde::Deserialize;

use crate::db::{Db, DbError};
use crate::musicbrainz::{ParseError, encode};

/// LRCLIB's host (PRV-5).
pub const LRCLIB: &str = "lrclib.net";

/// The tags a file's lyrics are read from, in order.
const FIELDS: [&str; 2] = ["LYRICS", "UNSYNCEDLYRICS"];

/// The longest `.lrc` file the scan reads; past it, the file isn't lyrics.
pub const MAX_FILE: u64 = 1 << 20;

/// One line of lyrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// When it starts, in ms; 0 in plain lyrics.
    pub at_ms: u32,
    pub text: String,
}

/// A song's lyrics: time-synced lines in time order, or plain text a line at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lyrics {
    pub synced: bool,
    pub lines: Vec<Line>,
}

/// Lyrics from `text`: synced if any line starts with an LRC timestamp (`[01:02.34]`), else
/// plain. `None` if there are none.
#[must_use]
pub fn parse(text: &str) -> Option<Lyrics> {
    // A byte order mark would hide the first line's stamp.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut offset: i64 = 0;
    let mut stamped: Vec<(i64, String)> = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some((ms, after)) = stamp(rest) {
            stamps.push(ms);
            rest = after.trim_start();
        }
        if stamps.is_empty() {
            // `[offset:+250]`, anywhere in the file: every line shows that much sooner.
            if let Some(value) = tag(rest, "offset") {
                offset = value.trim().parse().unwrap_or(0);
            }
            continue;
        }
        let words = without_word_stamps(rest);
        stamped.extend(stamps.into_iter().map(|ms| (ms, words.clone())));
    }
    let mut timed: Vec<Line> = stamped
        .into_iter()
        .map(|(ms, text)| Line {
            at_ms: u32::try_from((ms - offset).clamp(0, i64::from(u32::MAX))).unwrap_or(u32::MAX),
            text,
        })
        .collect();
    if !timed.is_empty() {
        // Lines with several stamps repeat out of order; the order in the file breaks ties.
        timed.sort_by_key(|l| l.at_ms);
        // A trailing empty stamp only marks the end.
        while timed.last().is_some_and(|l| l.text.is_empty()) {
            timed.pop();
        }
        return (!timed.is_empty()).then_some(Lyrics {
            synced: true,
            lines: timed,
        });
    }
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty())?;
    let last = lines.iter().rposition(|l| !l.is_empty())?;
    Some(Lyrics {
        synced: false,
        lines: lines[first..=last]
            .iter()
            .map(|l| Line {
                at_ms: 0,
                text: (*l).to_owned(),
            })
            .collect(),
    })
}

/// A lyrics file's text: UTF-16 if it starts with a UTF-16 byte order mark, else UTF-8 (a bad
/// byte replaced).
#[must_use]
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| from(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// A leading `[mm:ss]`, `[mm:ss.x]` to `[mm:ss.xxx]` (or `:` before the fraction): its time
/// in ms and what follows.
fn stamp(s: &str) -> Option<(i64, &str)> {
    let inner = s.strip_prefix('[')?;
    let (inner, rest) = inner.split_once(']')?;
    let (min, sec) = inner.split_once(':')?;
    let (sec, frac) = match sec.split_once(['.', ':']) {
        Some((sec, frac)) => (sec, frac),
        None => (sec, ""),
    };
    let digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
    if !digits(min) || !digits(sec) || !(frac.is_empty() || digits(frac)) || frac.len() > 3 {
        return None;
    }
    let min: i64 = min.parse().ok()?;
    let sec: i64 = sec.parse().ok()?;
    // `.5` is half a second, `.05` a twentieth.
    let frac: i64 = if frac.is_empty() {
        0
    } else {
        frac.parse::<i64>().ok()? * 10_i64.pow(3 - u32::try_from(frac.len()).ok()?)
    };
    Some(((min * 60 + sec) * 1000 + frac, rest))
}

/// An ID tag's value: `[name:value]`, the name's case ignored.
fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let inner = s.strip_prefix('[')?.strip_suffix(']')?;
    let (key, value) = inner.split_once(':')?;
    key.trim().eq_ignore_ascii_case(name).then_some(value)
}

/// `text` without enhanced LRC's word stamps (`<01:02.34>`).
fn without_word_stamps(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open..];
        match after.find('>') {
            Some(close) if stamp(&format!("[{}]", &after[1..close])).is_some() => {
                out.push_str(&rest[..open]);
                rest = &after[close + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    // Word stamps leave doubled spaces behind.
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a file is a lyrics file the scan reads, by its extension (hidden files aside).
#[must_use]
pub fn is_lyrics_file(rel_path: &str) -> bool {
    let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
    !file.starts_with('.')
        && file
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("lrc"))
}

/// The `.lrc` file a track's lyrics would be in: its path with `.lrc` for its extension.
fn lyrics_path(rel_path: &str) -> String {
    let dir = rel_path.rfind('/').map_or(0, |i| i + 1);
    let stem = match rel_path[dir..].rfind('.') {
        Some(dot) if dot > 0 => &rel_path[..dir + dot],
        _ => rel_path,
    };
    format!("{stem}.lrc")
}

/// What LRCLIB is asked about a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: u32,
}

/// LRCLIB's address for `q`: its lyrics by title, artist, album and length (it allows two
/// seconds either way).
#[must_use]
pub fn lrclib_url(q: &Query) -> String {
    let mut url = format!(
        "https://{LRCLIB}/api/get?track_name={}&artist_name={}",
        encode(&q.title),
        encode(&q.artist)
    );
    if !q.album.is_empty() {
        let _ = write!(url, "&album_name={}", encode(&q.album));
    }
    // It takes lengths from 1 s to an hour.
    if (1..=3600).contains(&q.duration_s) {
        let _ = write!(url, "&duration={}", q.duration_s);
    }
    url
}

/// What LRCLIB knows of a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Lyrics(Lyrics),
    /// A song with no words.
    Instrumental,
    /// Nothing (it doesn't know the song, or has no lyrics for it).
    Nothing,
}

/// LRCLIB's answer `body`: its synced lyrics if any, else its plain ones. An empty body is a
/// kept "not found".
///
/// # Errors
/// If the answer isn't LRCLIB's JSON.
pub fn lrclib(body: &[u8]) -> Result<Found, ParseError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Answer {
        #[serde(default)]
        instrumental: bool,
        plain_lyrics: Option<String>,
        synced_lyrics: Option<String>,
    }
    if body.is_empty() {
        return Ok(Found::Nothing);
    }
    let a: Answer = serde_json::from_slice(body)?;
    if a.instrumental {
        return Ok(Found::Instrumental);
    }
    let synced = a.synced_lyrics.as_deref().and_then(parse);
    let plain = || a.plain_lyrics.as_deref().and_then(parse);
    Ok(synced.or_else(plain).map_or(Found::Nothing, Found::Lyrics))
}

impl Db {
    /// Track `id`'s own lyrics: the first synced of its lyrics tags and its `.lrc` file, else
    /// the first plain one.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn file_lyrics(&self, id: i64) -> Result<Option<Lyrics>, DbError> {
        let mut texts: Vec<String> = Vec::new();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT value FROM library.tag WHERE track_id = ?1 AND field = ?2 ORDER BY ord",
            )?;
            for field in FIELDS {
                let rows = stmt.query_map(rusqlite::params![id, field], |r| r.get(0))?;
                for row in rows {
                    texts.push(row?);
                }
            }
        }
        let file: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT folder, rel_path FROM library.track WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((folder, rel_path)) = file {
            let lrc: Option<String> = self
                .conn
                .query_row(
                    "SELECT text FROM library.lyrics_file
                     WHERE folder = ?1 AND rel_path = ?2 COLLATE NOCASE",
                    [folder, lyrics_path(&rel_path)],
                    |r| r.get(0),
                )
                .optional()?;
            texts.extend(lrc);
        }
        let all: Vec<Lyrics> = texts.iter().filter_map(|t| parse(t)).collect();
        let synced = all.iter().position(|l| l.synced).unwrap_or(0);
        Ok(all.into_iter().nth(synced))
    }

    /// What LRCLIB would be asked about track `id`: its title, artist (else its album
    /// artist), album and length. `None` if it has no title or artist, or is gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn lyrics_query(&self, id: i64) -> Result<Option<Query>, DbError> {
        let length: Option<i64> = self
            .conn
            .query_row(
                "SELECT duration_ms FROM library.track WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(length) = length else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT value FROM library.tag WHERE track_id = ?1 AND field = ?2
             ORDER BY ord LIMIT 1",
        )?;
        let mut first = |field: &str| -> Result<String, DbError> {
            Ok(stmt
                .query_row(rusqlite::params![id, field], |r| r.get::<_, String>(0))
                .optional()?
                .map_or_default(|v| v.trim().to_owned()))
        };
        let title = first("TITLE")?;
        let mut artist = first("ARTIST")?;
        if artist.is_empty() {
            artist = first("ALBUMARTIST")?;
        }
        let album = first("ALBUM")?;
        if title.is_empty() || artist.is_empty() {
            return Ok(None);
        }
        let duration_s = u32::try_from((length + 500) / 1000).unwrap_or(0);
        Ok(Some(Query {
            title,
            artist,
            album,
            duration_s,
        }))
    }

    /// Stores `.lrc` file `rel_path` of `folder` with its size, mtime and `text`.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn store_lyrics_file(
        &mut self,
        folder: &str,
        entry: &crate::scan::Entry,
        text: &str,
    ) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM library.unreadable WHERE folder = ?1 AND rel_path = ?2",
            [folder, &entry.rel_path],
        )?;
        tx.execute(
            "INSERT INTO library.lyrics_file (folder, rel_path, size, mtime_ms, text)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (folder, rel_path) DO UPDATE SET
               size = excluded.size, mtime_ms = excluded.mtime_ms, text = excluded.text",
            rusqlite::params![
                folder,
                entry.rel_path,
                i64::try_from(entry.size).unwrap_or(i64::MAX),
                entry.mtime_ms,
                text
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(l: &Lyrics) -> Vec<(u32, &str)> {
        l.lines.iter().map(|l| (l.at_ms, l.text.as_str())).collect()
    }

    #[test]
    fn lrc_is_parsed_in_time_order() {
        let text = "[ar:Band]\n[ti:Song]\n[offset:+250]\n\
                    [00:01.50]first\n[00:12.345][01:02]chorus\n[00:05]second  \n\
                    no stamp here\n[00:20.5]<00:20.50>word <00:21.00>by <00:21.5>word\n[01:10]\n";
        let l = parse(text).unwrap();
        assert!(l.synced);
        assert_eq!(
            lines(&l),
            [
                (1250, "first"),
                (4750, "second"),
                (12095, "chorus"),
                (20250, "word by word"),
                (61750, "chorus"),
            ]
        );
    }

    #[test]
    fn a_negative_offset_and_empty_spacer_lines_are_kept() {
        let l = parse("[offset:-500]\n[00:00.10]a\n[00:02]\n[00:03]b").unwrap();
        assert_eq!(lines(&l), [(600, "a"), (2500, ""), (3500, "b")]);
        // Before the song starts is the start.
        let l = parse("[offset:1000]\n[00:00.20]a").unwrap();
        assert_eq!(lines(&l), [(0, "a")]);
    }

    #[test]
    fn an_offset_anywhere_moves_every_line_and_a_bom_hides_nothing() {
        let l = parse("\u{feff}[00:01.00]a\n[offset:+300]\n[00:02.00]b").unwrap();
        assert_eq!(lines(&l), [(700, "a"), (1700, "b")]);
    }

    #[test]
    fn lyrics_files_decode_from_utf8_and_utf16() {
        assert_eq!(decode(b"[00:01]a\xff"), "[00:01]a\u{fffd}");
        let le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("[00:01]é".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode(&le), "[00:01]é");
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("[00:01]é".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode(&be), "[00:01]é");
        // The UTF-8 mark stays for `parse` to drop.
        assert_eq!(
            parse(&decode(b"\xef\xbb\xbf[00:01]a")).unwrap().lines[0].at_ms,
            1000
        );
    }

    #[test]
    fn plain_text_is_kept_a_line_at_a_time() {
        let l = parse("\n\n  Verse one\nline two  \n\nVerse <two>\n\n").unwrap();
        assert!(!l.synced);
        assert_eq!(
            lines(&l),
            [
                (0, "  Verse one"),
                (0, "line two"),
                (0, ""),
                (0, "Verse <two>")
            ]
        );
        assert_eq!(parse(" \n\t\n"), None);
        assert_eq!(parse("[ar:x]\n[01:00]"), None);
    }

    #[test]
    fn stamps_are_strict() {
        assert_eq!(stamp("[1:02]x"), Some((62_000, "x")));
        assert_eq!(stamp("[01:02:5]"), Some((62_500, "")));
        assert_eq!(stamp("[01:02.0500]"), None);
        assert_eq!(stamp("[ar:02]"), None);
        assert_eq!(stamp("[01:]"), None);
        assert_eq!(stamp("[0102]"), None);
        assert_eq!(stamp("01:02]"), None);
        assert_eq!(without_word_stamps("a <b> c<x"), "a <b> c<x");
    }

    #[test]
    fn lyrics_files_are_found_by_name() {
        assert!(is_lyrics_file("A/01 Song.lrc"));
        assert!(is_lyrics_file("Song.LRC"));
        assert!(!is_lyrics_file("A/.Song.lrc"));
        assert!(!is_lyrics_file(".lrc"));
        assert!(!is_lyrics_file("Song.flac"));
        assert_eq!(lyrics_path("A/01 Song.flac"), "A/01 Song.lrc");
        assert_eq!(lyrics_path("A.b/Song"), "A.b/Song.lrc");
        assert_eq!(lyrics_path("A/.flac"), "A/.flac.lrc");
    }

    #[test]
    fn lrclib_is_asked_by_title_artist_album_and_length() {
        let mut q = Query {
            title: "Tom's Diner".into(),
            artist: "Suzanne Vega".into(),
            album: "Solitude Standing".into(),
            duration_s: 129,
        };
        assert_eq!(
            lrclib_url(&q),
            "https://lrclib.net/api/get?track_name=Tom%27s%20Diner&artist_name=Suzanne%20Vega\
             &album_name=Solitude%20Standing&duration=129"
        );
        q.album.clear();
        q.duration_s = 0;
        assert_eq!(
            lrclib_url(&q),
            "https://lrclib.net/api/get?track_name=Tom%27s%20Diner&artist_name=Suzanne%20Vega"
        );
    }

    #[test]
    fn lrclibs_answers_are_read() {
        let synced = br#"{"id":1,"instrumental":false,"plainLyrics":"a\nb","syncedLyrics":"[00:01.00]a\n[00:02.00]b"}"#;
        let Found::Lyrics(l) = lrclib(synced).unwrap() else {
            panic!("no lyrics")
        };
        assert!(l.synced);
        let plain = br#"{"instrumental":false,"plainLyrics":"a\nb","syncedLyrics":null}"#;
        let Found::Lyrics(l) = lrclib(plain).unwrap() else {
            panic!("no lyrics")
        };
        assert!(!l.synced);
        assert_eq!(
            lrclib(br#"{"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#).unwrap(),
            Found::Instrumental
        );
        assert_eq!(
            lrclib(br#"{"plainLyrics":"  ","syncedLyrics":null}"#).unwrap(),
            Found::Nothing
        );
        assert_eq!(lrclib(b"").unwrap(), Found::Nothing);
        assert!(lrclib(b"<html>").is_err());
    }
}
