// SPDX-License-Identifier: MIT
//! `update album info` (MET-6, MET-7): search MusicBrainz for one album, preview a release's
//! tags against it field by field, and apply them as edits once confirmed.

use groovist_core::musicbrainz::{self as mb, Candidate, Match};
use groovist_core::net::Feature;
use groovist_core::write;

use crate::edit::FileWrites;
use crate::net::NetError;
use crate::{App, AppError, now_secs};

/// The most candidates with the album's track count looked up to compare titles and
/// lengths; it stops at the first that fits on both (more can't fit better). The one the
/// album is tagged with is looked up too, wherever it is.
const LOOKED_UP: usize = 8;

/// A release that might be the album.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FixCandidate {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub date: String,
    pub country: String,
    pub format: String,
    pub track_count: u32,
    /// The furthest one of its tracks' lengths is from the album's, if it was looked up and
    /// has as many tracks.
    pub most_off_ms: Option<u32>,
    /// How many of its tracks' titles are the album's, if it was looked up and has as
    /// many tracks.
    pub titles_matched: Option<u32>,
    /// Looked up, and sure enough to apply unasked (see `update all album info`).
    pub sure: bool,
}

/// One album-wide field: what the tracks hold now (`None`: they differ) and after.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FixField {
    pub field: String,
    pub now: Option<String>,
    pub new: String,
}

/// One track's title and artist, now and after.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FixTrack {
    pub disc: u32,
    pub number: u32,
    pub now_title: String,
    pub new_title: String,
    pub now_artist: String,
    pub new_artist: String,
    pub off_ms: Option<u32>,
}

/// What applying a release would change (MET-6's preview).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FixPreview {
    pub release_id: String,
    pub album: Vec<FixField>,
    pub tracks: Vec<FixTrack>,
    pub most_off_ms: Option<u32>,
    /// The release's front cover from the Cover Art Archive, as a thumbnail to show, if
    /// cover lookups are on and it has one (ONL-4).
    pub cover_path: Option<String>,
}

impl From<mb::ParseError> for NetError {
    fn from(e: mb::ParseError) -> Self {
        Self::App(e.to_string())
    }
}

#[uniffi::export]
impl App {
    /// Releases that might be album `album`, best first: searched by its title and album
    /// artist, then (while none is sure) its tracks' artist, then its title alone; those
    /// with its track count looked up to compare titles and lengths. `refresh` asks again rather
    /// than use kept answers (ONL-3).
    ///
    /// # Errors
    /// If album lookups are off, or MusicBrainz can't be asked or answers oddly.
    pub fn fix_candidates(&self, album: i64, refresh: bool) -> Result<Vec<FixCandidate>, NetError> {
        let (identity, tracks) = {
            let db = self.db();
            (
                db.album_identity(album).map_err(AppError::from)?,
                db.local_tracks(album).map_err(AppError::from)?,
            )
        };
        let Some(identity) = identity else {
            return Ok(Vec::new());
        };
        let count = u32::try_from(tracks.len()).unwrap_or(u32::MAX);
        let host = self.musicbrainz_host()?;
        let tagged = identity.mb_release_id.as_deref();
        let mut out: Vec<FixCandidate> = Vec::new();
        let artists = mb::search_artists(&identity.artist, &tracks);
        // A release by none of the album's artists (one the title alone found) can't be
        // sure, however its titles match.
        let known: Vec<&String> = artists.iter().filter(|a| !a.trim().is_empty()).collect();
        let by_ours =
            |c: &Candidate| known.is_empty() || known.iter().any(|a| mb::same_title(a, &c.artist));
        // Up to LOOKED_UP lookups in all, over every search.
        let mut looked_up = 0;
        let mut perfect = false;
        for (n, artist) in artists.iter().enumerate() {
            if out.iter().any(|c| c.sure) {
                break;
            }
            // A search after the first that can't be had ends the search.
            let body = match self.get(
                Feature::AlbumLookups,
                &mb::search_url(host, artist, &identity.title),
                refresh,
            ) {
                Ok(body) => body,
                Err(e) if n == 0 => return Err(e),
                Err(_) => break,
            };
            let found = match mb::candidates(&body, count) {
                Ok(found) => found,
                Err(e) if n == 0 => return Err(e.into()),
                Err(_) => break,
            };
            let found: Vec<Candidate> = found
                .into_iter()
                .filter(|c| out.iter().all(|o| o.id != c.id))
                .collect();
            if refresh {
                // Asked again: so is every release listed, and its cover, once opened.
                let db = self.db();
                for c in &found {
                    db.forget_cached(&mb::release_url(host, &c.id))
                        .map_err(AppError::from)?;
                    db.forget_cached(&mb::front_cover_url(&c.id))
                        .map_err(AppError::from)?;
                }
            }
            for c in found {
                let wanted = (looked_up < LOOKED_UP && !perfect) || tagged == Some(c.id.as_str());
                let matched = if c.track_count == count && wanted {
                    looked_up += 1;
                    // One that can't be looked up is listed without its fit.
                    self.get(
                        Feature::AlbumLookups,
                        &mb::release_url(host, &c.id),
                        refresh,
                    )
                    .ok()
                    .and_then(|body| mb::release(&body).ok())
                    .and_then(|release| mb::match_release(&tracks, &release))
                } else {
                    None
                };
                let ours = by_ours(&c);
                let matched = matched.map(|mut m| {
                    m.sure = m.sure && ours;
                    m
                });
                perfect = perfect
                    || matched.as_ref().is_some_and(|m| {
                        m.sure
                            && m.titles_matched == count
                            && m.most_off_ms.is_some_and(|ms| ms <= mb::SURE_MS)
                    });
                out.push(FixCandidate {
                    id: c.id,
                    title: c.title,
                    artist: c.artist,
                    date: c.date,
                    country: c.country,
                    format: c.format,
                    track_count: c.track_count,
                    most_off_ms: matched.as_ref().and_then(|m| m.most_off_ms),
                    titles_matched: matched.as_ref().map(|m| m.titles_matched),
                    sure: matched.is_some_and(|m| m.sure),
                });
            }
        }
        // Those looked up first: sure, then the most titles, then the closest lengths.
        out.sort_by_key(|c| {
            (
                c.titles_matched.is_none(),
                !c.sure,
                std::cmp::Reverse(c.titles_matched),
                c.most_off_ms.unwrap_or(u32::MAX),
            )
        });
        Ok(out)
    }

    /// What applying release `release` to album `album` would change; `None` if their
    /// track counts differ.
    ///
    /// # Errors
    /// If album lookups are off, or MusicBrainz can't be asked or answers oddly.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn fix_preview(&self, album: i64, release: String) -> Result<Option<FixPreview>, NetError> {
        let Some((m, front)) = self.fix_match(album, &release)? else {
            return Ok(None);
        };
        // A cover that can't be had is left out: the tags still fix the album.
        let cover_path = if front {
            self.front_cover(&release)
                .ok()
                .and_then(|image| self.art.store(&image).ok())
                .map(|hash| self.art.path(&hash).to_string_lossy().into_owned())
        } else {
            None
        };
        Ok(Some(FixPreview {
            release_id: release.clone(),
            album: m
                .album
                .into_iter()
                .map(|f| FixField {
                    field: f.field,
                    now: f.now,
                    new: f.new,
                })
                .collect(),
            tracks: m
                .tracks
                .into_iter()
                .map(|t| FixTrack {
                    disc: t.disc,
                    number: t.number,
                    now_title: t.title.0,
                    new_title: t.title.1,
                    now_artist: t.artist.0,
                    new_artist: t.artist.1,
                    off_ms: t.off_ms,
                })
                .collect(),
            most_off_ms: m.most_off_ms,
            cover_path,
        }))
    }

    /// Applies release `release`'s tags to album `album` as edits, all or none, and its
    /// front cover too if `cover` (ONL-4), written to the files if that's on (MET-3);
    /// `None` (nothing changed) if they no longer match.
    ///
    /// # Errors
    /// If album lookups are off, MusicBrainz or the Cover Art Archive can't be asked, or
    /// SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn fix_album(
        &self,
        album: i64,
        release: String,
        cover: bool,
    ) -> Result<Option<FileWrites>, NetError> {
        let Some((mut m, _)) = self.fix_match(album, &release)? else {
            return Ok(None);
        };
        if cover {
            let image = self.front_cover(&release)?;
            let name = self
                .db()
                .keep_cover_image(&image, None)
                .map_err(AppError::from)?;
            let tracks: Vec<i64> = m.tracks.iter().map(|t| t.track).collect();
            m.edits.push((tracks, write::COVER.to_owned(), vec![name]));
        }
        let writes = self.change_albums(&[album], |_| {
            let edited = self.db().edit_all(&m.edits, now_secs())?;
            // Each file written once, with all of it.
            self.write_together(&m.edits, &edited)
        })?;
        Ok(Some(writes))
    }
}

impl App {
    /// Album `album` matched against release `release` (its kept answer, if any), and
    /// whether the release has a front cover.
    fn fix_match(&self, album: i64, release: &str) -> Result<Option<(Match, bool)>, NetError> {
        let url = mb::release_url(self.musicbrainz_host()?, release);
        let body = self.get(Feature::AlbumLookups, &url, false)?;
        let release = mb::release(&body)?;
        let tracks = self.db().local_tracks(album).map_err(AppError::from)?;
        Ok(mb::match_release(&tracks, &release).map(|m| (m, release.front)))
    }

    /// Applies release `release` to album `album` as [`App::fix_album`] does, with its
    /// front cover if it has one (with cover lookups on). If it has one that can't be had
    /// now (no network: the app in the background), nothing is applied, to try again.
    pub(crate) fn fix_with_cover(
        &self,
        album: i64,
        release: &str,
    ) -> Result<Option<FileWrites>, NetError> {
        let Some((_, front)) = self.fix_match(album, release)? else {
            return Ok(None);
        };
        let cover = match front.then(|| self.front_cover(release)) {
            None | Some(Err(NetError::Off | NetError::Status { code: 404 })) => false,
            Some(Ok(_)) => true,
            Some(Err(e)) => return Err(e),
        };
        self.fix_album(album, release.to_owned(), cover)
    }

    /// Release `release`'s front cover (ONL-4), the kept one if any, if cover lookups are on.
    fn front_cover(&self, release: &str) -> Result<Vec<u8>, NetError> {
        self.get(Feature::Covers, &mb::front_cover_url(release), false)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::net::tests::{all_on, fake, ok};
    use crate::tests::app_named;
    use crate::{AlbumSort, App, MusicFolder};

    const SEARCH: &str = r#"{"releases":[
      {"id":"far","score":100,"title":"Hits","track-count":2,"artist-credit":[{"name":"band","joinphrase":"","artist":{"id":"a1","sort-name":"band"}}],"media":[]},
      {"id":"r1","score":95,"title":"Hits","track-count":2,"artist-credit":[{"name":"band","joinphrase":"","artist":{"id":"a1","sort-name":"band"}}],"media":[]},
      {"id":"big","score":99,"title":"Hits","track-count":9,"artist-credit":[{"name":"band","joinphrase":"","artist":{"id":"a1","sort-name":"band"}}],"media":[]}
    ]}"#;

    pub(crate) fn release(id: &str, lengths: [u32; 2]) -> String {
        format!(
            r#"{{"id":"{id}","title":"Hits!","date":"2001",
              "artist-credit":[{{"name":"Band","joinphrase":"","artist":{{"id":"a1","sort-name":"Band, The"}}}}],
              "release-group":{{"id":"g1","first-release-date":"1999","primary-type":"Album"}},
              "cover-art-archive":{{"front":true}},
              "media":[{{"tracks":[
                {{"id":"t1","title":"One","length":{},"artist-credit":[],"recording":{{"id":"c1"}}}},
                {{"id":"t2","title":"Two","length":{},"artist-credit":[],"recording":{{"id":"c2"}}}}]}}]}}"#,
            lengths[0], lengths[1]
        )
    }

    pub(crate) fn store(app: &App, path: &str, title: &str, n: &str) {
        store_in(app, path, "hits", title, n);
    }

    pub(crate) fn store_in(app: &App, path: &str, album: &str, title: &str, n: &str) {
        let track = groovist_core::scan::Track {
            codec: "flac".into(),
            duration_ms: 100_000,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            tags: [
                ("ALBUM", album),
                ("ARTIST", "band"),
                ("TITLE", title),
                ("TRACKNUMBER", n),
            ]
            .map(|(f, v)| (f.to_owned(), v.to_owned()))
            .to_vec(),
            content_hash: path.bytes().collect(),
            picture: None,
            cover: None,
        };
        let entry = groovist_core::scan::Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        app.db().store_track("f", &entry, &track).unwrap();
    }

    #[test]
    fn lengths_choose_between_releases_whose_titles_all_match() {
        let app = app_named("fix-lengths");
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store(&app, "A/1.flac", "one", "1");
        store(&app, "A/2.flac", "two", "2");
        app.regroup().unwrap();
        let id = app
            .albums(AlbumSort::Title, true)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.albums)
            .next()
            .unwrap()
            .id;
        // "far" is first and its titles match, but a later one fits on lengths too.
        let f = fake(vec![
            ok(SEARCH),
            ok(&release("far", [190_000, 100_000])),
            ok(&release("r1", [100_000, 100_000])),
        ]);
        app.set_fetcher(f.clone());
        all_on(&app, "");
        let c = app.fix_candidates(id, false).unwrap();
        assert_eq!(c[0].id, "r1", "fits on both");
        assert!(c[0].sure && c[1].sure, "both sure on titles");
        assert_eq!(c[1].id, "far");
        assert_eq!(
            f.asked.lock().unwrap().len(),
            3,
            "searched, then both looked up"
        );
    }

    #[test]
    fn a_release_by_another_artist_is_never_sure() {
        let app = app_named("fix-other-artist");
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store(&app, "A/1.flac", "one", "1");
        store(&app, "A/2.flac", "two", "2");
        app.regroup().unwrap();
        let id = app
            .albums(AlbumSort::Title, true)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.albums)
            .next()
            .unwrap()
            .id;
        // Nothing by the band; the title alone finds someone else's, a perfect fit.
        let other = r#"{"releases":[{"id":"x","score":100,"title":"hits","track-count":2,
          "artist-credit":[{"name":"Someone Else","joinphrase":"","artist":{"id":"z","sort-name":"Else"}}],"media":[]}]}"#;
        app.set_fetcher(fake(vec![
            ok(r#"{"releases":[]}"#),
            ok(other),
            ok(&release("x", [100_000, 100_000])),
        ]));
        all_on(&app, "");
        let c = app.fix_candidates(id, false).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].titles_matched, c[0].sure), (Some(2), false));
    }

    #[test]
    fn an_album_is_matched_previewed_and_fixed() {
        let app = app_named("fix");
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store(&app, "A/1.flac", "one", "1");
        store(&app, "A/2.flac", "two", "2");
        app.regroup().unwrap();
        let album = |app: &App| {
            app.albums(AlbumSort::Title, true)
                .unwrap()
                .into_iter()
                .flat_map(|s| s.albums)
                .next()
                .unwrap()
        };
        let id = album(&app).id;
        let png = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data/cover.png"),
        )
        .unwrap();
        let f = fake(vec![
            ok(SEARCH),
            // Merged away since the search: listed without its lengths.
            crate::net::Fetched {
                status: 404,
                location: None,
                body: Vec::new(),
            },
            ok(&release("r1", [101_000, 99_000])),
            crate::net::Fetched {
                status: 200,
                location: None,
                body: png,
            },
        ]);
        app.set_fetcher(f.clone());
        all_on(&app, "");
        let c = app.fix_candidates(id, false).unwrap();
        let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["r1", "far", "big"], "looked-up lengths first");
        assert_eq!(c[0].most_off_ms, Some(1000));
        assert_eq!(c[1].most_off_ms, None, "its lookup failed");
        assert_eq!(c[2].most_off_ms, None, "not looked up");
        assert_eq!(f.asked.lock().unwrap().len(), 3);

        let p = app.fix_preview(id, "r1".into()).unwrap().unwrap();
        let asked = f.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 4, "the release's kept answer, then its cover");
        assert_eq!(
            asked[3].0,
            "https://coverartarchive.org/release/r1/front-1200"
        );
        let cover = p.cover_path.clone().unwrap();
        assert_eq!(p.album[0].now.as_deref(), Some("hits"));
        assert_eq!(p.album[0].new, "Hits!");
        assert_eq!(
            (
                p.tracks[1].now_title.as_str(),
                p.tracks[1].new_title.as_str()
            ),
            ("two", "Two")
        );

        let w = app.fix_album(id, "r1".into(), true).unwrap().unwrap();
        assert_eq!(f.asked.lock().unwrap().len(), 4, "the cover kept too");
        assert_eq!(w.failed, 0);
        let fixed = album(&app);
        assert_eq!(
            (fixed.title.as_str(), fixed.artist.as_str()),
            ("Hits!", "Band")
        );
        let tracks = app.db().local_tracks(fixed.id).unwrap();
        assert_eq!(tracks[0].tags["MUSICBRAINZ_ALBUMID"], ["r1"]);
        assert_eq!(tracks[0].tags["ORIGINALDATE"], ["1999"]);
        assert_eq!(tracks[1].tags["TITLE"], ["Two"]);
        assert_eq!(
            fixed.cover_path.as_deref(),
            Some(cover.as_str()),
            "the cover shows"
        );
        // `search again`: the listed releases' kept answers and covers are asked again.
        app.set_fetcher(fake(vec![
            ok(SEARCH),
            ok(&release("far", [190_000, 100_000])),
            ok(&release("r1", [101_000, 99_000])),
        ]));
        assert_eq!(app.fix_candidates(id, true).unwrap().len(), 3);
        let cover_url = groovist_core::musicbrainz::front_cover_url("r1");
        assert_eq!(app.db().cached(&cover_url).unwrap(), None);
    }
}
