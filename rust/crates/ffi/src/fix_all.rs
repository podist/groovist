// SPDX-License-Identifier: MIT
//! `fix all` (MET-6, MET-7): `update album info` for every album with a gap, in the background,
//! into a list the user reviews: the sure matches checked, the rest not. Nothing changes
//! until they apply it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use groovist_core::musicbrainz::GapAlbum;

use crate::edit::FileWrites;
use crate::fix::FixCandidate;
use crate::net::NetError;
use crate::{App, AppError};

/// One album looked at: the release that best matches it, if any.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FixAllItem {
    /// One of its tracks: what finds the album again, and names it to apply.
    pub track: i64,
    pub title: String,
    pub artist: String,
    /// The release, if one has as many tracks.
    pub release: Option<FixCandidate>,
    /// Every title matches, or every length is within two seconds: checked to apply.
    pub sure: bool,
}

/// How a `fix all` run is going, or went.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FixAllState {
    pub running: bool,
    /// Albums with gaps when it started.
    pub total: u32,
    /// Of those, how many have been looked at.
    pub looked_at: u32,
    /// Of those, how many MusicBrainz couldn't be asked about (listed nowhere: run it
    /// again later, and the rest come from kept answers).
    pub unasked: u32,
    /// Those looked at, but not yet applied.
    pub items: Vec<FixAllItem>,
}

/// What applying a `fix all` list did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FixAllApplied {
    /// Albums fixed.
    pub fixed: u32,
    /// Albums not fixed: they changed since, or MusicBrainz couldn't be asked.
    pub skipped: u32,
    pub writes: FileWrites,
}

/// The run's state, and its stop signal.
#[derive(Default)]
pub(crate) struct FixAll {
    state: Mutex<FixAllState>,
    stop: AtomicBool,
}

impl FixAll {
    fn state(&self) -> std::sync::MutexGuard<'_, FixAllState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl App {
    /// Starts looking up every album with a gap, in the background; `false` if a run is
    /// already going. Its list starts again empty.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn fix_all_start(self: Arc<Self>) -> Result<bool, AppError> {
        let albums = {
            let mut state = self.fix_all.state();
            if state.running {
                return Ok(false);
            }
            let albums = self.db().albums_with_gaps()?;
            *state = FixAllState {
                running: true,
                total: u32::try_from(albums.len()).unwrap_or(u32::MAX),
                ..FixAllState::default()
            };
            albums
        };
        self.fix_all.stop.store(false, Ordering::Relaxed);
        std::thread::spawn(move || self.fix_all_run(&albums));
        Ok(true)
    }

    /// Stops a run after the album it's on; its list so far stays.
    pub fn fix_all_stop(&self) {
        self.fix_all.stop.store(true, Ordering::Relaxed);
    }

    /// How the run is going, with its list.
    pub fn fix_all_state(&self) -> FixAllState {
        self.fix_all.state().clone()
    }

    /// Applies the releases listed for the albums of `tracks` (items' `track`), each as
    /// `update album info` would with its front cover, if any. Applied items leave the list,
    /// and those that no longer fit; those MusicBrainz or the Cover Art Archive couldn't
    /// be asked about stay, to apply again.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn fix_all_apply(&self, tracks: Vec<i64>) -> Result<FixAllApplied, AppError> {
        let chosen: Vec<(i64, String)> = self
            .fix_all
            .state()
            .items
            .iter()
            .filter(|i| tracks.contains(&i.track))
            .filter_map(|i| i.release.as_ref().map(|r| (i.track, r.id.clone())))
            .collect();
        let mut done = FixAllApplied {
            fixed: 0,
            skipped: 0,
            writes: FileWrites::NONE,
        };
        for (track, release) in chosen {
            // Albums regroup as others are fixed: the track finds this one.
            let album = self.db().album_of_track(track)?;
            let gone = match album.map(|album| self.fix_with_cover(album, &release)) {
                Some(Ok(Some(writes))) => {
                    done.fixed += 1;
                    done.writes.add(&writes);
                    true
                }
                Some(Err(_)) => {
                    done.skipped += 1;
                    false
                }
                None | Some(Ok(None)) => {
                    done.skipped += 1;
                    true
                }
            };
            if gone {
                self.fix_all.state().items.retain(|i| i.track != track);
            }
        }
        Ok(done)
    }
}

impl App {
    /// Looks up each of `albums` in turn, until told to stop or online requests go off.
    fn fix_all_run(&self, albums: &[GapAlbum]) {
        for album in albums {
            if self.fix_all.stop.load(Ordering::Relaxed) {
                break;
            }
            let item = self.fix_all_item(album);
            if matches!(item, Err(NetError::Off)) {
                break;
            }
            let mut state = self.fix_all.state();
            state.looked_at += 1;
            match item {
                Ok(Some(item)) => state.items.push(item),
                // Regrouped away since the run started.
                Ok(None) => {}
                Err(_) => state.unasked += 1,
            }
        }
        self.fix_all.state().running = false;
    }

    /// The best release for `album`: the one it's already tagged with if that's among
    /// those compared, else the closest lengths, else the first with as many tracks.
    fn fix_all_item(&self, album: &GapAlbum) -> Result<Option<FixAllItem>, NetError> {
        let (id, tagged, count) = {
            let db = self.db();
            let Some(id) = db.album_of_track(album.track).map_err(AppError::from)? else {
                return Ok(None);
            };
            let tagged = db
                .album_identity(id)
                .map_err(AppError::from)?
                .and_then(|i| i.mb_release_id);
            let count = db.local_tracks(id).map_err(AppError::from)?.len();
            (id, tagged, count)
        };
        let candidates = self.fix_candidates(id, false)?;
        // Looked up, best first (see `fix_candidates`); the one it's tagged with if it's
        // as good as the best.
        let compared: Vec<&FixCandidate> = candidates
            .iter()
            .filter(|c| c.titles_matched.is_some())
            .collect();
        let rank = |c: &FixCandidate| (c.sure, c.titles_matched);
        let release = compared
            .iter()
            .find(|c| tagged.as_deref() == Some(c.id.as_str()) && rank(c) == rank(compared[0]))
            .or_else(|| compared.first())
            .copied()
            .or_else(|| {
                candidates
                    .iter()
                    .find(|c| usize::try_from(c.track_count).is_ok_and(|n| n == count))
            })
            .cloned();
        Ok(Some(FixAllItem {
            track: album.track,
            title: album.title.clone(),
            artist: album.artist.clone(),
            sure: release.as_ref().is_some_and(|r| r.sure),
            release,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::fix::tests::{release, store, store_in};
    use crate::net::tests::{all_on, fake, ok};
    use crate::tests::app_named;
    use crate::{AlbumSort, App, MusicFolder};

    fn wait(app: &App) -> super::FixAllState {
        let start = Instant::now();
        loop {
            let state = app.fix_all_state();
            if !state.running {
                return state;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn albums_with_gaps_are_looked_up_listed_and_applied() {
        let app = Arc::new(app_named("fix-all"));
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store(&app, "A/1.flac", "one", "1");
        store(&app, "A/2.flac", "two", "2");
        app.regroup().unwrap();
        let search = r#"{"releases":[
          {"id":"r1","score":100,"title":"Hits","track-count":2,"artist-credit":[{"name":"band","joinphrase":"","artist":{"id":"a1","sort-name":"band"}}],"media":[]}
        ]}"#;
        app.set_fetcher(fake(vec![
            ok(search),
            ok(&release("r1", [100_500, 99_000])),
            // The cover, when applied.
            crate::net::Fetched {
                status: 404,
                location: None,
                body: Vec::new(),
            },
        ]));
        all_on(&app, "");
        assert!(Arc::clone(&app).fix_all_start().unwrap());
        let state = wait(&app);
        assert_eq!((state.total, state.looked_at, state.unasked), (1, 1, 0));
        let item = &state.items[0];
        assert_eq!(item.release.as_ref().unwrap().id, "r1");
        assert!(item.sure, "lengths within a second");
        let applied = app.fix_all_apply(vec![item.track]).unwrap();
        assert_eq!((applied.fixed, applied.skipped), (1, 0));
        assert_eq!(app.fix_all_state().items, [], "applied: off the list");
        let titles: Vec<String> = app
            .albums(AlbumSort::Title, true)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.albums)
            .map(|a| a.title)
            .collect();
        assert_eq!(titles, ["Hits!"]);
        // Still lacks a cover (the release's couldn't be had): looked at again, from
        // kept answers, and applying it again changes nothing more.
        assert!(Arc::clone(&app).fix_all_start().unwrap());
        assert_eq!(wait(&app).looked_at, 1);
    }

    #[test]
    fn an_album_whose_cover_cant_be_had_stays_to_apply_again() {
        let app = Arc::new(app_named("fix-all-cover"));
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store(&app, "A/1.flac", "one", "1");
        store(&app, "A/2.flac", "two", "2");
        app.regroup().unwrap();
        let search = r#"{"releases":[
          {"id":"r1","score":100,"title":"Hits","track-count":2,"artist-credit":[{"name":"band","joinphrase":"","artist":{"id":"a1","sort-name":"band"}}],"media":[]}
        ]}"#;
        // The cover: no answer (the app in the background).
        app.set_fetcher(fake(vec![
            ok(search),
            ok(&release("r1", [100_000, 100_000])),
        ]));
        all_on(&app, "");
        assert!(Arc::clone(&app).fix_all_start().unwrap());
        let item = wait(&app).items[0].clone();
        let applied = app.fix_all_apply(vec![item.track]).unwrap();
        assert_eq!((applied.fixed, applied.skipped), (0, 1));
        assert_eq!(
            app.fix_all_state().items,
            std::slice::from_ref(&item),
            "still listed"
        );
        // Back: it applies, without a cover the archive doesn't have.
        app.set_fetcher(fake(vec![crate::net::Fetched {
            status: 404,
            location: None,
            body: Vec::new(),
        }]));
        let applied = app.fix_all_apply(vec![item.track]).unwrap();
        assert_eq!((applied.fixed, applied.skipped), (1, 0));
        assert_eq!(app.fix_all_state().items, []);
    }

    #[test]
    fn a_run_stops_when_online_requests_go_off() {
        let app = Arc::new(app_named("fix-all-off"));
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store_in(&app, "A/1.flac", "hits", "one", "1");
        store_in(&app, "B/1.flac", "more", "uno", "1");
        app.regroup().unwrap();
        app.set_fetcher(fake(Vec::new()));
        assert!(Arc::clone(&app).fix_all_start().unwrap());
        let state = wait(&app);
        assert_eq!((state.total, state.looked_at), (2, 0), "off: it stops");
        // Stopped: it ends after the album it's on.
        all_on(&app, "");
        assert!(Arc::clone(&app).fix_all_start().unwrap());
        app.fix_all_stop();
        assert!(wait(&app).looked_at <= 1);
        // Unreachable: each album counted, none listed.
        all_on(&app, "");
        assert!(Arc::clone(&app).fix_all_start().unwrap());
        let state = wait(&app);
        assert_eq!((state.total, state.looked_at, state.unasked), (2, 2, 2));
    }
}
