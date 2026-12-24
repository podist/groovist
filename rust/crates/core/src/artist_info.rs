// SPDX-License-Identifier: MIT
//! Artist info (ONL-5, ONL-7 to ONL-9, OSS-3): the requests behind an artist's `about`,
//! and their answers read. MusicBrainz finds the artist and its links; Wikidata names its
//! Wikipedia article, its Commons photo and its website; Wikipedia gives the summary and
//! Commons the photo's credit. Requests are the FFI's.

use std::collections::HashMap;

use rusqlite::OptionalExtension;
use serde::Deserialize;

use crate::db::{Db, DbError};
use crate::musicbrainz::{ParseError, encode, phrase, same_title};

/// Marketplaces and ticket resellers: a link to one is never shown (ONL-8). Matched
/// against any part of a link's host, so `amazon` covers `amazon.co.uk`.
const BLOCKED: &[&str] = &[
    "amazon",
    "ebay",
    "discogs",
    "etsy",
    "walmart",
    "aliexpress",
    "stubhub",
    "viagogo",
    "vividseats",
    "seatgeek",
    "ticketsnow",
    "tickpick",
    "gametime",
    "ticketnetwork",
    "ticketcity",
    "razorgator",
    "ticketliquidator",
    "ticketmaster-resale",
];

/// What the library knows to find an artist on `MusicBrainz` with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistLookup {
    pub name: String,
    /// Its `MusicBrainz` ID, from its albums' tags (`update album info` sets them): the one
    /// most of its albums have, counting only albums it's the only album artist of.
    pub mbid: Option<String>,
    /// Its newest album's title, to search by when it has no ID.
    pub album: Option<String>,
}

/// Whether `s` is a `MusicBrainz` ID: a UUID.
fn is_mbid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

impl Db {
    /// Keeps `hash`, the thumbnail of the photo artist info found for the artist called
    /// `name`, for the artists list; none forgets it.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_artist_photo(&mut self, name: &str, hash: Option<&[u8]>) -> Result<(), DbError> {
        match hash {
            Some(h) => self.conn.execute(
                "INSERT OR REPLACE INTO library.artist_photo (name, hash) VALUES (?1, ?2)",
                rusqlite::params![name, h],
            )?,
            None => self
                .conn
                .execute("DELETE FROM library.artist_photo WHERE name = ?1", [name])?,
        };
        // Search results show artists' pictures too.
        self.search = None;
        Ok(())
    }

    /// Forgets every artist photo (artist photos turned off).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn forget_artist_photos(&mut self) -> Result<(), DbError> {
        self.conn.execute("DELETE FROM library.artist_photo", [])?;
        // Search results show artists' pictures too.
        self.search = None;
        Ok(())
    }

    /// What the library knows to find album artist `id` with; none if there's no such
    /// artist.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn artist_lookup(&self, id: i64) -> Result<Option<ArtistLookup>, DbError> {
        let Some(name) = self
            .conn
            .query_row("SELECT name FROM library.artist WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        else {
            return Ok(None);
        };
        // Albums it alone is the album artist of, whose tracks name one album artist ID.
        let mut stmt = self.conn.prepare(
            "SELECT g.value FROM library.album_artist aa
             JOIN library.track t ON t.album_id = aa.album_id
             JOIN library.tag g ON g.track_id = t.id
                  AND g.field = 'MUSICBRAINZ_ALBUMARTISTID' AND g.ord = 0
             WHERE aa.artist_id = ?1
               AND (SELECT count(*) FROM library.album_artist x WHERE x.album_id = aa.album_id) = 1
               AND NOT EXISTS (SELECT 1 FROM library.tag o WHERE o.track_id = t.id
                               AND o.field = 'MUSICBRAINZ_ALBUMARTISTID' AND o.ord > 0)
             GROUP BY g.value ORDER BY count(DISTINCT aa.album_id) DESC, g.value",
        )?;
        let mbid = stmt
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|v| v.trim().to_lowercase())
            .find(|v| is_mbid(v));
        let album = self
            .conn
            .query_row(
                "SELECT a.title FROM library.album a
                 JOIN library.album_artist aa ON aa.album_id = a.id AND aa.artist_id = ?1
                 ORDER BY a.sort_date IS NULL, a.sort_date DESC, a.title LIMIT 1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(Some(ArtistLookup { name, mbid, album }))
    }
}

/// The search, at `MusicBrainz` server `host`, for release groups called `album` by
/// `artist`: how an artist with no `MusicBrainz` ID in its tags is found, through an
/// album the library has (so a common name can't find someone else's).
#[must_use]
pub fn release_group_search_url(host: &str, artist: &str, album: &str) -> String {
    let query = format!(
        "releasegroup:{} AND artist:{}",
        phrase(album),
        phrase(artist)
    );
    format!(
        "https://{host}/ws/2/release-group/?query={}&limit=10&fmt=json",
        encode(&query)
    )
}

/// The `MusicBrainz` ID of the artist called `artist` credited on a release group called
/// `album` in a [`release_group_search_url`] answer, if any.
///
/// # Errors
/// If the answer isn't a search result.
pub fn artist_from_search(
    body: &[u8],
    artist: &str,
    album: &str,
) -> Result<Option<String>, ParseError> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(rename = "release-groups", default)]
        groups: Vec<Group>,
    }
    #[derive(Deserialize)]
    struct Group {
        title: String,
        #[serde(rename = "artist-credit", default)]
        credit: Vec<Credit>,
    }
    #[derive(Deserialize)]
    struct Credit {
        name: String,
        artist: CreditArtist,
    }
    #[derive(Deserialize)]
    struct CreditArtist {
        id: String,
        name: String,
    }
    let answer: Answer = serde_json::from_slice(body)?;
    let wanted = artist.trim().to_lowercase();
    Ok(answer
        .groups
        .iter()
        .filter(|g| same_title(&g.title, album))
        .flat_map(|g| &g.credit)
        .find(|c| {
            c.name.trim().to_lowercase() == wanted || c.artist.name.trim().to_lowercase() == wanted
        })
        .map(|c| c.artist.id.clone()))
}

/// Artist `id`'s lookup at `MusicBrainz` server `host`, with its links.
#[must_use]
pub fn artist_url(host: &str, id: &str) -> String {
    format!(
        "https://{host}/ws/2/artist/{}?inc=url-rels&fmt=json",
        encode(id)
    )
}

/// What a link is for (ONL-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LinkKind {
    Homepage,
    Bandcamp,
    Store,
    Tickets,
}

/// An official link, as shown: its kind, where it goes and its domain (ONL-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub kind: LinkKind,
    pub url: String,
    pub domain: String,
}

/// What `MusicBrainz` says of an artist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MbArtist {
    /// Its Wikidata item (`Q1155385`), if it has one.
    pub wikidata: Option<String>,
    /// Its official links, current ones only, in `MusicBrainz`'s order.
    pub links: Vec<(LinkKind, String)>,
}

/// An [`artist_url`] answer read.
///
/// # Errors
/// If the answer isn't an artist.
pub fn artist(body: &[u8]) -> Result<MbArtist, ParseError> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        relations: Vec<Relation>,
    }
    #[derive(Deserialize)]
    struct Relation {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        ended: bool,
        url: Option<Url>,
    }
    #[derive(Deserialize)]
    struct Url {
        resource: String,
    }
    let answer: Answer = serde_json::from_slice(body)?;
    let mut out = MbArtist::default();
    for r in answer.relations {
        let Some(url) = r.url.filter(|_| !r.ended) else {
            continue;
        };
        let kind = match r.kind.as_str() {
            "wikidata" => {
                out.wikidata = out.wikidata.or_else(|| {
                    url.resource
                        .rsplit('/')
                        .next()
                        .filter(|q| is_item(q))
                        .map(str::to_owned)
                });
                continue;
            }
            "official homepage" => LinkKind::Homepage,
            "bandcamp" => LinkKind::Bandcamp,
            "purchase for mail-order" => LinkKind::Store,
            "ticketing" => LinkKind::Tickets,
            _ => continue,
        };
        out.links.push((kind, url.resource));
    }
    Ok(out)
}

/// A Wikidata item ID: `Q` and digits.
fn is_item(q: &str) -> bool {
    q.len() > 1 && q.starts_with('Q') && q[1..].bytes().all(|b| b.is_ascii_digit())
}

/// `lang` if it's a plain language code (`de`), else English.
fn language(lang: &str) -> &str {
    if (2..=3).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_lowercase()) {
        lang
    } else {
        "en"
    }
}

/// Wikidata item `item`'s Wikipedia articles in `lang` and English, image and website.
#[must_use]
pub fn wikidata_url(item: &str, lang: &str) -> String {
    let lang = language(lang);
    format!(
        "https://www.wikidata.org/w/api.php?action=wbgetentities&ids={}&props=sitelinks%7Cclaims&sitefilter={lang}wiki%7Cenwiki&format=json",
        encode(item)
    )
}

/// What Wikidata says of an artist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WikidataItem {
    /// Its Wikipedia article: the language, and the title; in `lang` if there's one, else
    /// in English.
    pub article: Option<(String, String)>,
    /// Its image's file name on Commons.
    pub image: Option<String>,
    /// Its official website.
    pub website: Option<String>,
}

/// A [`wikidata_url`] answer for `item` read, preferring articles in `lang`.
///
/// # Errors
/// If the answer isn't Wikidata's.
pub fn wikidata(body: &[u8], item: &str, lang: &str) -> Result<WikidataItem, ParseError> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        entities: HashMap<String, Entity>,
    }
    #[derive(Deserialize)]
    struct Entity {
        #[serde(default)]
        sitelinks: HashMap<String, Sitelink>,
        #[serde(default)]
        claims: HashMap<String, Vec<Claim>>,
    }
    #[derive(Deserialize)]
    struct Sitelink {
        title: String,
    }
    #[derive(Deserialize)]
    struct Claim {
        mainsnak: Snak,
        #[serde(default)]
        rank: String,
    }
    #[derive(Deserialize)]
    struct Snak {
        datavalue: Option<DataValue>,
    }
    #[derive(Deserialize)]
    struct DataValue {
        value: serde_json::Value,
    }
    let answer: Answer = serde_json::from_slice(body)?;
    let Some(entity) = answer.entities.get(item) else {
        return Ok(WikidataItem::default());
    };
    let lang = language(lang);
    let article = [lang, "en"].into_iter().find_map(|l| {
        entity
            .sitelinks
            .get(&format!("{l}wiki"))
            .map(|s| (l.to_owned(), s.title.clone()))
    });
    // A preferred value first, then a normal one; never a deprecated one.
    let text = |property: &str| -> Option<String> {
        let claims = entity.claims.get(property)?;
        ["preferred", "normal"].into_iter().find_map(|rank| {
            claims.iter().filter(|c| c.rank == rank).find_map(|c| {
                c.mainsnak
                    .datavalue
                    .as_ref()?
                    .value
                    .as_str()
                    .map(str::to_owned)
            })
        })
    };
    Ok(WikidataItem {
        article,
        image: text("P18"),
        website: text("P856"),
    })
}

/// Article `title`'s summary on the `lang` Wikipedia.
#[must_use]
pub fn summary_url(lang: &str, title: &str) -> String {
    format!(
        "https://{}.wikipedia.org/api/rest_v1/page/summary/{}",
        language(lang),
        encode(&title.replace(' ', "_"))
    )
}

/// A Wikipedia summary, with the article it's from (OSS-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub text: String,
    pub article_url: String,
}

/// A [`summary_url`] answer read; none for a disambiguation page or an empty summary.
///
/// # Errors
/// If the answer isn't a summary.
pub fn summary(body: &[u8]) -> Result<Option<Summary>, ParseError> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(rename = "type", default)]
        kind: String,
        #[serde(default)]
        extract: String,
        content_urls: Option<Urls>,
    }
    #[derive(Deserialize)]
    struct Urls {
        desktop: Page,
    }
    #[derive(Deserialize)]
    struct Page {
        page: String,
    }
    let answer: Answer = serde_json::from_slice(body)?;
    let text = answer.extract.trim();
    if answer.kind == "disambiguation" || text.is_empty() {
        return Ok(None);
    }
    Ok(answer.content_urls.map(|u| Summary {
        text: text.to_owned(),
        article_url: u.desktop.page,
    }))
}

/// Commons file `file`'s thumbnail, author and licence.
#[must_use]
pub fn commons_url(file: &str) -> String {
    format!(
        "https://commons.wikimedia.org/w/api.php?action=query&titles={}&prop=imageinfo&iiprop=url%7Cextmetadata&iiurlwidth=640&iiextmetadatafilter=Artist%7CLicenseShortName&format=json",
        encode(&format!("File:{file}"))
    )
}

/// A Commons photo: where its thumbnail is, and its credit (OSS-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonsPhoto {
    /// Its thumbnail, with no query (Commons adds tracking parameters).
    pub thumb_url: String,
    /// Its author, as plain text; empty if Commons doesn't say.
    pub author: String,
    /// Its licence's short name (`CC BY-SA 4.0`); empty if Commons doesn't say.
    pub licence: String,
    /// Its page on Commons, where the full credit is.
    pub page_url: String,
}

/// A [`commons_url`] answer read; none if the file isn't there.
///
/// # Errors
/// If the answer isn't Commons'.
pub fn commons(body: &[u8]) -> Result<Option<CommonsPhoto>, ParseError> {
    #[derive(Deserialize)]
    struct Answer {
        query: Option<Query>,
    }
    #[derive(Deserialize)]
    struct Query {
        #[serde(default)]
        pages: HashMap<String, Page>,
    }
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        imageinfo: Vec<Info>,
    }
    #[derive(Deserialize)]
    struct Info {
        thumburl: Option<String>,
        descriptionurl: Option<String>,
        #[serde(default)]
        extmetadata: HashMap<String, Meta>,
    }
    #[derive(Deserialize)]
    struct Meta {
        #[serde(default)]
        value: serde_json::Value,
    }
    let answer: Answer = serde_json::from_slice(body)?;
    let Some(info) = answer
        .query
        .into_iter()
        .flat_map(|q| q.pages.into_values())
        .flat_map(|p| p.imageinfo)
        .next()
    else {
        return Ok(None);
    };
    let meta = |key: &str| {
        info.extmetadata
            .get(key)
            .and_then(|m| m.value.as_str())
            .map_or_else(String::new, plain_text)
    };
    let (Some(thumb), Some(page_url)) = (info.thumburl.as_deref(), info.descriptionurl.clone())
    else {
        return Ok(None);
    };
    Ok(Some(CommonsPhoto {
        thumb_url: thumb.split('?').next().unwrap_or(thumb).to_owned(),
        author: meta("Artist"),
        licence: meta("LicenseShortName"),
        page_url,
    }))
}

/// HTML as plain text: tags dropped, common entities read, spaces collapsed.
fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A link's host less `www.`, if it's a plain http(s) link: a host of letters, digits,
/// dots and hyphens, then an optional port, then nothing or `/`, `?` or `#`. Anything else
/// (`@`, `\\`, spaces, control characters) and a browser could open another host than the
/// one shown (ONL-8), so the link isn't shown.
fn domain(url: &str) -> Option<String> {
    let lower = url.to_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    let plain = !host.is_empty()
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && port.bytes().all(|b| b.is_ascii_digit());
    let whole = url
        .chars()
        .all(|c| !c.is_whitespace() && !c.is_control() && c != '\\');
    (plain && whole).then(|| host.strip_prefix("www.").unwrap_or(host).to_owned())
}

/// Whether `domain` is a marketplace's or a ticket reseller's (ONL-8).
fn blocked(domain: &str) -> bool {
    domain.split('.').any(|part| BLOCKED.contains(&part))
}

/// The links to show: `MusicBrainz`'s and Wikidata's website, http(s) only, none blocked,
/// each once (ONL-7, ONL-8); by kind, then in the order found.
#[must_use]
pub fn links(mb: &MbArtist, website: Option<&str>) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    let found = mb
        .links
        .iter()
        .map(|(k, u)| (*k, u.as_str()))
        .chain(website.map(|w| (LinkKind::Homepage, w)));
    let same = |a: &str, b: &str| {
        let key = |u: &str| {
            u.split_once("://")
                .map_or(u, |(_, r)| r)
                .trim_start_matches("www.")
                .trim_end_matches('/')
                .to_lowercase()
        };
        key(a) == key(b)
    };
    for (kind, url) in found {
        let Some(domain) = domain(url) else {
            continue;
        };
        if blocked(&domain) || out.iter().any(|l| same(&l.url, url)) {
            continue;
        }
        out.push(Link {
            kind,
            url: url.to_owned(),
            domain,
        });
    }
    out.sort_by_key(|l| l.kind);
    out
}

/// Where `tour dates` goes (ONL-9): the ticketing link if there is one, else the
/// homepage.
#[must_use]
pub fn tour_dates(links: &[Link]) -> Option<&Link> {
    links
        .iter()
        .find(|l| l.kind == LinkKind::Tickets)
        .or_else(|| links.iter().find(|l| l.kind == LinkKind::Homepage))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/artist_info")
                .join(name),
        )
        .unwrap()
    }

    fn store(db: &mut Db, path: &str, tags: &[(&str, &str)]) {
        let t = crate::scan::Track {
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
        let e = crate::scan::Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_track("f", &e, &t).unwrap();
    }

    const TEB: &str = "92a42e82-b36f-4308-82c1-68bad2e03c89";

    #[test]
    fn the_library_gives_an_artists_id_else_its_newest_album() {
        let mut db = Db::open_in_memory().unwrap();
        let album = |db: &mut Db, path: &str, title: &str, date: &str, ids: &[&str]| {
            let mut tags = vec![
                ("ALBUM", title),
                ("ALBUMARTIST", "Third Eye Blind"),
                ("DATE", date),
            ];
            tags.extend(ids.iter().map(|i| ("MUSICBRAINZ_ALBUMARTISTID", *i)));
            store(db, path, &tags);
        };
        album(&mut db, "a/1.flac", "Blue", "1999", &[]);
        album(&mut db, "b/1.flac", "Dopamine", "2015", &[]);
        store(
            &mut db,
            "c/1.flac",
            &[("ALBUM", "Duet"), ("ALBUMARTIST", "Third Eye Blind; Guest")],
        );
        db.regroup().unwrap();
        let id: i64 = db
            .conn
            .query_row(
                "SELECT id FROM library.artist WHERE name = 'Third Eye Blind'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let found = db.artist_lookup(id).unwrap().unwrap();
        assert_eq!(found.name, "Third Eye Blind");
        assert_eq!(
            (found.mbid, found.album.as_deref()),
            (None, Some("Dopamine")),
            "the newest"
        );
        assert_eq!(db.artist_lookup(id + 100).unwrap(), None);

        // An ID its own album names; a shared album's two don't count, nor a malformed one.
        album(&mut db, "a/1.flac", "Blue", "1999", &[&TEB.to_uppercase()]);
        album(
            &mut db,
            "b/1.flac",
            "Dopamine",
            "2015",
            &[TEB, "00000000-0000-0000-0000-000000000000"],
        );
        album(&mut db, "d/1.flac", "Odd", "2000", &["not-an-id"]);
        db.regroup().unwrap();
        let id: i64 = db
            .conn
            .query_row(
                "SELECT id FROM library.artist WHERE name = 'Third Eye Blind'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            db.artist_lookup(id).unwrap().unwrap().mbid.as_deref(),
            Some(TEB)
        );

        // A photo found or forgotten shows in search too, not only the list.
        let image = |db: &mut Db| db.search("third eye").unwrap().artists[0].image.clone();
        assert_eq!(image(&mut db), None);
        db.set_artist_photo("Third Eye Blind", Some(b"h")).unwrap();
        assert_eq!(image(&mut db).as_deref(), Some(&b"h"[..]));
        db.forget_artist_photos().unwrap();
        assert_eq!(image(&mut db), None);
    }

    #[test]
    fn an_artist_is_found_through_an_album_the_library_has() {
        let url = release_group_search_url("mb.videolan.org", "Third Eye Blind", "Dopamine");
        assert_eq!(
            url,
            "https://mb.videolan.org/ws/2/release-group/?query=releasegroup%3A%22Dopamine%22%20AND%20artist%3A%22Third%20Eye%20Blind%22&limit=10&fmt=json"
        );
        let body = data("release_groups.json");
        let id = "92a42e82-b36f-4308-82c1-68bad2e03c89";
        assert_eq!(
            artist_from_search(&body, "third eye blind", "Dopamine")
                .unwrap()
                .as_deref(),
            Some(id)
        );
        assert_eq!(
            artist_from_search(&body, "Someone Else", "Dopamine").unwrap(),
            None
        );
        assert_eq!(
            artist_from_search(&body, "Third Eye Blind", "Other Album").unwrap(),
            None,
            "only through the album"
        );
        assert!(artist_from_search(b"1", "a", "b").is_err());
    }

    #[test]
    fn an_artists_wikidata_item_and_official_links_are_read() {
        assert_eq!(
            artist_url("musicbrainz.org", "92a4"),
            "https://musicbrainz.org/ws/2/artist/92a4?inc=url-rels&fmt=json"
        );
        let mb = artist(&data("artist.json")).unwrap();
        assert_eq!(mb.wikidata.as_deref(), Some("Q1155385"));
        assert_eq!(
            mb.links,
            [
                (
                    LinkKind::Bandcamp,
                    "https://thirdeyeblind.bandcamp.com/".into()
                ),
                (LinkKind::Homepage, "http://thirdeyeblind.com/".into()),
                (
                    LinkKind::Store,
                    "https://www.amazon.com/-/e/B000APXN9U".into()
                ),
            ],
            "ended links and other kinds left out"
        );
        let shown = links(&mb, Some("https://www.thirdeyeblind.com/"));
        let rows: Vec<(LinkKind, &str)> =
            shown.iter().map(|l| (l.kind, l.domain.as_str())).collect();
        assert_eq!(
            rows,
            [
                (LinkKind::Homepage, "thirdeyeblind.com"),
                (LinkKind::Bandcamp, "thirdeyeblind.bandcamp.com"),
            ],
            "Amazon blocked; Wikidata's website the homepage again"
        );
        assert_eq!(tour_dates(&shown).unwrap().url, "http://thirdeyeblind.com/");
    }

    #[test]
    fn tickets_are_the_tour_dates_unless_a_reseller_sells_them() {
        let mb = MbArtist {
            wikidata: None,
            links: vec![
                (LinkKind::Tickets, "https://www.stubhub.co.uk/band".into()),
                (LinkKind::Tickets, "https://tickets.band.com".into()),
                (LinkKind::Homepage, "ftp://band.com".into()),
                (LinkKind::Homepage, "https://localhost/".into()),
            ],
        };
        let shown = links(&mb, None);
        assert_eq!(
            shown.len(),
            1,
            "a reseller, a non-web link and a bare host dropped"
        );
        assert_eq!(tour_dates(&shown).unwrap().domain, "tickets.band.com");
        assert_eq!(tour_dates(&[]), None);
        assert_eq!(
            domain("https://Shop.Band.com:8443/x"),
            Some("shop.band.com".into())
        );
        // A host a browser would read otherwise than shown: not a link to show.
        for odd in [
            "https://amazon.com\\@band.com/",
            "https://user@band.com/",
            "https://ama\tzon.com/",
            "https://band.com/a b",
            "https://band.com:x/",
        ] {
            assert_eq!(domain(odd), None, "{odd:?}");
        }
    }

    #[test]
    fn wikidata_gives_the_article_in_the_phones_language_its_image_and_website() {
        assert_eq!(
            wikidata_url("Q1", "de"),
            "https://www.wikidata.org/w/api.php?action=wbgetentities&ids=Q1&props=sitelinks%7Cclaims&sitefilter=dewiki%7Cenwiki&format=json"
        );
        assert!(wikidata_url("Q1", "../x").contains("sitefilter=enwiki%7Cenwiki"));
        let body = data("wikidata.json");
        let item = wikidata(&body, "Q1155385", "de").unwrap();
        assert_eq!(item.article, Some(("de".into(), "Third Eye Blind".into())));
        assert_eq!(
            item.image.as_deref(),
            Some("Third Eye Blind at SUNY Geneseo.jpg")
        );
        assert_eq!(
            item.website.as_deref(),
            Some("https://www.thirdeyeblind.com/")
        );
        let fr = wikidata(&body, "Q1155385", "fr").unwrap();
        assert_eq!(
            fr.article,
            Some(("en".into(), "Third Eye Blind".into())),
            "else English"
        );
        assert_eq!(
            wikidata(&body, "Q2", "en").unwrap(),
            WikidataItem::default()
        );
        let ranked = br#"{"entities":{"Q3":{"claims":{"P856":[
            {"mainsnak":{"datavalue":{"value":"https://old.example"}},"rank":"deprecated"},
            {"mainsnak":{"datavalue":{"value":"https://a.example"}},"rank":"normal"},
            {"mainsnak":{"datavalue":{"value":"https://b.example"}},"rank":"preferred"}]}}}}"#;
        let item = wikidata(ranked, "Q3", "en").unwrap();
        assert_eq!(item.website.as_deref(), Some("https://b.example"));
        assert_eq!(item.article, None);
    }

    #[test]
    fn a_summary_comes_with_its_article() {
        assert_eq!(
            summary_url("en", "Third Eye Blind (band)"),
            "https://en.wikipedia.org/api/rest_v1/page/summary/Third_Eye_Blind%20%28band%29"
                .replace("%20", "_")
        );
        let s = summary(&data("summary.json")).unwrap().unwrap();
        assert!(s.text.starts_with("A placeholder summary"));
        assert_eq!(
            s.article_url,
            "https://en.wikipedia.org/wiki/Third_Eye_Blind"
        );
        let disambiguation = br#"{"type":"disambiguation","extract":"X may mean:","content_urls":{"desktop":{"page":"https://en.wikipedia.org/wiki/X"}}}"#;
        assert_eq!(summary(disambiguation).unwrap(), None);
        assert_eq!(
            summary(br#"{"type":"standard","extract":"  "}"#).unwrap(),
            None
        );
    }

    #[test]
    fn a_commons_photo_comes_with_its_author_and_licence() {
        assert_eq!(
            commons_url("A b.jpg"),
            "https://commons.wikimedia.org/w/api.php?action=query&titles=File%3AA%20b.jpg&prop=imageinfo&iiprop=url%7Cextmetadata&iiurlwidth=640&iiextmetadatafilter=Artist%7CLicenseShortName&format=json"
        );
        let photo = commons(&data("commons.json")).unwrap().unwrap();
        assert_eq!(
            photo.thumb_url,
            "https://thumb.wikimedia.org/wikipedia/commons/thumb/c/c8/Third_Eye_Blind_at_SUNY_Geneseo.jpg/960px-Third_Eye_Blind_at_SUNY_Geneseo.jpg",
            "no tracking parameters"
        );
        assert_eq!(photo.author, "Benjamin D. Esham (bdesham)");
        assert_eq!(photo.licence, "CC BY-SA 4.0");
        assert_eq!(
            photo.page_url,
            "https://commons.wikimedia.org/wiki/File:Third_Eye_Blind_at_SUNY_Geneseo.jpg"
        );
        assert_eq!(
            commons(br#"{"query":{"pages":{"-1":{"missing":""}}}}"#).unwrap(),
            None
        );
        assert_eq!(commons(br#"{"batchcomplete":""}"#).unwrap(), None);
        assert_eq!(plain_text("<b>A&amp;B</b>\n &quot;C&quot;"), "A&B \"C\"");
    }
}
