// SPDX-License-Identifier: MIT
//! An artist's `about` online (ONL-5, ONL-7 to ONL-9, OSS-3): bio, photo and official
//! links, asked for when the page opens and kept until `search again`.

use groovist_core::artist_info::{self as ai, LinkKind};
use groovist_core::net::Feature;

use crate::net::NetError;
use crate::{App, AppError};

/// What a link is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ArtistLinkKind {
    Homepage,
    Bandcamp,
    Store,
    Tickets,
}

impl From<LinkKind> for ArtistLinkKind {
    fn from(k: LinkKind) -> Self {
        match k {
            LinkKind::Homepage => Self::Homepage,
            LinkKind::Bandcamp => Self::Bandcamp,
            LinkKind::Store => Self::Store,
            LinkKind::Tickets => Self::Tickets,
        }
    }
}

/// An official link, with the domain it shows (ONL-8).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistLink {
    pub kind: ArtistLinkKind,
    pub url: String,
    pub domain: String,
}

/// The artist's photo from Commons, with its credit (OSS-3).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistPhoto {
    pub image: Vec<u8>,
    /// Empty if Commons doesn't say.
    pub author: String,
    /// Empty if Commons doesn't say.
    pub licence: String,
    pub page_url: String,
}

/// What artist info found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistInfo {
    /// Whether `MusicBrainz` knows the artist; if not, nothing else is here.
    pub found: bool,
    /// The Wikipedia summary, and its article (CC BY-SA, OSS-3).
    pub bio: Option<String>,
    pub bio_url: Option<String>,
    /// With artist photos on.
    pub photo: Option<ArtistPhoto>,
    pub links: Vec<ArtistLink>,
    /// Where `tour dates` goes (ONL-9).
    pub tour_dates: Option<String>,
}

impl ArtistInfo {
    fn unknown() -> Self {
        Self {
            found: false,
            bio: None,
            bio_url: None,
            photo: None,
            links: Vec::new(),
            tour_dates: None,
        }
    }
}

#[uniffi::export]
impl App {
    /// Album artist `artist`'s info online; none if there's no such artist. `lang` is the
    /// phone's language, for Wikipedia (English if it has no article in it); `refresh`
    /// asks again rather than use kept answers (ONL-3). Only `MusicBrainz` failing fails
    /// it: the bio, photo and links each come if they can.
    ///
    /// # Errors
    /// If artist info is off, or `MusicBrainz` can't be asked or answers oddly.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn artist_info(
        &self,
        artist: i64,
        lang: String,
        refresh: bool,
    ) -> Result<Option<ArtistInfo>, NetError> {
        let Some(lookup) = self.db().artist_lookup(artist).map_err(AppError::from)? else {
            return Ok(None);
        };
        let host = self.musicbrainz_host()?;
        let mbid = match (lookup.mbid, lookup.album) {
            (Some(id), _) => Some(id),
            (None, Some(album)) => {
                let url = ai::release_group_search_url(host, &lookup.name, &album);
                let body = self.get(Feature::ArtistInfo, &url, refresh)?;
                ai::artist_from_search(&body, &lookup.name, &album)?
            }
            (None, None) => None,
        };
        let Some(mbid) = mbid else {
            self.keep_photo(&lookup.name, Photo::None)?;
            return Ok(Some(ArtistInfo::unknown()));
        };
        let body = self.get(Feature::ArtistInfo, &ai::artist_url(host, &mbid), refresh)?;
        let mb = ai::artist(&body)?;
        // Wikidata's answer: none if it has no item; an error if it couldn't be had.
        let item: Result<Option<ai::WikidataItem>, ()> = match mb.wikidata.as_deref() {
            None => Ok(None),
            Some(q) => self
                .get(Feature::ArtistInfo, &ai::wikidata_url(q, &lang), refresh)
                .ok()
                .and_then(|body| ai::wikidata(&body, q, &lang).ok())
                .map(Some)
                .ok_or(()),
        };
        let summary = item
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .and_then(|i| i.article.as_ref())
            .and_then(|(l, title)| {
                let body = self
                    .get(Feature::ArtistInfo, &ai::summary_url(l, title), refresh)
                    .ok()?;
                ai::summary(&body).ok().flatten()
            });
        let photo = match &item {
            Err(()) => Photo::Failed,
            Ok(item) => match item.as_ref().and_then(|i| i.image.as_deref()) {
                None => Photo::None,
                Some(file) => self.photo(file, refresh),
            },
        };
        self.keep_photo(&lookup.name, photo.clone())?;
        let item = item.ok().flatten();
        let photo = match photo {
            Photo::Found(p) => Some(p),
            Photo::None | Photo::Failed => None,
        };
        let links = ai::links(&mb, item.as_ref().and_then(|i| i.website.as_deref()));
        Ok(Some(ArtistInfo {
            found: true,
            bio: summary.as_ref().map(|s| s.text.clone()),
            bio_url: summary.map(|s| s.article_url),
            photo,
            tour_dates: ai::tour_dates(&links).map(|l| l.url.clone()),
            links: links
                .into_iter()
                .map(|l| ArtistLink {
                    kind: l.kind.into(),
                    url: l.url,
                    domain: l.domain,
                })
                .collect(),
        }))
    }
}

/// What artist photos found for an artist.
#[derive(Clone)]
enum Photo {
    Found(ArtistPhoto),
    /// It has none: no Wikidata item or image, or Commons has no such file.
    None,
    /// It couldn't be had (no answer, artist photos off): what's kept stays.
    Failed,
}

impl App {
    /// Commons file `file`'s thumbnail and credit.
    fn photo(&self, file: &str, refresh: bool) -> Photo {
        let Ok(body) = self.get(Feature::ArtistPhotos, &ai::commons_url(file), refresh) else {
            return Photo::Failed;
        };
        let found = match ai::commons(&body) {
            Ok(Some(found)) => found,
            Ok(None) => return Photo::None,
            Err(_) => return Photo::Failed,
        };
        let Ok(image) = self.get(Feature::ArtistPhotos, &found.thumb_url, refresh) else {
            return Photo::Failed;
        };
        Photo::Found(ArtistPhoto {
            image,
            author: found.author,
            licence: found.licence,
            page_url: found.page_url,
        })
    }

    /// Keeps, for the artists list (ONL-5), the photo found for the artist called `name`,
    /// or forgets it if it has none. Done under one hold of the library: a regroup's prune
    /// can't delete the thumbnail between its writing and its row, and artist photos
    /// turned off meanwhile keep nothing.
    fn keep_photo(&self, name: &str, photo: Photo) -> Result<(), AppError> {
        let mut db = self.db();
        let on = |key| -> Result<bool, AppError> { Ok(db.setting(key)?.as_deref() == Some("1")) };
        let photos_on = on(groovist_core::net::ONLINE)?
            && on(Feature::ArtistInfo.key())?
            && on(Feature::ArtistPhotos.key())?;
        match photo {
            Photo::Found(p) if photos_on => {
                if let Ok(hash) = self.art.store(&p.image) {
                    db.set_artist_photo(name, Some(&hash))?;
                }
            }
            Photo::None => db.set_artist_photo(name, None)?,
            Photo::Found(_) | Photo::Failed => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MusicFolder;
    use crate::fix::tests::store;
    use crate::net::Fetched;
    use crate::net::tests::{all_on, fake, ok};
    use crate::tests::app_named;

    fn data(name: &str) -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../core/tests/data/artist_info")
                .join(name),
        )
        .unwrap()
    }

    /// An app whose library has one album, "hits" by "band"; and the artist's ID.
    fn library(name: &str) -> (App, i64) {
        let app = app_named(name);
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://t".into(),
        })
        .unwrap();
        store(&app, "A/1.flac", "one", "1");
        app.regroup().unwrap();
        let id = app.artists().unwrap()[0].id;
        (app, id)
    }

    /// The search answer crediting "band" on "hits".
    fn found() -> String {
        r#"{"release-groups":[{"title":"hits","artist-credit":[
            {"name":"band","artist":{"id":"92a42e82-b36f-4308-82c1-68bad2e03c89","name":"band"}}]}]}"#
            .to_owned()
    }

    /// A real picture: the photo is thumbnailed for the artists list.
    fn picture() -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data/cover.png"),
        )
        .unwrap()
    }

    fn image() -> Fetched {
        Fetched {
            status: 200,
            location: None,
            body: picture(),
        }
    }

    #[test]
    fn an_artists_bio_photo_and_links_are_found_and_kept() {
        let (app, id) = library("artist-info");
        let f = fake(vec![
            ok(&found()),
            ok(&data("artist.json")),
            ok(&data("wikidata.json")),
            ok(&data("summary.json")),
            ok(&data("commons.json")),
            image(),
        ]);
        app.set_fetcher(f.clone());
        all_on(&app, "");
        let info = app.artist_info(id, "en".into(), false).unwrap().unwrap();
        assert!(info.found);
        assert!(
            info.bio
                .as_deref()
                .unwrap()
                .starts_with("A placeholder summary")
        );
        assert_eq!(
            info.bio_url.as_deref(),
            Some("https://en.wikipedia.org/wiki/Third_Eye_Blind")
        );
        let photo = info.photo.as_ref().unwrap();
        assert_eq!(photo.image, picture());
        assert_eq!(photo.licence, "CC BY-SA 4.0");
        let domains: Vec<&str> = info.links.iter().map(|l| l.domain.as_str()).collect();
        assert_eq!(domains, ["thirdeyeblind.com", "thirdeyeblind.bandcamp.com"]);
        assert_eq!(info.links[0].kind, ArtistLinkKind::Homepage);
        assert_eq!(
            info.tour_dates.as_deref(),
            Some("http://thirdeyeblind.com/")
        );
        let asked: Vec<String> = f
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.0.clone())
            .collect();
        assert_eq!(asked.len(), 6);
        assert!(asked[0].starts_with("https://musicbrainz.org/ws/2/release-group/"));
        assert!(asked[5].starts_with("https://thumb.wikimedia.org/"));

        // Kept: opened again, nothing is asked; `search again` asks it all again.
        assert_eq!(
            app.artist_info(id, "en".into(), false).unwrap().unwrap(),
            info
        );
        assert_eq!(f.asked.lock().unwrap().len(), 6);
        assert!(
            app.artist_info(id, "en".into(), true).is_err(),
            "no answers left"
        );
        assert_eq!(app.artist_info(id + 100, "en".into(), false).unwrap(), None);

        // The artists list shows the photo, having no image of its own, until artist
        // photos go off.
        let shown = app.artists().unwrap()[0].image_path.clone().unwrap();
        assert!(std::path::Path::new(&shown).exists());
        // Asked again: Commons not answering keeps it; Commons having no such file
        // forgets it.
        let again = |commons: Fetched| {
            app.set_fetcher(fake(vec![
                ok(&found()),
                ok(&data("artist.json")),
                ok(&data("wikidata.json")),
                ok(&data("summary.json")),
                commons,
            ]));
            app.artist_info(id, "en".into(), true).unwrap().unwrap()
        };
        let unreachable = Fetched {
            status: 0,
            location: None,
            body: Vec::new(),
        };
        assert_eq!(again(unreachable).photo, None);
        assert_eq!(
            app.artists().unwrap()[0].image_path.as_deref(),
            Some(shown.as_str())
        );
        assert_eq!(
            again(ok(r#"{"query":{"pages":{"-1":{"missing":""}}}}"#)).photo,
            None
        );
        assert_eq!(app.artists().unwrap()[0].image_path, None);
        // Found again, then artist photos go off.
        app.set_fetcher(fake(vec![
            ok(&found()),
            ok(&data("artist.json")),
            ok(&data("wikidata.json")),
            ok(&data("summary.json")),
            ok(&data("commons.json")),
            image(),
        ]));
        app.artist_info(id, "en".into(), true).unwrap().unwrap();
        assert_eq!(
            app.artists().unwrap()[0].image_path.as_deref(),
            Some(shown.as_str())
        );
        let mut s = app.online_settings().unwrap();
        s.artist_photos = false;
        assert!(app.set_online_settings(s).unwrap());
        assert_eq!(app.artists().unwrap()[0].image_path, None);
    }

    #[test]
    fn without_photos_or_wikipedia_the_links_still_come() {
        let (app, id) = library("artist-info-partial");
        let f = fake(vec![
            ok(&found()),
            ok(&data("artist.json")),
            // Wikidata doesn't answer: no bio, no photo, and only MusicBrainz's links.
        ]);
        app.set_fetcher(f.clone());
        all_on(&app, "");
        let mut s = app.online_settings().unwrap();
        s.artist_photos = false;
        assert!(app.set_online_settings(s).unwrap());
        let info = app.artist_info(id, "de".into(), false).unwrap().unwrap();
        assert_eq!((info.bio, info.photo), (None, None));
        assert_eq!(info.links.len(), 2);
        assert_eq!(f.asked.lock().unwrap().len(), 3, "nothing asked of Commons");
    }

    #[test]
    fn photos_turned_off_meanwhile_keep_nothing() {
        let (app, _) = library("artist-info-off-meanwhile");
        all_on(&app, "");
        let photo = ArtistPhoto {
            image: picture(),
            author: String::new(),
            licence: String::new(),
            page_url: String::new(),
        };
        let mut s = app.online_settings().unwrap();
        s.artist_photos = false;
        assert!(app.set_online_settings(s).unwrap());
        app.keep_photo("band", Photo::Found(photo)).unwrap();
        assert_eq!(app.artists().unwrap()[0].image_path, None);
    }

    #[test]
    fn an_artist_musicbrainz_doesnt_know_is_said_so_and_off_asks_nothing() {
        let (app, id) = library("artist-info-unknown");
        let f = fake(vec![ok(r#"{"release-groups":[]}"#)]);
        app.set_fetcher(f.clone());
        assert_eq!(app.artist_info(id, "en".into(), false), Err(NetError::Off));
        assert_eq!(f.asked.lock().unwrap().len(), 0);
        all_on(&app, "");
        let info = app.artist_info(id, "en".into(), false).unwrap().unwrap();
        assert!(!info.found);
        assert_eq!(info, ArtistInfo::unknown());
    }
}
