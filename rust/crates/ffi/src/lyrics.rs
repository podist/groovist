// SPDX-License-Identifier: MIT
//! A song's lyrics for now playing (PLY-14, ONL-11): the file's own, else LRCLIB's, asked
//! only while lyrics are shown, its answer kept, a "not found" too, until `search again`.

use groovist_core::lyrics::{self as ly, Found, Lyrics};
use groovist_core::net::Feature;

use crate::net::{NetError, now_ms};
use crate::{App, AppError};

/// One line of lyrics.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LyricLine {
    /// When it starts, in ms; 0 in plain lyrics.
    pub at_ms: u32,
    pub text: String,
}

/// Where lyrics came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LyricsSource {
    /// The file's lyrics tag, or the `.lrc` file beside it.
    File,
    Lrclib,
}

/// A song's lyrics, or why there are none.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TrackLyrics {
    Found {
        /// Time-synced: each line has its time.
        synced: bool,
        lines: Vec<LyricLine>,
        source: LyricsSource,
    },
    /// LRCLIB says the song has no words.
    Instrumental,
    /// None: `asked` if LRCLIB was asked (now or before), else the file has none and
    /// LRCLIB can't be asked (lyrics lookups off, no network in this build, or the song has
    /// no title or artist to ask by).
    Nothing { asked: bool },
    /// LRCLIB couldn't be reached, or answered oddly.
    Unreachable,
}

fn found(l: Lyrics, source: LyricsSource) -> TrackLyrics {
    TrackLyrics::Found {
        synced: l.synced,
        lines: l
            .lines
            .into_iter()
            .map(|l| LyricLine {
                at_ms: l.at_ms,
                text: l.text,
            })
            .collect(),
        source,
    }
}

#[uniffi::export]
impl App {
    /// Track `track`'s lyrics: its own, else, with lyrics lookups on, LRCLIB's (the kept
    /// answer unless `refresh`). Call only while lyrics are shown (PRV-3).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn lyrics(&self, track: i64, refresh: bool) -> Result<TrackLyrics, NetError> {
        let (own, query) = {
            let db = self.db();
            (
                db.file_lyrics(track).map_err(AppError::from)?,
                db.lyrics_query(track).map_err(AppError::from)?,
            )
        };
        if let Some(l) = own {
            return Ok(found(l, LyricsSource::File));
        }
        let Some(query) = query else {
            return Ok(TrackLyrics::Nothing { asked: false });
        };
        let url = ly::lrclib_url(&query);
        let body = match self.get(Feature::Lyrics, &url, refresh) {
            Ok(body) => body,
            Err(NetError::Off) => return Ok(TrackLyrics::Nothing { asked: false }),
            // Kept as an empty answer, so the song isn't asked about again (400: LRCLIB
            // can't take the question, which asking again won't change).
            Err(NetError::Status { code: 400 | 404 }) => {
                self.db()
                    .cache(&url, &[], now_ms())
                    .map_err(AppError::from)?;
                return Ok(TrackLyrics::Nothing { asked: true });
            }
            Err(e @ NetError::App(_)) => return Err(e),
            Err(_) => return Ok(TrackLyrics::Unreachable),
        };
        Ok(match ly::lrclib(&body) {
            Ok(Found::Lyrics(l)) => found(l, LyricsSource::Lrclib),
            Ok(Found::Instrumental) => TrackLyrics::Instrumental,
            Ok(Found::Nothing) => TrackLyrics::Nothing { asked: true },
            Err(_) => TrackLyrics::Unreachable,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::os::fd::AsRawFd as _;

    use super::*;
    use crate::net::Fetched;
    use crate::net::tests::{all_on, fake, ok};
    use crate::tests::app_named;
    use crate::{AlbumSort, MusicFolder, ScanEntry};

    const LRC: &str = "[00:01.00]one\n[00:02.00]two";

    fn entry(rel_path: &str) -> ScanEntry {
        ScanEntry {
            rel_path: rel_path.into(),
            doc_id: rel_path.into(),
            size: 1,
            mtime_ms: 1,
        }
    }

    /// A library of one track, `A/01 Song.flac` titled "Song", with `tags`; its id.
    fn one_track(app: &App, tags: &[(&str, &str)]) -> i64 {
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        let track = groovist_core::scan::Track {
            codec: "flac".into(),
            duration_ms: 129_400,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            tags: [("TITLE", "Song")]
                .iter()
                .chain(tags)
                .map(|(f, v)| ((*f).to_owned(), (*v).to_owned()))
                .collect(),
            content_hash: vec![1],
            picture: None,
            cover: None,
        };
        let entry = groovist_core::scan::Entry {
            rel_path: "A/01 Song.flac".into(),
            size: 1,
            mtime_ms: 1,
        };
        app.db().store_track("f", &entry, &track).unwrap();
        app.regroup().unwrap();
        let album = app
            .albums(AlbumSort::Title, true)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.albums)
            .next()
            .unwrap();
        app.album_page(album.id).unwrap().unwrap().tracks[0].id
    }

    fn lines(l: &TrackLyrics) -> Vec<&str> {
        match l {
            TrackLyrics::Found { lines, .. } => lines.iter().map(|l| l.text.as_str()).collect(),
            _ => Vec::new(),
        }
    }

    /// A file holding `text`, open to read.
    fn file_with(name: &str, text: &str) -> File {
        let path = std::env::temp_dir().join(format!("groovist-{name}-{}.lrc", std::process::id()));
        std::fs::write(&path, text).unwrap();
        File::open(path).unwrap()
    }

    fn not_found() -> Fetched {
        Fetched {
            status: 404,
            location: None,
            body: Vec::new(),
        }
    }

    #[test]
    fn a_files_own_lyrics_come_first_and_ask_nothing() {
        let app = app_named("lyrics-own");
        let fetcher = fake(vec![]);
        app.set_fetcher(fetcher.clone());
        all_on(&app, "");
        let id = one_track(&app, &[("ARTIST", "Band"), ("LYRICS", "plain\nwords")]);
        let l = app.lyrics(id, false).unwrap();
        assert_eq!(lines(&l), ["plain", "words"]);
        assert!(matches!(
            l,
            TrackLyrics::Found {
                synced: false,
                source: LyricsSource::File,
                ..
            }
        ));
        // A synced `.lrc` beside it, as a scan reads it, beats the plain tag.
        let listing = || vec![entry("A/01 Song.flac"), entry("A/01 song.LRC")];
        assert_eq!(app.plan_scan("f", listing()).unwrap(), ["A/01 song.LRC"]);
        let file = file_with("own", LRC);
        assert!(
            app.scan_file("f", entry("A/01 song.LRC"), file.as_raw_fd())
                .unwrap()
        );
        let l = app.lyrics(id, false).unwrap();
        assert_eq!(lines(&l), ["one", "two"]);
        assert!(matches!(l, TrackLyrics::Found { synced: true, .. }));
        // Unchanged, it isn't read again; gone, its lyrics go too.
        assert_eq!(app.plan_scan("f", listing()).unwrap(), [] as [String; 0]);
        app.plan_scan("f", vec![entry("A/01 Song.flac")]).unwrap();
        assert_eq!(lines(&app.lyrics(id, false).unwrap()), ["plain", "words"]);
        assert!(fetcher.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_lyrics_file_too_long_to_be_lyrics_is_skipped() {
        let app = app_named("lyrics-long");
        let id = one_track(&app, &[("ALBUM", "Hits")]);
        let line = "[00:01.00]la la la la la la la la la la la la la la la la la la la\n";
        let big =
            line.repeat(usize::try_from(groovist_core::lyrics::MAX_FILE).unwrap() / line.len() + 1);
        let file = file_with("long", &big);
        assert!(
            !app.scan_file("f", entry("A/01 Song.lrc"), file.as_raw_fd())
                .unwrap()
        );
        assert_eq!(
            app.lyrics(id, false).unwrap(),
            TrackLyrics::Nothing { asked: false }
        );
    }

    #[test]
    fn lrclib_is_asked_once_and_its_answers_kept() {
        let app = app_named("lyrics-lrclib");
        let fetcher = fake(vec![
            not_found(),
            ok(r#"{"instrumental":false,"plainLyrics":"a","syncedLyrics":"[00:01.00]a"}"#),
        ]);
        app.set_fetcher(fetcher.clone());
        let id = one_track(&app, &[("ARTIST", "Band"), ("ALBUM", "Hits")]);
        // Lookups off: nothing asked.
        assert_eq!(
            app.lyrics(id, false).unwrap(),
            TrackLyrics::Nothing { asked: false }
        );
        all_on(&app, "");
        assert_eq!(
            app.lyrics(id, false).unwrap(),
            TrackLyrics::Nothing { asked: true }
        );
        // The "not found" is kept.
        assert_eq!(
            app.lyrics(id, false).unwrap(),
            TrackLyrics::Nothing { asked: true }
        );
        {
            let asked = fetcher.asked.lock().unwrap();
            assert_eq!(asked.len(), 1);
            assert_eq!(
                asked[0].0,
                "https://lrclib.net/api/get?track_name=Song&artist_name=Band&album_name=Hits&duration=129"
            );
        }
        // `search again` asks again.
        let l = app.lyrics(id, true).unwrap();
        assert!(matches!(
            l,
            TrackLyrics::Found {
                synced: true,
                source: LyricsSource::Lrclib,
                ..
            }
        ));
        assert_eq!(app.lyrics(id, false).unwrap(), l);
        assert_eq!(fetcher.asked.lock().unwrap().len(), 2);
        assert_eq!(app.request_log().unwrap().len(), 2);
    }

    #[test]
    fn unreachable_odd_and_unaskable_songs_are_told_apart() {
        let app = app_named("lyrics-odd");
        let fetcher = fake(vec![
            Fetched {
                status: 0,
                location: None,
                body: Vec::new(),
            },
            ok("<html>"),
            ok(r#"{"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#),
        ]);
        app.set_fetcher(fetcher.clone());
        all_on(&app, "");
        // No artist: its album artist is asked by.
        let id = one_track(&app, &[("ALBUMARTIST", "Band")]);
        assert_eq!(app.lyrics(id, false).unwrap(), TrackLyrics::Unreachable);
        assert_eq!(app.lyrics(id, false).unwrap(), TrackLyrics::Unreachable);
        assert_eq!(app.lyrics(id, true).unwrap(), TrackLyrics::Instrumental);
        assert!(
            fetcher.asked.lock().unwrap()[0]
                .0
                .contains("&artist_name=Band&")
        );
        // A gone track can't be asked about.
        assert_eq!(
            app.lyrics(id + 100, false).unwrap(),
            TrackLyrics::Nothing { asked: false }
        );
        assert_eq!(fetcher.asked.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_song_with_no_artist_isnt_asked_about() {
        let app = app_named("lyrics-no-artist");
        let fetcher = fake(vec![]);
        app.set_fetcher(fetcher.clone());
        all_on(&app, "");
        let id = one_track(&app, &[("ALBUM", "Hits")]);
        assert_eq!(
            app.lyrics(id, false).unwrap(),
            TrackLyrics::Nothing { asked: false }
        );
        assert!(fetcher.asked.lock().unwrap().is_empty());
    }
}
