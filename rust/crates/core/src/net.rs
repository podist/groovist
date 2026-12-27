// SPDX-License-Identifier: MIT
//! Online requests' rules (PRV-2 to PRV-6, ONL-1 to ONL-3): which hosts each feature may
//! ask, the request log and the cache. The fetch itself is the platform's (decisions
//! table); everything around it is here and in the FFI's `net`.

use rusqlite::{OptionalExtension, params};

use crate::db::{Db, DbError};

/// The master switch: online features work only with it `"1"` (ONL-1).
pub const ONLINE: &str = "online";

/// Where requests go through, if anywhere: `socks://host:port` or `http://host:port` (PRV-7).
pub const PROXY: &str = "proxy";

/// `MusicBrainz` itself.
pub const MUSICBRAINZ: &str = "musicbrainz.org";

/// `VideoLAN`'s `MusicBrainz` mirror, used instead if [`MIRROR`] is `"1"` (decisions table).
pub const VIDEOLAN_MIRROR: &str = "mb.videolan.org";

/// Whether album lookups go to [`VIDEOLAN_MIRROR`] rather than [`MUSICBRAINZ`].
pub const MIRROR: &str = "musicbrainz_mirror";

/// How many requests the log keeps.
const LOG_KEPT: i64 = 1000;

/// An online feature, with its own switch (ONL-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    /// `MusicBrainz` searches and release lookups, for `update album info` (MET-6).
    AlbumLookups,
    /// Cover Art Archive front images for a matched release (ONL-4).
    Covers,
    /// An artist's `about`: `MusicBrainz`, Wikidata and the Wikipedia summary (ONL-5,
    /// ONL-7).
    ArtistInfo,
    /// An artist's photo from Wikimedia Commons (ONL-5).
    ArtistPhotos,
    /// The playing song's lyrics from LRCLIB, while lyrics are shown (ONL-11).
    Lyrics,
}

impl Feature {
    /// Its switch's setting: on if `"1"`.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::AlbumLookups => "online_albums",
            Self::Covers => "online_covers",
            Self::ArtistInfo => "online_artists",
            Self::ArtistPhotos => "online_photos",
            Self::Lyrics => "online_lyrics",
        }
    }

    /// Whether it may ask `host` (PRV-5), with `mirror` the [`MIRROR`] setting: album
    /// lookups and artist info go only to the `MusicBrainz` server picked. Cover Art Archive's images live at the
    /// Internet Archive, which it redirects to (decisions table).
    #[must_use]
    pub fn allows(self, host: &str, mirror: bool) -> bool {
        match self {
            Self::AlbumLookups => host == if mirror { VIDEOLAN_MIRROR } else { MUSICBRAINZ },
            Self::Covers => {
                host == "coverartarchive.org"
                    || host == "archive.org"
                    || host.ends_with(".archive.org")
            }
            Self::ArtistInfo => {
                host == if mirror { VIDEOLAN_MIRROR } else { MUSICBRAINZ }
                    || host == "www.wikidata.org"
                    || host.strip_suffix(".wikipedia.org").is_some_and(|lang| {
                        !lang.is_empty() && lang.bytes().all(|b| b.is_ascii_lowercase())
                    })
            }
            Self::ArtistPhotos => matches!(
                host,
                "commons.wikimedia.org" | "upload.wikimedia.org" | "thumb.wikimedia.org"
            ),
            Self::Lyrics => host == crate::lyrics::LRCLIB,
        }
    }
}

/// The host and the rest (path and query) of an `https` URL with no user info or port;
/// `None` for any other.
#[must_use]
pub fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
    let plain = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    plain.then_some((host, path))
}

/// One request, as the log shows it (PRV-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    pub at_ms: i64,
    pub host: String,
    pub what: String,
    pub status: u16,
}

impl Db {
    /// Notes a request in the log, which keeps the last [`LOG_KEPT`] (PRV-6).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn log_request(
        &self,
        at_ms: i64,
        host: &str,
        what: &str,
        status: u16,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO library.request_log (at_ms, host, what, status) VALUES (?1, ?2, ?3, ?4)",
            params![at_ms, host, what, status],
        )?;
        self.conn.execute(
            "DELETE FROM library.request_log WHERE id <= (SELECT max(id) FROM library.request_log) - ?1",
            [LOG_KEPT],
        )?;
        Ok(())
    }

    /// The request log, newest first.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn request_log(&self) -> Result<Vec<Logged>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT at_ms, host, what, status FROM library.request_log ORDER BY id DESC",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Logged {
                    at_ms: r.get(0)?,
                    host: r.get(1)?,
                    what: r.get(2)?,
                    status: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// The kept answer to `url`, if any (ONL-3).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn cached(&self, url: &str) -> Result<Option<Vec<u8>>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT body FROM library.net_cache WHERE url = ?1",
                [url],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Forgets the kept answer to `url`: the next request asks again (a refresh, ONL-3).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn forget_cached(&self, url: &str) -> Result<(), DbError> {
        self.conn
            .execute("DELETE FROM library.net_cache WHERE url = ?1", [url])?;
        Ok(())
    }

    /// Keeps `body` as the answer to `url` until a refresh.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn cache(&self, url: &str, body: &[u8], at_ms: i64) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO library.net_cache (url, body, fetched_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT (url) DO UPDATE SET body = excluded.body, fetched_ms = excluded.fetched_ms",
            params![url, body, at_ms],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_split_only_when_plain_https() {
        assert_eq!(
            split_url("https://musicbrainz.org/ws/2/release?query=x"),
            Some(("musicbrainz.org", "/ws/2/release?query=x"))
        );
        assert_eq!(split_url("https://archive.org"), Some(("archive.org", "/")));
        assert_eq!(split_url("http://musicbrainz.org/"), None);
        assert_eq!(split_url("https://user@musicbrainz.org/"), None);
        assert_eq!(split_url("https://musicbrainz.org:8080/"), None);
        assert_eq!(split_url("https:///x"), None);
    }

    #[test]
    fn each_feature_asks_only_its_hosts() {
        use Feature::{AlbumLookups, ArtistInfo, ArtistPhotos, Covers, Lyrics};
        assert!(AlbumLookups.allows("musicbrainz.org", false));
        assert!(!AlbumLookups.allows("mb.videolan.org", false), "not picked");
        assert!(AlbumLookups.allows("mb.videolan.org", true));
        assert!(
            !AlbumLookups.allows("musicbrainz.org", true),
            "the mirror picked"
        );
        assert!(!Covers.allows("mb.videolan.org", true));
        assert!(!AlbumLookups.allows("coverartarchive.org", false));
        assert!(Covers.allows("coverartarchive.org", false));
        assert!(Covers.allows("ia800503.us.archive.org", true));
        assert!(!Covers.allows("evilarchive.org", false));
        assert!(!Covers.allows("musicbrainz.org", false));
        assert!(ArtistInfo.allows("musicbrainz.org", false));
        assert!(ArtistInfo.allows("mb.videolan.org", true));
        assert!(!ArtistInfo.allows("mb.videolan.org", false));
        assert!(ArtistInfo.allows("www.wikidata.org", false));
        assert!(ArtistInfo.allows("de.wikipedia.org", false));
        assert!(!ArtistInfo.allows("wikipedia.org", false));
        assert!(!ArtistInfo.allows("evil.com.wikipedia.org", false));
        assert!(!ArtistInfo.allows("commons.wikimedia.org", false));
        assert!(ArtistPhotos.allows("commons.wikimedia.org", false));
        assert!(ArtistPhotos.allows("thumb.wikimedia.org", false));
        assert!(ArtistPhotos.allows("upload.wikimedia.org", false));
        assert!(!ArtistPhotos.allows("en.wikipedia.org", false));
        assert!(Lyrics.allows("lrclib.net", false));
        assert!(!Lyrics.allows("www.lrclib.net", false));
        assert!(!Lyrics.allows("musicbrainz.org", false));
        assert!(!AlbumLookups.allows("lrclib.net", false));
        let keys = [AlbumLookups, Covers, ArtistInfo, ArtistPhotos, Lyrics].map(Feature::key);
        assert!(keys.iter().enumerate().all(|(i, k)| !keys[..i].contains(k)));
    }

    #[test]
    fn the_log_keeps_the_newest_and_the_cache_its_answers() {
        let db = Db::open_in_memory().unwrap();
        for i in 0..1005 {
            db.log_request(i, "musicbrainz.org", &format!("/{i}"), 200)
                .unwrap();
        }
        let log = db.request_log().unwrap();
        assert_eq!(log.len(), 1000);
        assert_eq!(log[0].what, "/1004");
        assert_eq!(db.cached("https://x/").unwrap(), None);
        db.cache("https://x/", b"a", 1).unwrap();
        db.cache("https://x/", b"b", 2).unwrap();
        assert_eq!(db.cached("https://x/").unwrap(), Some(b"b".to_vec()));
        db.forget_cached("https://x/").unwrap();
        assert_eq!(db.cached("https://x/").unwrap(), None);
    }
}
