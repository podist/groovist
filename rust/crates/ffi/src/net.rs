// SPDX-License-Identifier: MIT
//! Online requests (PRV-2 to PRV-7, ONL-1 to ONL-3). Kotlin fetches, with the platform's
//! TLS and proxy support (decisions table); every rule is here: whether a feature is on,
//! which hosts it may ask, MusicBrainz's rate, redirects, the cache and the log.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use groovist_core::net::{self, Feature};

use crate::{App, AppError};

/// The User-Agent MusicBrainz asks for: the app, its version and its project page (ONL-2).
const USER_AGENT: &str = concat!(
    "groovist/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/podist/groovist )"
);

/// MusicBrainz's rate limit: one request a second (ONL-2).
const MUSICBRAINZ_GAP: Duration = Duration::from_secs(1);

/// The least time between requests to `VideoLAN`'s mirror: it states no limit, so a polite
/// four a second.
const MIRROR_GAP: Duration = Duration::from_millis(250);

/// The most redirects one request follows.
const REDIRECTS: usize = 5;

/// How often a busy answer (503: MusicBrainz is over its limits, or its search is
/// overloaded) is asked again, and after how long the first time; each wait doubles
/// (1 + 2 + 4 + 8 s).
const RETRIES: u32 = 4;
#[cfg(not(test))]
const RETRY_AFTER: Duration = Duration::from_secs(1);
#[cfg(test)]
const RETRY_AFTER: Duration = Duration::from_millis(1);

/// Fetches for Rust (only the standard flavour gives one: the offline one has no network).
#[uniffi::export(with_foreign)]
pub trait Fetcher: Send + Sync {
    /// GETs `url` with `user_agent` as its User-Agent and no other header beyond the
    /// platform's, through `proxy` (`socks://host:port` or `http://host:port`) if given,
    /// without following redirects.
    fn fetch(&self, url: String, user_agent: String, proxy: Option<String>) -> Fetched;
}

/// A fetch's answer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Fetched {
    /// The HTTP status; 0 if there was no answer.
    pub status: u16,
    /// A redirect's target.
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// Why a request wasn't answered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum NetError {
    /// Online features, or this one, are off; or this build has no network.
    #[error("online features are off")]
    Off,
    /// No answer: no network, or the host couldn't be reached.
    #[error("no answer")]
    Unreachable,
    /// An answer other than a success.
    #[error("answered {code}")]
    Status { code: u16 },
    /// A redirect to a host the feature may not ask, or a URL that isn't plain https.
    #[error("not an allowed address")]
    NotAllowed,
    #[error("{0}")]
    App(String),
}

impl From<AppError> for NetError {
    fn from(e: AppError) -> Self {
        Self::App(e.to_string())
    }
}

/// The online settings (ONL-1, PRV-7).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own in settings › online"
)]
pub struct OnlineSettings {
    /// The master switch.
    pub online: bool,
    pub album_lookups: bool,
    pub covers: bool,
    /// An artist's `about`: bio and links (ONL-5, ONL-7).
    pub artist_info: bool,
    /// An artist's photo (ONL-5).
    pub artist_photos: bool,
    /// The playing song's lyrics, while shown (ONL-11).
    pub lyrics: bool,
    /// `socks://host:port` or `http://host:port`; empty: none.
    pub proxy: String,
    /// Album lookups go to `VideoLAN`'s `MusicBrainz` mirror, not `MusicBrainz` itself.
    pub mirror: bool,
}

/// One logged request (PRV-6).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoggedRequest {
    pub at_ms: i64,
    pub host: String,
    pub what: String,
    /// The HTTP status; 0 if there was no answer.
    pub status: u16,
}

/// What [`App`] keeps for requests.
#[derive(Default)]
pub(crate) struct Net {
    fetcher: Mutex<Option<Arc<dyn Fetcher>>>,
    /// When MusicBrainz was last asked; held through a request, so they go one at a time.
    musicbrainz: Mutex<Option<Instant>>,
}

/// Whether `proxy` is empty or `socks://host:port` / `http://host:port`.
fn proxy_ok(proxy: &str) -> bool {
    if proxy.is_empty() {
        return true;
    }
    let Some(rest) = proxy
        .strip_prefix("socks://")
        .or_else(|| proxy.strip_prefix("http://"))
    else {
        return false;
    };
    rest.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
            && port.parse::<u16>().is_ok_and(|p| p > 0)
    })
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[uniffi::export]
impl App {
    /// Gives Rust the fetcher (the standard flavour's Application, at start).
    pub fn set_fetcher(&self, fetcher: Arc<dyn Fetcher>) {
        *self
            .net
            .fetcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(fetcher);
    }

    /// Whether this build can go online at all (the offline flavour can't, PRV-8).
    #[must_use]
    pub fn can_go_online(&self) -> bool {
        self.net
            .fetcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// The online settings; everything off by default (PRV-2).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn online_settings(&self) -> Result<OnlineSettings, AppError> {
        let db = self.db();
        let on = |key| -> Result<bool, AppError> { Ok(db.setting(key)?.as_deref() == Some("1")) };
        Ok(OnlineSettings {
            online: on(net::ONLINE)?,
            album_lookups: on(Feature::AlbumLookups.key())?,
            covers: on(Feature::Covers.key())?,
            artist_info: on(Feature::ArtistInfo.key())?,
            artist_photos: on(Feature::ArtistPhotos.key())?,
            lyrics: on(Feature::Lyrics.key())?,
            proxy: db.setting(net::PROXY)?.unwrap_or_default(),
            mirror: on(net::MIRROR)?,
        })
    }

    /// Stores the online settings; false (nothing stored) if the proxy isn't
    /// `socks://host:port` or `http://host:port`.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn set_online_settings(&self, settings: OnlineSettings) -> Result<bool, AppError> {
        let proxy = settings.proxy.trim();
        if !proxy_ok(proxy) {
            return Ok(false);
        }
        let mut db = self.db();
        let flag = |b: bool| if b { "1" } else { "0" };
        db.set_setting(net::ONLINE, flag(settings.online))?;
        db.set_setting(Feature::AlbumLookups.key(), flag(settings.album_lookups))?;
        db.set_setting(Feature::Covers.key(), flag(settings.covers))?;
        db.set_setting(Feature::ArtistInfo.key(), flag(settings.artist_info))?;
        db.set_setting(Feature::ArtistPhotos.key(), flag(settings.artist_photos))?;
        db.set_setting(Feature::Lyrics.key(), flag(settings.lyrics))?;
        db.set_setting(net::PROXY, proxy)?;
        db.set_setting(net::MIRROR, flag(settings.mirror))?;
        // The artists list shows Commons photos only while artist photos are on (ONL-5).
        if !(settings.online && settings.artist_info && settings.artist_photos) {
            db.forget_artist_photos()?;
        }
        Ok(true)
    }

    /// Every request made, newest first (PRV-6).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn request_log(&self) -> Result<Vec<LoggedRequest>, AppError> {
        Ok(self
            .db()
            .request_log()?
            .into_iter()
            .map(|l| LoggedRequest {
                at_ms: l.at_ms,
                host: l.host,
                what: l.what,
                status: l.status,
            })
            .collect())
    }
}

impl App {
    /// `url`'s answer for `feature`: the kept one unless `refresh` (ONL-3), else fetched if
    /// the feature is on, following redirects only to hosts it may ask, each request logged.
    pub(crate) fn get(
        &self,
        feature: Feature,
        url: &str,
        refresh: bool,
    ) -> Result<Vec<u8>, NetError> {
        let settings = self.online_settings()?;
        let on = match feature {
            Feature::AlbumLookups => settings.album_lookups,
            Feature::Covers => settings.covers,
            Feature::ArtistInfo => settings.artist_info,
            Feature::ArtistPhotos => settings.artist_photos,
            Feature::Lyrics => settings.lyrics,
        };
        if !(settings.online && on) {
            return Err(NetError::Off);
        }
        if !refresh && let Some(body) = self.db().cached(url).map_err(AppError::from)? {
            return Ok(body);
        }
        let fetcher = self
            .net
            .fetcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(NetError::Off)?;
        let proxy = (!settings.proxy.is_empty()).then_some(settings.proxy);
        let mut at = url.to_owned();
        let mut retries = 0;
        let mut hops = 0;
        while hops <= REDIRECTS {
            let (host, what) = net::split_url(&at).ok_or(NetError::NotAllowed)?;
            if !feature.allows(host, settings.mirror) {
                return Err(NetError::NotAllowed);
            }
            let gap = match host {
                net::MUSICBRAINZ => Some(MUSICBRAINZ_GAP),
                net::VIDEOLAN_MIRROR => Some(MIRROR_GAP),
                _ => None,
            };
            let answer = if let Some(gap) = gap {
                let mut last = self
                    .net
                    .musicbrainz
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(wait) = last.and_then(|t| gap.checked_sub(t.elapsed())) {
                    std::thread::sleep(wait);
                }
                let answer = fetcher.fetch(at.clone(), USER_AGENT.to_owned(), proxy.clone());
                *last = Some(Instant::now());
                answer
            } else {
                fetcher.fetch(at.clone(), USER_AGENT.to_owned(), proxy.clone())
            };
            self.db()
                .log_request(now_ms(), host, what, answer.status)
                .map_err(AppError::from)?;
            match answer.status {
                0 => return Err(NetError::Unreachable),
                200 => {
                    self.db()
                        .cache(url, &answer.body, now_ms())
                        .map_err(AppError::from)?;
                    return Ok(answer.body);
                }
                301 | 302 | 303 | 307 | 308 => {
                    at = answer.location.ok_or(NetError::NotAllowed)?;
                    hops += 1;
                }
                503 if retries < RETRIES => {
                    std::thread::sleep(RETRY_AFTER * 2u32.pow(retries));
                    retries += 1;
                }
                code => return Err(NetError::Status { code }),
            }
        }
        Err(NetError::NotAllowed)
    }
}

impl App {
    /// The `MusicBrainz` server album lookups go to.
    pub(crate) fn musicbrainz_host(&self) -> Result<&'static str, AppError> {
        Ok(if self.db().setting(net::MIRROR)?.as_deref() == Some("1") {
            net::VIDEOLAN_MIRROR
        } else {
            net::MUSICBRAINZ
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::app_named;

    /// Answers from a list, noting what it was asked.
    pub(crate) struct Fake {
        answers: Mutex<Vec<Fetched>>,
        pub(crate) asked: Mutex<Vec<(String, String, Option<String>)>>,
    }

    impl Fetcher for Fake {
        fn fetch(&self, url: String, user_agent: String, proxy: Option<String>) -> Fetched {
            self.asked.lock().unwrap().push((url, user_agent, proxy));
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                Fetched {
                    status: 0,
                    location: None,
                    body: Vec::new(),
                }
            } else {
                answers.remove(0)
            }
        }
    }

    pub(crate) fn fake(answers: Vec<Fetched>) -> Arc<Fake> {
        Arc::new(Fake {
            answers: Mutex::new(answers),
            asked: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn ok(body: &str) -> Fetched {
        Fetched {
            status: 200,
            location: None,
            body: body.as_bytes().to_vec(),
        }
    }

    fn to(location: &str) -> Fetched {
        Fetched {
            status: 307,
            location: Some(location.to_owned()),
            body: Vec::new(),
        }
    }

    pub(crate) fn all_on(app: &App, proxy: &str) {
        let s = OnlineSettings {
            online: true,
            album_lookups: true,
            covers: true,
            artist_info: true,
            artist_photos: true,
            lyrics: true,
            proxy: proxy.to_owned(),
            mirror: false,
        };
        assert!(app.set_online_settings(s).unwrap());
    }

    const MB: &str = "https://musicbrainz.org/ws/2/release/x?fmt=json";

    #[test]
    fn album_lookups_can_go_to_videolans_mirror() {
        let app = app_named("net-mirror");
        app.set_fetcher(fake(Vec::new()));
        all_on(&app, "");
        assert_eq!(app.musicbrainz_host().unwrap(), "musicbrainz.org");
        let mut s = app.online_settings().unwrap();
        s.mirror = true;
        assert!(app.set_online_settings(s).unwrap());
        assert!(app.online_settings().unwrap().mirror);
        assert_eq!(app.musicbrainz_host().unwrap(), "mb.videolan.org");
        let f = fake(vec![ok("a"), ok("b")]);
        app.set_fetcher(f.clone());
        let start = Instant::now();
        for path in ["x", "y"] {
            let url = format!("https://mb.videolan.org/ws/2/release/{path}?fmt=json");
            app.get(Feature::AlbumLookups, &url, false).unwrap();
        }
        let took = start.elapsed();
        assert!(took >= MIRROR_GAP && took < MUSICBRAINZ_GAP, "{took:?}");
        assert_eq!(f.asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn nothing_is_asked_until_online_and_the_feature_are_on() {
        let app = app_named("net-off");
        let f = fake(vec![ok("a")]);
        app.set_fetcher(f.clone());
        assert!(app.can_go_online());
        assert_eq!(
            app.get(Feature::AlbumLookups, MB, false),
            Err(NetError::Off)
        );
        let mut s = app.online_settings().unwrap();
        s.online = true;
        s.covers = true;
        assert!(app.set_online_settings(s.clone()).unwrap());
        assert_eq!(
            app.get(Feature::AlbumLookups, MB, false),
            Err(NetError::Off),
            "its own switch"
        );
        assert!(f.asked.lock().unwrap().is_empty());
        s.proxy = "ftp://x:1".into();
        assert!(!app.set_online_settings(s).unwrap());
        assert_eq!(app.request_log().unwrap(), []);
    }

    #[test]
    fn an_offline_build_never_asks() {
        let app = app_named("net-offline");
        all_on(&app, "");
        assert!(!app.can_go_online());
        assert_eq!(
            app.get(Feature::AlbumLookups, MB, false),
            Err(NetError::Off)
        );
    }

    #[test]
    fn answers_are_kept_logged_and_refreshed() {
        let app = app_named("net-kept");
        let f = fake(vec![ok("a"), ok("b")]);
        app.set_fetcher(f.clone());
        all_on(&app, "socks://127.0.0.1:9050");
        assert_eq!(app.get(Feature::AlbumLookups, MB, false).unwrap(), b"a");
        assert_eq!(
            app.get(Feature::AlbumLookups, MB, false).unwrap(),
            b"a",
            "kept"
        );
        let started = Instant::now();
        assert_eq!(app.get(Feature::AlbumLookups, MB, true).unwrap(), b"b");
        assert!(
            started.elapsed() >= Duration::from_millis(900),
            "a second apart"
        );
        let asked = f.asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(asked[0].1.starts_with("groovist/"));
        assert_eq!(asked[0].2.as_deref(), Some("socks://127.0.0.1:9050"));
        let log = app.request_log().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(
            (log[0].host.as_str(), log[0].what.as_str(), log[0].status),
            ("musicbrainz.org", "/ws/2/release/x?fmt=json", 200)
        );
    }

    #[test]
    fn redirects_go_only_to_allowed_hosts() {
        let app = app_named("net-redirects");
        let caa = "https://coverartarchive.org/release/x/front-500";
        let f = fake(vec![
            to("https://archive.org/download/x/front.jpg"),
            to("https://ia800.us.archive.org/x/front.jpg"),
            ok("jpeg"),
            to("https://tracker.example.com/x.jpg"),
            Fetched {
                status: 404,
                location: None,
                body: Vec::new(),
            },
        ]);
        app.set_fetcher(f.clone());
        all_on(&app, "");
        assert_eq!(app.get(Feature::Covers, caa, false).unwrap(), b"jpeg");
        assert_eq!(app.request_log().unwrap().len(), 3, "every hop logged");
        assert_eq!(
            app.get(Feature::Covers, caa, true),
            Err(NetError::NotAllowed)
        );
        assert_eq!(
            app.get(Feature::Covers, caa, true),
            Err(NetError::Status { code: 404 })
        );
        assert_eq!(
            app.get(Feature::Covers, caa, true),
            Err(NetError::Unreachable)
        );
        assert_eq!(
            app.get(Feature::Covers, MB, true),
            Err(NetError::NotAllowed),
            "not its host"
        );
        assert_eq!(
            app.get(Feature::Covers, caa, false).unwrap(),
            b"jpeg",
            "still kept"
        );
    }

    #[test]
    fn a_busy_answer_is_asked_again_four_times() {
        let app = app_named("net-busy");
        let busy = || Fetched {
            status: 503,
            location: None,
            body: Vec::new(),
        };
        app.set_fetcher(fake(vec![
            busy(),
            busy(),
            busy(),
            busy(),
            ok("a"),
            busy(),
            busy(),
            busy(),
            busy(),
            busy(),
        ]));
        all_on(&app, "");
        assert_eq!(
            app.get(Feature::Covers, "https://coverartarchive.org/a", false)
                .unwrap(),
            b"a"
        );
        assert_eq!(
            app.get(Feature::Covers, "https://coverartarchive.org/b", false),
            Err(NetError::Status { code: 503 })
        );
        assert_eq!(app.request_log().unwrap().len(), 10, "every try logged");
    }

    #[test]
    fn proxies_are_checked() {
        assert!(proxy_ok(""));
        assert!(proxy_ok("socks://localhost:9050"));
        assert!(proxy_ok("http://10.0.0.2:8118"));
        assert!(!proxy_ok("socks://localhost"));
        assert!(!proxy_ok("socks://:9050"));
        assert!(!proxy_ok("http://h:0"));
        assert!(!proxy_ok("h:80"));
    }
}
