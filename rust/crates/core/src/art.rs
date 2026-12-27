// SPDX-License-Identifier: MIT
//! Artwork from local files (LIB-11, LIB-12, design notes "Artwork"): thumbnails of
//! embedded covers and folder images, and which album and artist each belongs to.
//!
//! A thumbnail is named by a hash of the original image's bytes, so the same cover
//! embedded in every track of an album is decoded and stored once. Thumbnails live in a
//! directory beside `library.db` and, like it, are rebuilt by a scan.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;

use image::codecs::jpeg::JpegEncoder;
use image::{ImageReader, Limits};
use rusqlite::{Transaction, params};
use sha2::{Digest, Sha256};

use crate::db::{Db, DbError};

/// The longest side of a thumbnail, in pixels: a tile at the largest size on a dense
/// screen, until the grid's design round settles it.
pub const THUMB_PX: u32 = 512;

/// JPEG quality of a thumbnail.
const QUALITY: u8 = 85;

/// What decoding may take: past these an image is refused, not decoded (a few KB can
/// declare a gigapixel image, and up to 8 scan threads decode at once).
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// The longest side an image may have, in pixels.
const MAX_SIDE: u32 = 10_000;

/// The most memory one decode may allocate (a 6000 px square RGBA cover fits).
const MAX_ALLOC: u64 = 160 << 20;

/// Hash length in bytes (truncated SHA-256: it tells images apart, it guards nothing).
const HASH_LEN: usize = 16;

/// The folder-image names LIB-11 looks for, best first.
const COVER_NAMES: &[&str] = &["cover", "folder", "front"];

/// The artist-image name LIB-12 looks for.
const ARTIST_NAME: &str = "artist";

/// Why an image couldn't be turned into a thumbnail.
#[derive(Debug, thiserror::Error)]
pub enum ArtError {
    #[error("image: {0}")]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Words in an image's name that mark a scan of something other than the front: such an
/// image isn't taken as the cover just for being the only one.
const NOT_FRONT: &[&str] = &[
    "back", "inside", "inlay", "tray", "cd", "disc", "disk", "booklet", "label", "matrix",
];

/// Whether a file is an image artwork may use: JPEG or PNG, not hidden (macOS's `._`
/// files included).
#[must_use]
pub fn is_image(rel_path: &str) -> bool {
    file_name(rel_path).is_some()
}

/// Whether a scan reads the image straight away: one named `cover`, `folder`, `front` or
/// `artist`. Others are read only once grouping shows an album needs one (see
/// [`Db::wanted_art`]).
#[must_use]
pub fn read_at_once(rel_path: &str) -> bool {
    file_name(rel_path)
        .is_some_and(|stem| COVER_NAMES.contains(&stem.as_str()) || stem == ARTIST_NAME)
}

/// An image's lowercase stem, if it's an image artwork may use.
fn file_name(rel_path: &str) -> Option<String> {
    let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
    if file.starts_with('.') {
        return None;
    }
    let file = file.to_lowercase();
    let (stem, ext) = file.rsplit_once('.')?;
    matches!(ext, "jpg" | "jpeg" | "png").then(|| stem.to_owned())
}

/// Letters and digits only, lowercase: how an image's name is matched to an album title.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Where thumbnails are kept, and how to make them.
#[derive(Debug, Clone)]
pub struct Art {
    dir: PathBuf,
}

impl Art {
    /// Thumbnails in `dir`, created if missing.
    ///
    /// # Errors
    /// If the directory can't be created.
    pub fn new(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    /// The thumbnail file for a hash.
    #[must_use]
    pub fn path(&self, hash: &[u8]) -> PathBuf {
        self.dir.join(format!("{}.jpg", hex(hash)))
    }

    /// Makes the thumbnail of an encoded image unless it exists; returns its hash.
    ///
    /// # Errors
    /// If the image can't be decoded or the thumbnail can't be written.
    pub fn store(&self, image: &[u8]) -> Result<Vec<u8>, ArtError> {
        let hash = image_hash(image);
        let path = self.path(&hash);
        if path.exists() {
            return Ok(hash);
        }
        let mut reader = ImageReader::new(Cursor::new(image)).with_guessed_format()?;
        reader.limits(limits());
        let decoded = reader.decode()?;
        let thumb = if decoded.width().max(decoded.height()) > THUMB_PX {
            decoded.thumbnail(THUMB_PX, THUMB_PX)
        } else {
            decoded
        };
        let mut out = Vec::new();
        thumb
            .to_rgb8()
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, QUALITY))?;
        // Written whole, then renamed: a scan thread never sees half a file.
        let tmp = self.dir.join(format!(
            "{}.tmp{:?}",
            hex(&hash),
            std::thread::current().id()
        ));
        std::fs::write(&tmp, &out)?;
        std::fs::rename(&tmp, &path)?;
        Ok(hash)
    }

    /// Deletes thumbnails no track or folder image uses any more, and the kept cover images
    /// no edit names; makes those of cover edits that have none.
    ///
    /// # Errors
    /// If the directory can't be listed or SQLite fails.
    pub fn prune(&self, db: &Db) -> Result<usize, DbError> {
        db.prune_cover_images()?;
        for image in db.edited_covers()? {
            if !self.path(&image_hash(&image)).exists() {
                // One that can't be decoded shows no cover, as a broken embedded one does.
                self.store(&image).ok();
            }
        }
        let keep: HashSet<String> = db.art_in_use()?.iter().map(|h| hex(h)).collect();
        let mut removed = 0;
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Ok(0);
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.split('.').next().unwrap_or_default();
            if !keep.contains(stem) && std::fs::remove_file(e.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// An image's hash, which names its thumbnail and, in hex, its `COVER` tag.
#[must_use]
pub fn image_hash(image: &[u8]) -> Vec<u8> {
    Sha256::digest(image)[..HASH_LEN].to_vec()
}

/// Bytes as lower-case hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The parent of a `folder\0path` directory, or None at the folder itself.
fn parent(dir: &str) -> Option<&str> {
    let (folder, path) = dir.split_once('\0')?;
    if path.is_empty() {
        return None;
    }
    Some(&dir[..folder.len() + 1 + path.rfind('/').unwrap_or(0)])
}

/// Whether `dir` is `ancestor` or inside it (both `folder\0path`).
fn within(dir: &str, ancestor: &str) -> bool {
    dir == ancestor
        || (dir.starts_with(ancestor)
            && (ancestor.ends_with('\0') || dir.as_bytes().get(ancestor.len()) == Some(&b'/')))
}

/// The deepest directory holding all of `dirs` (same folder), or None across folders.
fn common(dirs: &[&str]) -> Option<String> {
    let mut acc = (*dirs.first()?).to_owned();
    for d in &dirs[1..] {
        while !within(d, &acc) {
            acc = parent(&acc)?.to_owned();
        }
    }
    Some(acc)
}

impl Db {
    /// Saves a folder image's thumbnail hash, replacing what was there.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn store_image(
        &mut self,
        folder: &str,
        entry: &crate::scan::Entry,
        hash: &[u8],
    ) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM library.unreadable WHERE folder = ?1 AND rel_path = ?2",
            params![folder, entry.rel_path],
        )?;
        tx.execute(
            "INSERT INTO library.image (folder, rel_path, size, mtime_ms, hash)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (folder, rel_path) DO UPDATE SET
               size = excluded.size, mtime_ms = excluded.mtime_ms, hash = excluded.hash",
            params![
                folder,
                entry.rel_path,
                i64::try_from(entry.size).unwrap_or(i64::MAX),
                entry.mtime_ms,
                hash
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every thumbnail hash a track or folder image refers to.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn art_in_use(&self) -> Result<Vec<Vec<u8>>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT cover FROM library.track WHERE cover IS NOT NULL
             UNION SELECT hash FROM library.image WHERE hash IS NOT NULL
             UNION SELECT unhex(value) FROM library.tag
               WHERE field = '~COVER' AND unhex(value) IS NOT NULL
             UNION SELECT hash FROM library.artist_photo",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The images, not yet read, that albums without a cover would use: (folder, path).
    /// The scan reads them and groups again.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn wanted_art(&mut self) -> Result<Vec<(String, String)>, DbError> {
        let tx = self.conn.transaction()?;
        let images = load_images(&tx)?;
        let albums = load_albums(&tx)?;
        let mut wanted: Vec<(String, String)> = albums
            .iter()
            .filter_map(|a| match cover(a, &images) {
                Some(Cover::File(img)) if img.hash.is_none() => {
                    Some((img.folder.clone(), img.rel_path.clone()))
                }
                _ => None,
            })
            .collect();
        wanted.sort();
        wanted.dedup();
        Ok(wanted)
    }
}

/// A folder image as artwork sees it.
struct Img {
    folder: String,
    rel_path: String,
    /// Its lowercase stem.
    stem: String,
    /// Its thumbnail's hash; none until it's read.
    hash: Option<Vec<u8>>,
}

/// Folder images by directory (`folder\0path`), in path order.
type Images = HashMap<String, Vec<Img>>;

/// An album as artwork sees it.
struct AlbumArt {
    id: i64,
    title: String,
    /// Its first album artist's id (none for a compilation).
    artist: Option<i64>,
    /// Its tracks in disc and track order: (directory, embedded cover hash).
    tracks: Vec<(String, Option<Vec<u8>>)>,
}

/// The directory (`folder\0path`) a file sits in.
fn dir_of(folder: &str, rel_path: &str) -> String {
    format!(
        "{folder}\0{}",
        rel_path.rsplit_once('/').map_or("", |(d, _)| d)
    )
}

fn load_images(tx: &Transaction) -> Result<Images, DbError> {
    let mut images: Images = HashMap::new();
    let mut stmt =
        tx.prepare("SELECT folder, rel_path, hash FROM library.image ORDER BY folder, rel_path")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let (folder, rel_path): (String, String) = (r.get(0)?, r.get(1)?);
        if let Some(stem) = file_name(&rel_path) {
            images
                .entry(dir_of(&folder, &rel_path))
                .or_default()
                .push(Img {
                    folder,
                    rel_path,
                    stem,
                    hash: r.get(2)?,
                });
        }
    }
    Ok(images)
}

fn load_albums(tx: &Transaction) -> Result<Vec<AlbumArt>, DbError> {
    let mut albums: Vec<AlbumArt> = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT a.id, a.title, (SELECT artist_id FROM library.album_artist
                                WHERE album_id = a.id AND ord = 0),
                t.folder, t.rel_path,
                (SELECT unhex(value) FROM library.tag
                 WHERE track_id = t.id AND field = '~COVER' AND ord = 0)
         FROM library.album a JOIN library.track t ON t.album_id = a.id
         ORDER BY a.id, t.disc, t.number IS NULL, t.number, t.rel_path COLLATE natural_order, t.rel_path",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let (folder, path): (String, String) = (r.get(3)?, r.get(4)?);
        if albums.last().is_none_or(|a| a.id != id) {
            albums.push(AlbumArt {
                id,
                title: r.get(1)?,
                artist: r.get(2)?,
                tracks: Vec::new(),
            });
        }
        if let Some(a) = albums.last_mut() {
            a.tracks.push((dir_of(&folder, &path), r.get(5)?));
        }
    }
    Ok(albums)
}

/// Where an album's cover comes from.
enum Cover<'a> {
    /// A track's embedded cover: its thumbnail hash.
    Embedded(Vec<u8>),
    /// A folder image, read or not yet.
    File(&'a Img),
}

/// An album's cover: its first track's embedded cover; else, in the directory holding
/// all its tracks, a `cover`, `folder` or `front` image (in that order), then one named
/// after the album, then the only image there unless its name marks a back or a disc.
fn cover<'a>(album: &AlbumArt, images: &'a Images) -> Option<Cover<'a>> {
    if let Some(embedded) = album.tracks.iter().find_map(|(_, c)| c.clone()) {
        return Some(Cover::Embedded(embedded));
    }
    let mut dirs: Vec<&str> = album.tracks.iter().map(|(d, _)| d.as_str()).collect();
    dirs.dedup();
    let found = images.get(&common(&dirs)?)?;
    let named = COVER_NAMES
        .iter()
        .find_map(|n| found.iter().find(|i| i.stem == *n));
    // Artist photos and back or disc scans are never taken for the front.
    let fronts: Vec<&Img> = found
        .iter()
        .filter(|i| i.stem != ARTIST_NAME && !is_scan(&i.stem))
        .collect();
    let title = plain(&album.title);
    let after_album = || {
        fronts.iter().copied().find(|i| {
            // The whole name, or what follows "Artist - ".
            let last = i.stem.rsplit(" - ").next().unwrap_or(&i.stem);
            !title.is_empty() && (plain(&i.stem) == title || plain(last) == title)
        })
    };
    let only = || match (found.as_slice(), fronts.as_slice()) {
        ([_], [one]) => Some(*one),
        _ => None,
    };
    named.or_else(after_album).or_else(only).map(Cover::File)
}

/// Whether an image's name marks a back, disc or booklet scan: a word starting with one
/// of [`NOT_FRONT`] (`CD1`, `Disc2`, `BackCover`).
fn is_scan(stem: &str) -> bool {
    stem.split(|c: char| !c.is_alphanumeric())
        .any(|w| NOT_FRONT.iter().any(|n| w.starts_with(n)))
}

/// Artist images: each `artist` image goes to the one first album artist of every album
/// under its directory; the deepest image wins.
fn artist_images(albums: &[AlbumArt], images: &Images) -> HashMap<i64, Vec<u8>> {
    let mut best: HashMap<i64, (usize, Vec<u8>)> = HashMap::new();
    for (dir, found) in images {
        let Some(hash) = found
            .iter()
            .find(|i| i.stem == ARTIST_NAME)
            .and_then(|i| i.hash.as_ref())
        else {
            continue;
        };
        let mut artists = albums
            .iter()
            .filter(|a| a.tracks.iter().any(|(d, _)| within(d, dir)))
            .map(|a| a.artist);
        let Some(Some(first)) = artists.next() else {
            continue;
        };
        if artists.all(|a| a == Some(first))
            && best.get(&first).is_none_or(|(depth, _)| dir.len() > *depth)
        {
            best.insert(first, (dir.len(), hash.clone()));
        }
    }
    best.into_iter().map(|(a, (_, h))| (a, h)).collect()
}

/// Gives each album its cover (see [`cover`]) and each artist its image, after grouping
/// wrote them. An album whose cover would be an image not yet read has none until the
/// scan reads it ([`Db::wanted_art`]).
///
/// An artist's image is an `artist` image in a directory at or above the artist's album
/// directories whose albums all share that album artist; the deepest such image wins.
pub(crate) fn assign(tx: &Transaction) -> Result<(), DbError> {
    let images = load_images(tx)?;
    let albums = load_albums(tx)?;
    let mut set_cover = tx.prepare("UPDATE library.album SET cover = ?1 WHERE id = ?2")?;
    for album in &albums {
        let hash = match cover(album, &images) {
            Some(Cover::Embedded(hash)) => Some(hash),
            Some(Cover::File(img)) => img.hash.clone(),
            None => None,
        };
        if hash.is_some() {
            set_cover.execute(params![hash, album.id])?;
        }
    }
    let mut set_image = tx.prepare("UPDATE library.artist SET image = ?1 WHERE id = ?2")?;
    for (artist, hash) in artist_images(&albums, &images) {
        set_image.execute(params![hash, artist])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use image::{ImageFormat, Rgb, RgbImage};

    use super::*;
    use crate::scan::{Entry, Track};

    /// An encoded image of one colour.
    fn picture(w: u32, h: u32, shade: u8, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbImage::from_pixel(w, h, Rgb([shade, 0, 0]))
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    fn art(test: &str) -> Art {
        let dir = std::env::temp_dir().join(format!("groovist-art-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Art::new(dir).unwrap()
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn folder_images_are_chosen_by_name() {
        assert!(is_image("x/Kintsugi.JPG"));
        assert!(!is_image("x/._cover.jpg"));
        assert!(!is_image("x/notes.txt"));
        for yes in [
            "cover.jpg",
            "a/Folder.JPEG",
            "b/c/front.png",
            "x/artist.jpg",
        ] {
            assert!(read_at_once(yes), "{yes}");
        }
        for no in [
            "back.jpg",
            "cover.gif",
            "cover",
            "a/scan.png",
            "covers.jpg",
            "x/cover.jpg/y.flac",
        ] {
            assert!(!read_at_once(no), "{no}");
        }
    }

    #[test]
    fn thumbnails_are_shrunk_once_and_shared() {
        let art = art("store");
        let big = picture(1200, 800, 10, ImageFormat::Png);
        let hash = art.store(&big).unwrap();
        assert_eq!(hash.len(), HASH_LEN);
        let thumb = image::open(art.path(&hash)).unwrap();
        assert_eq!(
            (thumb.width(), thumb.height()),
            (THUMB_PX, THUMB_PX * 2 / 3)
        );
        // The same bytes again: same hash, nothing new written.
        assert_eq!(art.store(&big).unwrap(), hash);
        assert_eq!(files(&art.dir), 1);
        // A small JPEG is kept at its size.
        let small = art
            .store(&picture(100, 100, 20, ImageFormat::Jpeg))
            .unwrap();
        assert_eq!(image::open(art.path(&small)).unwrap().width(), 100);
        assert!(matches!(
            art.store(b"not an image"),
            Err(ArtError::Image(_))
        ));
        // Too wide to decode: refused before any pixel is allocated.
        let wide = picture(MAX_SIDE + 1, 1, 30, ImageFormat::Png);
        assert!(matches!(art.store(&wide), Err(ArtError::Image(_))));
        assert_eq!(files(&art.dir), 2);
    }

    #[test]
    fn directories_nest_within_one_folder() {
        assert_eq!(parent("f\0a/b"), Some("f\0a"));
        assert_eq!(parent("f\0a"), Some("f\0"));
        assert_eq!(parent("f\0"), None);
        assert!(within("f\0a/b", "f\0a"));
        assert!(within("f\0a", "f\0"));
        assert!(!within("f\0ab", "f\0a"));
        assert!(!within("g\0a", "f\0"));
        assert_eq!(common(&["f\0a/x", "f\0a/y"]).as_deref(), Some("f\0a"));
        assert_eq!(common(&["f\0a/x"]).as_deref(), Some("f\0a/x"));
        assert_eq!(common(&["f\0a", "g\0a"]), None);
        assert_eq!(common(&[]), None);
    }

    /// Stores a track at `path` of folder `f` with an album and album artist.
    fn track(db: &mut Db, path: &str, album: &str, artist: &str, number: &str, cover: Option<u8>) {
        let tags = [
            ("ALBUM", album),
            ("ALBUMARTIST", artist),
            ("TITLE", path),
            ("TRACKNUMBER", number),
        ];
        let t = Track {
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
            cover: cover.map(|c| vec![c; HASH_LEN]),
        };
        let e = Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_track("f", &e, &t).unwrap();
    }

    fn image_at(db: &mut Db, path: &str, hash: u8) {
        let e = Entry {
            rel_path: path.into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_image("f", &e, &[hash; HASH_LEN]).unwrap();
    }

    fn album_cover(db: &Db, title: &str) -> Option<u8> {
        db.conn
            .query_row(
                "SELECT cover FROM library.album WHERE title = ?1",
                [title],
                |r| r.get::<_, Option<Vec<u8>>>(0),
            )
            .unwrap()
            .map(|h| h[0])
    }

    fn artist_image(db: &Db, name: &str) -> Option<u8> {
        db.conn
            .query_row(
                "SELECT image FROM library.artist WHERE name = ?1",
                [name],
                |r| r.get::<_, Option<Vec<u8>>>(0),
            )
            .unwrap()
            .map(|h| h[0])
    }

    #[test]
    fn albums_take_the_first_embedded_cover_else_a_folder_image() {
        let mut db = Db::open_in_memory().unwrap();
        // Embedded: the first track that has one, in track order, beats a folder image.
        track(&mut db, "A/One/2.flac", "One", "A", "2", Some(2));
        track(&mut db, "A/One/1.flac", "One", "A", "1", None);
        track(&mut db, "A/One/3.flac", "One", "A", "3", Some(3));
        image_at(&mut db, "A/One/cover.jpg", 9);
        // Folder images: cover beats folder beats front, whatever the case.
        track(&mut db, "A/Two/1.flac", "Two", "A", "1", None);
        image_at(&mut db, "A/Two/front.png", 5);
        image_at(&mut db, "A/Two/Folder.jpg", 6);
        // Discs in subdirectories: the common parent's image.
        track(&mut db, "A/Three/CD1/1.flac", "Three", "A", "1", None);
        track(&mut db, "A/Three/CD2/1.flac", "Three", "A", "2", None);
        image_at(&mut db, "A/Three/cover.jpg", 7);
        // Nothing found.
        track(&mut db, "A/Four/1.flac", "Four", "A", "1", None);
        image_at(&mut db, "A/Four/back.jpg", 8);
        db.regroup().unwrap();
        assert_eq!(album_cover(&db, "One"), Some(2));
        assert_eq!(album_cover(&db, "Two"), Some(6));
        assert_eq!(album_cover(&db, "Three"), Some(7));
        assert_eq!(album_cover(&db, "Four"), None);
    }

    #[test]
    fn a_cover_edit_replaces_the_embedded_one_until_reverted() {
        let mut db = Db::open_in_memory().unwrap();
        let art = art("cover-edit");
        track(&mut db, "A/One/1.flac", "One", "A", "1", Some(2));
        track(&mut db, "A/One/2.flac", "One", "A", "2", None);
        db.regroup().unwrap();
        assert_eq!(album_cover(&db, "One"), Some(2));
        let image = picture(4, 4, 7, ImageFormat::Png);
        let name = db.keep_cover_image(&image, None).unwrap();
        let ids: Vec<i64> = db
            .conn
            .prepare("SELECT id FROM library.track ORDER BY rel_path")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let edited = db
            .edit(&ids, crate::write::COVER, std::slice::from_ref(&name), 1)
            .unwrap();
        assert_eq!(edited.tracks.len(), 2, "both get it: neither file holds it");
        db.regroup().unwrap();
        art.prune(&db).unwrap();
        let hash = image_hash(&image);
        assert_eq!(album_cover(&db, "One"), Some(hash[0]));
        assert!(art.path(&hash).exists(), "its thumbnail made");
        // The same cover again, as the file's: no edit for it.
        let again = db
            .edit(&ids[..1], crate::write::COVER, &[hex(&[2; HASH_LEN])], 2)
            .unwrap();
        assert_eq!(again.tracks, Vec::<i64>::new());
        db.revert(&ids, None).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_cover(&db, "One"), Some(2));
        art.prune(&db).unwrap();
        assert_eq!(db.cover_image(&name).unwrap(), None, "no edit names it");
        assert!(!art.path(&hash).exists());
    }

    #[test]
    fn artist_images_need_every_album_below_to_share_the_artist() {
        let mut db = Db::open_in_memory().unwrap();
        track(&mut db, "A/One/1.flac", "One", "A", "1", None);
        track(&mut db, "A/Two/1.flac", "Two", "A", "1", None);
        image_at(&mut db, "A/artist.jpg", 1);
        // Deeper wins.
        image_at(&mut db, "A/Two/artist.png", 2);
        // B and C share a directory: its image belongs to neither.
        track(&mut db, "Mixed/B/1.flac", "Bee", "B", "1", None);
        track(&mut db, "Mixed/C/1.flac", "Sea", "C", "1", None);
        image_at(&mut db, "Mixed/artist.jpg", 3);
        // At the top of the folder, above everything: nobody's.
        image_at(&mut db, "artist.jpg", 4);
        db.regroup().unwrap();
        assert_eq!(artist_image(&db, "A"), Some(2));
        assert_eq!(artist_image(&db, "B"), None);
        assert_eq!(artist_image(&db, "C"), None);
    }

    #[test]
    fn an_image_that_turns_unreadable_loses_its_row() {
        let mut db = Db::open_in_memory().unwrap();
        track(&mut db, "A/1.flac", "One", "A", "1", None);
        image_at(&mut db, "A/cover.jpg", 4);
        let e = Entry {
            rel_path: "A/cover.jpg".into(),
            size: 2,
            mtime_ms: 2,
        };
        db.picked("f");
        db.store_unreadable("f", &e).unwrap();
        db.regroup().unwrap();
        assert_eq!(album_cover(&db, "One"), None);
        assert_eq!(db.art_in_use().unwrap(), Vec::<Vec<u8>>::new());
        // Remembered as unreadable: not read again until it changes.
        let listing = [
            Entry {
                rel_path: "A/1.flac".into(),
                size: 1,
                mtime_ms: 1,
            },
            e,
        ];
        assert_eq!(db.plan_scan("f", &listing).unwrap(), Vec::<String>::new());
    }

    /// Notes an image the scan hasn't read.
    fn unread_at(db: &mut Db, path: &str) {
        db.conn
            .execute(
                "INSERT INTO library.image (folder, rel_path, size, mtime_ms) VALUES ('f', ?1, 1, 1)",
                [path],
            )
            .unwrap();
    }

    #[test]
    fn without_a_named_image_the_album_named_one_or_the_only_one_is_read_and_used() {
        let mut db = Db::open_in_memory().unwrap();
        // Named after the album, alone or after the artist.
        track(&mut db, "K/1.flac", "Kintsugi", "A", "1", None);
        unread_at(&mut db, "K/Kintsugi.JPG");
        unread_at(&mut db, "K/back.jpg");
        track(&mut db, "L/1.flac", "Blue Hour!", "A", "1", None);
        unread_at(&mut db, "L/A - Blue Hour.png");
        unread_at(&mut db, "L/booklet1.png");
        // The only image.
        track(&mut db, "M/1.flac", "Em", "A", "1", None);
        unread_at(&mut db, "M/scan001.jpg");
        // The only image, but of the disc: none.
        track(&mut db, "N/1.flac", "En", "A", "1", None);
        unread_at(&mut db, "N/CD.jpg");
        // Two that are neither: none.
        track(&mut db, "O/1.flac", "Oh", "A", "1", None);
        unread_at(&mut db, "O/x.jpg");
        unread_at(&mut db, "O/y.jpg");
        // A named image wins over one named after the album, and is read at once.
        track(&mut db, "P/1.flac", "Pea", "A", "1", None);
        unread_at(&mut db, "P/Pea.jpg");
        image_at(&mut db, "P/folder.jpg", 6);
        // Short titles don't match scans; back and disc scans and artist photos never count.
        track(&mut db, "Q/1.flac", "1", "A", "1", None);
        unread_at(&mut db, "Q/scan001.jpg");
        unread_at(&mut db, "Q/x.jpg");
        track(&mut db, "R/1.flac", "Are", "A", "1", None);
        unread_at(&mut db, "R/Back - Are.jpg");
        track(&mut db, "S/1.flac", "Es", "A", "1", None);
        unread_at(&mut db, "S/CD1.jpg");
        track(&mut db, "T/1.flac", "Tee", "A", "1", None);
        image_at(&mut db, "T/artist.jpg", 9);
        db.regroup().unwrap();
        assert_eq!(album_cover(&db, "Tee"), None);
        assert_eq!(album_cover(&db, "Kintsugi"), None);
        assert_eq!(album_cover(&db, "Pea"), Some(6));
        let wanted = db.wanted_art().unwrap();
        let paths: Vec<&str> = wanted.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(
            paths,
            ["K/Kintsugi.JPG", "L/A - Blue Hour.png", "M/scan001.jpg"]
        );
        // Once read, they're the covers, and nothing more is wanted.
        for (i, path) in paths.iter().enumerate() {
            image_at(&mut db, path, u8::try_from(i).unwrap() + 1);
        }
        db.regroup().unwrap();
        assert_eq!(album_cover(&db, "Kintsugi"), Some(1));
        assert_eq!(album_cover(&db, "Blue Hour!"), Some(2));
        assert_eq!(album_cover(&db, "Em"), Some(3));
        assert_eq!(album_cover(&db, "En"), None);
        assert_eq!(album_cover(&db, "Oh"), None);
        assert_eq!(db.wanted_art().unwrap(), Vec::<(String, String)>::new());
    }

    #[test]
    fn unused_thumbnails_are_pruned() {
        let mut db = Db::open_in_memory().unwrap();
        let art = art("prune");
        let kept = art.store(&picture(4, 4, 1, ImageFormat::Png)).unwrap();
        let gone = art.store(&picture(4, 4, 2, ImageFormat::Png)).unwrap();
        let e = Entry {
            rel_path: "x/cover.png".into(),
            size: 1,
            mtime_ms: 1,
        };
        db.picked("f");
        db.store_image("f", &e, &kept).unwrap();
        assert_eq!(art.prune(&db).unwrap(), 1);
        assert!(art.path(&kept).exists());
        assert!(!art.path(&gone).exists());
    }
}
