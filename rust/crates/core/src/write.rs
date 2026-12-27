// SPDX-License-Identifier: MIT
//! Writing edits to the files (MET-3, MET-4).
//!
//! Each format's own tag is changed in place, never converted through lofty's generic tag
//! and back, so fields lofty doesn't model survive: Vorbis comments (FLAC, Ogg Vorbis, Opus)
//! by their names; `ID3v2` (MP3, WAV, AIFF) and MP4 atoms through `split_tag`/`merge_tag`,
//! which keep everything the generic view can't hold.
//!
//! The whole file is copied aside first. After writing, it's read again as a scan reads it;
//! if that fails, or the written fields don't read back as asked, the copy is put back and
//! the write reported as failed (MET-4). The copy is deleted either way.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v2::{Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, VorbisFile};
use lofty::picture::{Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{ItemKey, ItemValue, MergeTag, SplitTag, Tag, TagExt, TagItem, TagType};

/// Fields to write: each Vorbis comment name with its values (none: removed).
pub type Fields = [(String, Vec<String>)];

/// A front cover: the image's bytes and, if known, its MIME type (else it's told from the
/// bytes).
pub type Cover<'a> = (&'a [u8], Option<&'a str>);

/// A front cover read or kept: as [`Cover`], owned.
pub type OwnedCover = (Vec<u8>, Option<String>);

/// What a write does to the file's front cover: `None` leaves it; `Some(cover)` puts the
/// cover in its place, `Some(None)` takes it away.
pub type CoverChange<'a> = Option<Option<Cover<'a>>>;

/// Why a write didn't happen, or didn't stick.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("this kind of file can't be written to")]
    Unsupported,
    #[error("{0} can't be written to this kind of file")]
    Field(String),
    #[error("the file didn't read back as written, so it was put back")]
    Check,
    /// The file's tag can't hold these fields as asked (an `ID3v2.3` tag has no artist sort
    /// name, say); everything else read back. The file was put back.
    #[error("the file's tag can't hold {0:?}, so it was put back")]
    NotHeld(Vec<String>),
    #[error("the file couldn't be put back after a failed write: {0}")]
    Restore(std::io::Error),
    #[error(transparent)]
    Read(#[from] crate::scan::ReadError),
    #[error(transparent)]
    Parse(#[from] lofty::error::FileParseError),
    #[error(transparent)]
    Encode(#[from] lofty::error::FileEncodingError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Writes `fields` to `file` (open for reading and writing), then checks they read back
/// and every other field reads as before. `spare` is where the file is copied first, to put it back if anything
/// fails (MET-4); `of` says which file it is, kept beside the copy (see [`recover`]) until
/// the write is done.
///
/// # Errors
/// If the format or a field can't be written, the file can't be read or written, or the
/// check fails. The file is as it was, unless the
/// error is [`WriteError::Restore`].
pub fn write(
    file: &mut File,
    fields: &Fields,
    cover: CoverChange,
    spare: &Path,
    of: &str,
) -> Result<(), WriteError> {
    if !matches!(
        file_type(file)?,
        Some(
            FileType::Flac
                | FileType::Vorbis
                | FileType::Opus
                | FileType::Mpeg
                | FileType::Wav
                | FileType::Aiff
                | FileType::Mp4
        )
    ) {
        return Err(WriteError::Unsupported);
    }
    let before = current(file)?;
    let picture = cover
        .map(|c| c.map(front_picture).transpose())
        .transpose()?;
    let mut copy = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(spare)?;
    rewind(file)?;
    std::io::copy(file, &mut copy)?;
    copy.sync_all()?;
    // Only once the copy is whole: a recovery puts it back.
    let record = record_of(spare);
    std::fs::write(&record, of)?;
    File::open(&record)?.sync_all()?;
    let result = apply(file, fields, picture.as_ref()).and_then(|()| {
        let cover_back = match cover {
            None => true,
            Some(want) => front_cover(file)?.as_deref() == want.map(|(image, _)| image),
        };
        match reads_back(file, fields, &before)? {
            Some(unheld) if cover_back && unheld.is_empty() => Ok(()),
            Some(unheld) if cover_back => Err(WriteError::NotHeld(unheld)),
            _ => Err(WriteError::Check),
        }
    });
    let result = match result {
        Err(e) => match put_back(file, &mut copy) {
            // Kept, for a recovery to try again.
            Err(r) => return Err(WriteError::Restore(r)),
            Ok(()) => Err(e),
        },
        ok => ok,
    };
    drop(copy);
    // The copy has done its job: the record goes first, then the copy.
    std::fs::remove_file(&record).ok();
    std::fs::remove_file(spare).ok();
    result
}

/// Where the name of the file a spare copy belongs to is kept.
fn record_of(spare: &Path) -> std::path::PathBuf {
    let mut name = spare.as_os_str().to_owned();
    name.push(".of");
    name.into()
}

/// A file a spare copy belongs to, as [`recover`] finds it.
pub enum Reopened {
    File(File),
    /// It's gone: there's nothing to put the copy into.
    Gone,
    /// It can't be opened now (no access, the card not mounted): the copy waits.
    Unavailable,
}

/// Puts back a spare copy left by a write that didn't finish, the app having died during
/// it, or the file not having been put back: `reopen` opens, for writing, the file named by
/// the `of` given to [`write`]. Returns whether no copy is left, so writing can go on.
///
/// # Errors
/// If the copy can't be put back now: it stays, for the next try.
pub fn recover(spare: &Path, reopen: impl FnOnce(&str) -> Reopened) -> Result<(), std::io::Error> {
    let record = record_of(spare);
    if !spare.exists() {
        std::fs::remove_file(&record).ok();
        return Ok(());
    }
    let of = match std::fs::read_to_string(&record) {
        Ok(of) => of,
        // No record: the write hadn't started, or had finished. The file is whole.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::remove_file(spare)?;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    match reopen(&of) {
        Reopened::File(mut file) => put_back(&mut file, &mut File::open(spare)?)?,
        Reopened::Gone => {}
        Reopened::Unavailable => {
            return Err(std::io::Error::other(format!("{of} can't be opened now")));
        }
    }
    std::fs::remove_file(&record)?;
    std::fs::remove_file(spare)?;
    Ok(())
}

/// Puts the copy back over `file`.
fn put_back(file: &mut File, copy: &mut File) -> Result<(), std::io::Error> {
    file.seek(SeekFrom::Start(0))?;
    copy.seek(SeekFrom::Start(0))?;
    let len = std::io::copy(copy, file)?;
    file.set_len(len)?;
    file.sync_all()
}

/// The file's front cover as encoded in it, if it has one: what a revert puts back.
///
/// # Errors
/// If the file can't be read.
pub fn front_cover(file: &mut File) -> Result<Option<Vec<u8>>, WriteError> {
    Ok(front_cover_typed(file)?.map(|(image, _)| image))
}

/// The file's front cover, as [`front_cover`], with its MIME type if the file names one.
///
/// # Errors
/// If the file can't be read.
pub fn front_cover_typed(file: &mut File) -> Result<Option<OwnedCover>, WriteError> {
    rewind(file)?;
    let tagged = Probe::new(&mut *file)
        .options(ParseOptions::new().read_properties(false))
        .guess_file_type()?
        .read()?;
    rewind(file)?;
    // MP4 pictures have no type: the first is the cover.
    let untyped = tagged.file_type() == FileType::Mp4;
    Ok(tagged
        .tags()
        .iter()
        .flat_map(Tag::pictures)
        .find(|p| untyped || p.pic_type() == PictureType::CoverFront)
        .map(|p| {
            (
                p.data().to_vec(),
                p.mime_type().map(|m| m.as_str().to_owned()),
            )
        }))
}

/// `cover` as a front cover; one with no MIME type that lofty can't tell the format of
/// can't be one.
fn front_picture((image, mime): Cover) -> Result<Picture, WriteError> {
    let mime = match mime {
        Some(m) => Some(lofty::picture::MimeType::from_str(m)),
        None => Picture::from_reader(&mut &image[..])
            .ok()
            .and_then(|p| p.mime_type().cloned()),
    }
    .ok_or_else(|| WriteError::Field(COVER.to_owned()))?;
    Ok(Picture::unchecked(image.to_vec())
        .pic_type(PictureType::CoverFront)
        .mime_type(mime)
        .build())
}

/// The field a track's cover is (its value names the image by its hash): an embedded one
/// as scanned, or a cover edit. `~` can't be in a Vorbis comment's name, so no file's own
/// tag has it.
pub const COVER: &str = "~COVER";

/// The file's tags as a scan reads them.
fn current(file: &mut File) -> Result<Vec<(String, String)>, WriteError> {
    file.seek(SeekFrom::Start(0))?;
    Ok(crate::scan::read(file.try_clone()?)?.tags)
}

fn values_of(tags: &[(String, String)], field: &str) -> Vec<String> {
    tags.iter()
        .filter(|(f, _)| f == field)
        .map(|(_, v)| v.clone())
        .collect()
}

/// The fields that don't read back with the values asked for, if every other one reads as
/// it was `before` (else `None`).
fn reads_back(
    file: &mut File,
    fields: &Fields,
    before: &[(String, String)],
) -> Result<Option<Vec<String>>, WriteError> {
    let now = current(file)?;
    let rest = |tags: &[(String, String)]| {
        let mut rest: Vec<(String, String)> = tags
            .iter()
            .filter(|(f, _)| !fields.iter().any(|(w, _)| w == f))
            .cloned()
            .collect();
        rest.sort();
        rest
    };
    if rest(&now) != rest(before) {
        return Ok(None);
    }
    Ok(Some(
        fields
            .iter()
            .filter(|(f, want)| values_of(&now, f) != *want)
            .map(|(f, _)| f.clone())
            .collect(),
    ))
}

/// Writes `fields` into the file's own tag, made if it has none, and the front cover:
/// `cover` is `None` to leave it, else the picture to put in its place (`None`: none).
fn apply(
    file: &mut File,
    fields: &Fields,
    cover: Option<&Option<Picture>>,
) -> Result<(), WriteError> {
    let ty = file_type(file)?;
    let options = ParseOptions::new().read_properties(false);
    let write = WriteOptions::default();
    match ty {
        Some(FileType::Flac) => {
            let mut f = FlacFile::read_from(file, options)?;
            let mut tag = f.vorbis_comments().cloned().unwrap_or_default();
            vorbis(&mut tag, fields);
            if cover.is_some() {
                // A front cover can also be in the comments, or an ID3v2 tag: all go.
                tag.remove_picture_type(PictureType::CoverFront);
                if let Some(id3) = f.id3v2_mut() {
                    id3.remove_picture_type(PictureType::CoverFront);
                }
            }
            f.set_vorbis_comments(tag);
            if let Some(picture) = cover {
                f.remove_picture_type(PictureType::CoverFront);
                if let Some(p) = picture {
                    f.insert_picture(p.clone(), None)
                        .map_err(|_| WriteError::Field(COVER.to_owned()))?;
                }
            }
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Vorbis) => {
            let mut f = VorbisFile::read_from(file, options)?;
            vorbis(f.vorbis_comments_mut(), fields);
            ogg_cover(f.vorbis_comments_mut(), cover)?;
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Opus) => {
            let mut f = OpusFile::read_from(file, options)?;
            vorbis(f.vorbis_comments_mut(), fields);
            ogg_cover(f.vorbis_comments_mut(), cover)?;
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Mpeg) => {
            let mut f = MpegFile::read_from(file, options)?;
            let write = id3_options(f.id3v2());
            match f.id3v2().cloned() {
                Some(tag) => f.set_id3v2(id3v2(tag, fields, cover)?),
                None if cover.is_none() && save_scanned(file, fields)? => return Ok(()),
                // Its tags are in a tag with no pictures; an `ID3v2` tag for the cover would
                // take their place.
                None if cover.is_some() && scanned_tag(file)? => {
                    return Err(WriteError::Field(COVER.to_owned()));
                }
                None => f.set_id3v2(id3v2(Id3v2Tag::default(), fields, cover)?),
            };
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Wav) => {
            let mut f = WavFile::read_from(file, options)?;
            let write = id3_options(f.id3v2());
            match f.id3v2().cloned() {
                Some(tag) => f.set_id3v2(id3v2(tag, fields, cover)?),
                None if cover.is_none() && save_scanned(file, fields)? => return Ok(()),
                // Its tags are in a tag with no pictures; an `ID3v2` tag for the cover would
                // take their place.
                None if cover.is_some() && scanned_tag(file)? => {
                    return Err(WriteError::Field(COVER.to_owned()));
                }
                None => f.set_id3v2(id3v2(Id3v2Tag::default(), fields, cover)?),
            };
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Aiff) => {
            let mut f = AiffFile::read_from(file, options)?;
            let write = id3_options(f.id3v2());
            match f.id3v2().cloned() {
                Some(tag) => f.set_id3v2(id3v2(tag, fields, cover)?),
                None if cover.is_none() && save_scanned(file, fields)? => return Ok(()),
                // Its tags are in a tag with no pictures; an `ID3v2` tag for the cover would
                // take their place.
                None if cover.is_some() && scanned_tag(file)? => {
                    return Err(WriteError::Field(COVER.to_owned()));
                }
                None => f.set_id3v2(id3v2(Id3v2Tag::default(), fields, cover)?),
            };
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Mp4) => {
            let mut f = Mp4File::read_from(file, options)?;
            let ilst = f.ilst().cloned().unwrap_or_default();
            let (rest, mut tag) = ilst.split_tag();
            generic(&mut tag, fields)?;
            // MP4 pictures have no type: the first is the cover, the rest stay as they are.
            match cover {
                Some(Some(p)) if tag.picture_count() > 0 => tag.set_picture(0, p.clone()),
                Some(Some(p)) => tag.push_picture(p.clone()),
                Some(None) if tag.picture_count() > 0 => drop(tag.remove_picture(0)),
                _ => {}
            }
            let merged: Ilst = rest.merge_tag(tag);
            f.set_ilst(merged);
            rewind(file)?;
            f.save_to(file, write)?;
        }
        _ => return Err(WriteError::Unsupported),
    }
    Ok(())
}

/// Keeps an `ID3v2` tag's version: v2.4 has frames some players and car stereos can't read.
fn id3_options(tag: Option<&Id3v2Tag>) -> WriteOptions {
    WriteOptions::default()
        .use_id3v23(tag.is_some_and(|t| t.original_version() == Id3v2Version::V3))
}

/// What kind of file this is, by its content.
fn file_type(file: &mut File) -> Result<Option<FileType>, WriteError> {
    file.seek(SeekFrom::Start(0))?;
    let ty = Probe::new(&mut *file).guess_file_type()?.file_type();
    file.seek(SeekFrom::Start(0))?;
    Ok(ty)
}

fn rewind(file: &mut File) -> Result<(), WriteError> {
    file.seek(SeekFrom::Start(0))?;
    Ok(())
}

/// Vorbis comments take any field name as it is. Names ignore case: every spelling of a
/// field goes.
fn vorbis(tag: &mut VorbisComments, fields: &Fields) {
    for (field, values) in fields {
        let mut spellings: Vec<String> = tag
            .items()
            .map(|(k, _)| k)
            .filter(|k| k.eq_ignore_ascii_case(field))
            .map(str::to_owned)
            .collect();
        spellings.dedup();
        for key in &spellings {
            tag.remove(key).for_each(drop);
        }
        for v in values {
            tag.push(field.clone(), v.clone());
        }
    }
}

/// An `ID3v2` tag with `fields` and `cover` set, keeping every frame the generic view
/// can't hold.
fn id3v2(
    tag: Id3v2Tag,
    fields: &Fields,
    cover: Option<&Option<Picture>>,
) -> Result<Id3v2Tag, WriteError> {
    let (rest, mut generic_tag) = tag.split_tag();
    generic(&mut generic_tag, fields)?;
    generic_cover(&mut generic_tag, cover);
    Ok(rest.merge_tag(generic_tag))
}

/// Puts `cover` in place of a generic tag's front cover (see [`apply`]).
fn generic_cover(tag: &mut Tag, cover: Option<&Option<Picture>>) {
    if let Some(picture) = cover {
        tag.remove_picture_type(PictureType::CoverFront);
        if let Some(p) = picture {
            tag.push_picture(p.clone());
        }
    }
}

/// Puts `cover` in place of Vorbis comments' front cover (see [`apply`]).
fn ogg_cover(tag: &mut VorbisComments, cover: Option<&Option<Picture>>) -> Result<(), WriteError> {
    if let Some(picture) = cover {
        tag.remove_picture_type(PictureType::CoverFront);
        if let Some(p) = picture {
            tag.insert_picture(p.clone(), None)
                .map_err(|_| WriteError::Field(COVER.to_owned()))?;
        }
    }
    Ok(())
}

/// Whether the file has a tag a scan reads.
fn scanned_tag(file: &mut File) -> Result<bool, WriteError> {
    rewind(file)?;
    let tagged = Probe::new(&mut *file)
        .options(ParseOptions::new().read_properties(false))
        .guess_file_type()?
        .read()?;
    rewind(file)?;
    Ok(tagged.first_tag().is_some())
}

/// For a file with no `ID3v2` tag: sets `fields` in the tag a scan reads (`ID3v1`, APE,
/// RIFF INFO, AIFF text), as that tag. False if the file has no tag at all.
fn save_scanned(file: &mut File, fields: &Fields) -> Result<bool, WriteError> {
    rewind(file)?;
    let tagged = Probe::new(&mut *file)
        .options(ParseOptions::new().read_properties(false))
        .guess_file_type()?
        .read()?;
    let Some(mut tag) = tagged.first_tag().cloned() else {
        return Ok(false);
    };
    generic(&mut tag, fields)?;
    rewind(file)?;
    tag.save_to(file, WriteOptions::default())?;
    Ok(true)
}

/// Sets `fields` on lofty's generic view of a tag, by the keys lofty knows.
fn generic(tag: &mut Tag, fields: &Fields) -> Result<(), WriteError> {
    for (field, values) in fields {
        let key = ItemKey::from_key(TagType::VorbisComments, field)
            .ok_or_else(|| WriteError::Field(field.clone()))?;
        tag.remove_key(key);
        for v in values {
            tag.push(TagItem::new(key, ItemValue::Text(v.clone())));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A writable copy of test file `name`.
    fn copy(name: &str) -> (PathBuf, File) {
        static COPIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name);
        let n = COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("groovist-write-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join(name);
        std::fs::copy(from, &to).unwrap();
        let file = File::options().read(true).write(true).open(&to).unwrap();
        (to, file)
    }

    /// Where a test's spare copy goes; gone after every write.
    fn spare(test: &str) -> PathBuf {
        std::env::temp_dir().join(format!("groovist-spare-{}-{test}", std::process::id()))
    }

    fn field(name: &str, values: &[&str]) -> (String, Vec<String>) {
        (
            name.to_owned(),
            values.iter().map(|v| (*v).to_owned()).collect(),
        )
    }

    fn read_back(path: &Path, name: &str) -> Vec<String> {
        values_of(
            &crate::scan::read(File::open(path).unwrap()).unwrap().tags,
            name,
        )
    }

    #[test]
    fn every_format_takes_every_field_a_match_sets() {
        let fields: Vec<(String, Vec<String>)> = [
            ("ALBUM", "Hits"),
            ("ALBUMARTIST", "Band"),
            ("ALBUMARTISTSORT", "Band, The"),
            ("DATE", "2001-05-01"),
            ("ORIGINALDATE", "1999"),
            ("RELEASETYPE", "album"),
            ("COMPILATION", "1"),
            (
                "MUSICBRAINZ_ALBUMID",
                "a9656e23-1913-4daf-958d-ed7a72a1740a",
            ),
            (
                "MUSICBRAINZ_RELEASEGROUPID",
                "bdb3c98f-f8da-43c6-9694-319059b89514",
            ),
            (
                "MUSICBRAINZ_ALBUMARTISTID",
                "3305353e-505f-4134-9950-eae8007c3dd3",
            ),
            ("TITLE", "One"),
            ("ARTIST", "Band"),
            ("ARTISTSORT", "Band, The"),
            ("TRACKNUMBER", "1"),
            ("DISCNUMBER", "1"),
            (
                "MUSICBRAINZ_TRACKID",
                "c1c1c1c1-1913-4daf-958d-ed7a72a1740a",
            ),
            (
                "MUSICBRAINZ_RELEASETRACKID",
                "d1d1d1d1-1913-4daf-958d-ed7a72a1740a",
            ),
            (
                "MUSICBRAINZ_ARTISTID",
                "3305353e-505f-4134-9950-eae8007c3dd3",
            ),
        ]
        .map(|(f, v)| (f.to_owned(), vec![v.to_owned()]))
        .to_vec();
        for name in [
            "flac16.flac",
            "vorbis.ogg",
            "opus.opus",
            "mp3.mp3",
            "aiff16.aiff",
            "m4a-aac.m4a",
        ] {
            let (path, mut file) = copy(name);
            write(&mut file, &fields, None, &spare("every-field"), "t")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            for (f, v) in &fields {
                assert_eq!(&read_back(&path, f), v, "{name}: {f}");
            }
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_flac_cover_in_its_comments_is_replaced() {
        let png = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/cover.png"))
            .unwrap();
        let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec();
        let (path, _) = copy("flac16.flac");
        // A tagger that keeps the cover in the comments (METADATA_BLOCK_PICTURE).
        let mut f =
            FlacFile::read_from(&mut File::open(&path).unwrap(), ParseOptions::new()).unwrap();
        let mut tag = f.vorbis_comments().cloned().unwrap_or_default();
        let picture = Picture::unchecked(gif)
            .pic_type(PictureType::CoverFront)
            .mime_type(lofty::picture::MimeType::Gif)
            .build();
        tag.insert_picture(picture, None).unwrap();
        f.set_vorbis_comments(tag);
        f.save_to_path(&path, WriteOptions::default()).unwrap();
        let mut file = File::options().read(true).write(true).open(&path).unwrap();
        write(
            &mut file,
            &[],
            Some(Some((&png, None))),
            &spare("flac-comment-cover"),
            "t",
        )
        .unwrap();
        assert_eq!(front_cover(&mut file).unwrap(), Some(png));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_id3v23_tag_says_which_fields_it_cant_hold() {
        let (path, _) = copy("mp3.mp3");
        // Made v2.3, as many taggers write it.
        let mut tagged = lofty::read_from_path(&path).unwrap();
        if tagged.primary_tag().is_none() {
            tagged.insert_tag(Tag::new(lofty::tag::TagType::Id3v2));
        }
        lofty::tag::Accessor::set_title(tagged.primary_tag_mut().unwrap(), "One".into());
        tagged
            .save_to_path(&path, WriteOptions::default().use_id3v23(true))
            .unwrap();
        let mut file = File::options().read(true).write(true).open(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let fields = [("ARTISTSORT", "Band, The"), ("ALBUM", "Hits")]
            .map(|(f, v)| (f.to_owned(), vec![v.to_owned()]));
        match write(&mut file, &fields, None, &spare("id3v23"), "t") {
            Err(WriteError::NotHeld(f)) => assert_eq!(f, ["ARTISTSORT"]),
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read(&path).unwrap(), before, "put back");
        // Without it, the rest is written.
        write(&mut file, &fields[1..], None, &spare("id3v23"), "t").unwrap();
        assert_eq!(read_back(&path, "ALBUM"), ["Hits"]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_mp4_cover_write_keeps_its_other_pictures() {
        let png = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/cover.png"))
            .unwrap();
        let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec();
        let (path, mut file) = copy("m4a-aac.m4a");
        let spare = spare("mp4-pictures");
        // A front cover, then a second picture (a booklet scan, say).
        write(&mut file, &[], Some(Some((&gif, None))), &spare, "t").unwrap();
        let mut tagged = lofty::read_from_path(&path).unwrap();
        let tag = tagged.primary_tag_mut().unwrap();
        tag.push_picture(
            Picture::unchecked(png.clone())
                .mime_type(lofty::picture::MimeType::Png)
                .build(),
        );
        tagged.save_to_path(&path, WriteOptions::default()).unwrap();
        let mut file = File::options().read(true).write(true).open(&path).unwrap();
        let pictures = |path: &Path| -> Vec<Vec<u8>> {
            let tagged = lofty::read_from_path(path).unwrap();
            tagged
                .tags()
                .iter()
                .flat_map(Tag::pictures)
                .map(|p| p.data().to_vec())
                .collect()
        };
        write(&mut file, &[], Some(Some((&png, None))), &spare, "t").unwrap();
        assert_eq!(pictures(&path), [png.clone(), png.clone()]);
        write(&mut file, &[], Some(Some((&gif, None))), &spare, "t").unwrap();
        assert_eq!(pictures(&path), [gif, png], "the second stays");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn every_format_takes_a_front_cover_and_gives_it_back() {
        let image =
            std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/cover.png"))
                .unwrap();
        for name in [
            "flac16.flac",
            "art.flac",
            "vorbis.ogg",
            "opus.opus",
            "mp3.mp3",
            "aiff16.aiff",
            "m4a-aac.m4a",
        ] {
            let (path, mut file) = copy(name);
            let old = front_cover(&mut file).unwrap();
            let mut tags = current(&mut file).unwrap();
            tags.sort();
            let spare = spare("every_format_takes_a_front_cover_and_gives_it_back");
            write(&mut file, &[], Some(Some((&image, None))), &spare, "t")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(
                front_cover(&mut file).unwrap().as_deref(),
                Some(&image[..]),
                "{name}"
            );
            let scanned = crate::scan::read(File::open(&path).unwrap()).unwrap();
            assert_eq!(
                scanned.picture.as_deref(),
                Some(&image[..]),
                "{name}: shown"
            );
            let mut kept = scanned.tags.clone();
            kept.sort();
            assert_eq!(kept, tags, "{name}: tags kept");
            write(
                &mut file,
                &[],
                Some(old.as_deref().map(|o| (o, None))),
                &spare,
                "t",
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(front_cover(&mut file).unwrap(), old, "{name}: put back");
            std::fs::remove_file(path).unwrap();
        }
        // Tags in RIFF INFO, which holds no pictures: not written.
        let (path, mut file) = copy("wav24.wav");
        let err = write(
            &mut file,
            &[],
            Some(Some((&image, None))),
            &spare("cover-wav"),
            "t",
        )
        .unwrap_err();
        assert!(matches!(err, WriteError::Field(f) if f == COVER));
        std::fs::remove_file(path).unwrap();
        // Not an image: nothing written.
        let (path, mut file) = copy("flac16.flac");
        let err = write(
            &mut file,
            &[],
            Some(Some((b"not an image", None))),
            &spare("cover-junk"),
            "t",
        )
        .unwrap_err();
        assert!(matches!(err, WriteError::Field(f) if f == COVER));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn every_format_writes_reads_back_and_reverts() {
        for name in [
            "flac16.flac",
            "vorbis.ogg",
            "opus.opus",
            "mp3.mp3",
            "wav24.wav",
            "aiff16.aiff",
            "m4a-aac.m4a",
            "m4a-alac.m4a",
        ] {
            let (path, mut file) = copy(name);
            let before = crate::scan::read(File::open(&path).unwrap()).unwrap();
            let old_album = values_of(&before.tags, "ALBUM");
            write(
                &mut file,
                &[field("ALBUM", &["Blue (Live)"]), field("DATE", &["1973"])],
                None,
                &spare("every_format_writes_reads_back_and_reverts"),
                "test",
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(read_back(&path, "ALBUM"), ["Blue (Live)"], "{name}");
            assert_eq!(read_back(&path, "DATE"), ["1973"], "{name}");
            // The audio is untouched.
            let after = crate::scan::read(File::open(&path).unwrap()).unwrap();
            assert_eq!(after.duration_ms, before.duration_ms, "{name}");
            // Reverting writes the old value back (none: removed).
            let old: Vec<&str> = old_album.iter().map(String::as_str).collect();
            write(
                &mut file,
                &[field("ALBUM", &old)],
                None,
                &spare("every_format_writes_reads_back_and_reverts"),
                "test",
            )
            .unwrap();
            assert_eq!(read_back(&path, "ALBUM"), old_album, "{name}");
            assert!(
                !spare("every_format_writes_reads_back_and_reverts").exists(),
                "{name}: the spare copy is gone"
            );
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn vorbis_comments_keep_any_field_and_several_values() {
        let (path, mut file) = copy("flac24.flac");
        write(
            &mut file,
            &[
                field("ARTIST", &["Band", "Guest"]),
                field("MOOD", &["calm"]),
            ],
            None,
            &spare("vorbis_comments_keep_any_field_and_several_values"),
            "test",
        )
        .unwrap();
        assert_eq!(read_back(&path, "ARTIST"), ["Band", "Guest"]);
        assert_eq!(read_back(&path, "MOOD"), ["calm"]);
        write(
            &mut file,
            &[field("MOOD", &[])],
            None,
            &spare("vorbis_comments_keep_any_field_and_several_values"),
            "test",
        )
        .unwrap();
        assert_eq!(read_back(&path, "MOOD"), Vec::<String>::new());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_field_lofty_has_no_key_for_isnt_written_to_id3() {
        let (path, mut file) = copy("mp3.mp3");
        let before = std::fs::read(&path).unwrap();
        let err = write(
            &mut file,
            &[field("MOOD_OF_THE_DAY", &["calm"])],
            None,
            &spare("a_field_lofty_has_no_key_for_isnt_written_to_id3"),
            "test",
        )
        .unwrap_err();
        assert!(matches!(err, WriteError::Field(f) if f == "MOOD_OF_THE_DAY"));
        assert_eq!(std::fs::read(&path).unwrap(), before, "untouched");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_value_that_doesnt_read_back_puts_the_file_back() {
        // ID3 and MP4 track numbers are numbers: "x" is dropped, so the tag can't hold it.
        for name in ["mp3.mp3", "m4a-alac.m4a"] {
            let (path, mut file) = copy(name);
            let before = std::fs::read(&path).unwrap();
            let err = write(
                &mut file,
                &[field("TRACKNUMBER", &["x"])],
                None,
                &spare("a_value_that_doesnt_read_back_puts_the_file_back"),
                "test",
            )
            .unwrap_err();
            assert!(
                matches!(&err, WriteError::NotHeld(f) if f == &["TRACKNUMBER"]),
                "{name}: {err}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), before, "{name}: as it was");
            std::fs::remove_file(path).unwrap();
        }
    }

    /// Every audio file under `GROOVIST_WRITE_SET` (a copy: it's written to) takes an
    /// album edit and its revert, and ends with the tags it started with.
    #[test]
    #[ignore = "needs GROOVIST_WRITE_SET, a copy of a music folder"]
    fn every_file_in_a_copied_folder_writes_and_reverts() {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let root = PathBuf::from(std::env::var("GROOVIST_WRITE_SET").unwrap());
        let mut files = Vec::new();
        walk(&root, &mut files);
        let spare = spare("every_file_in_a_copied_folder_writes_and_reverts");
        let mut written = 0;
        for path in files {
            let Ok(before) = crate::scan::read(File::open(&path).unwrap()) else {
                continue; // not audio
            };
            let mut file = File::options().read(true).write(true).open(&path).unwrap();
            let album = values_of(&before.tags, "ALBUM");
            let old: Vec<&str> = album.iter().map(String::as_str).collect();
            let name = path.display();
            write(
                &mut file,
                &[field("ALBUM", &["Written"])],
                None,
                &spare,
                "test",
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(read_back(&path, "ALBUM"), ["Written"], "{name}");
            write(&mut file, &[field("ALBUM", &old)], None, &spare, "test")
                .unwrap_or_else(|e| panic!("{name}: revert: {e}"));
            let after = crate::scan::read(File::open(&path).unwrap()).unwrap();
            let (mut a, mut b) = (before.tags.clone(), after.tags.clone());
            a.sort();
            b.sort();
            assert_eq!(a, b, "{name}: the tags it started with");
            assert_eq!(after.duration_ms, before.duration_ms, "{name}");
            written += 1;
        }
        eprintln!("wrote and reverted {written} files");
    }

    #[test]
    fn an_id3v23_tag_stays_v23() {
        use lofty::tag::Accessor;
        let (path, mut file) = copy("mp3.mp3");
        let spare = spare("an_id3v23_tag_stays_v23");
        // Made v2.3, as most taggers write it.
        {
            let mut f = MpegFile::read_from(&mut file, ParseOptions::new()).unwrap();
            let mut tag = f.id3v2().cloned().unwrap_or_default();
            tag.set_title("Song".into());
            f.set_id3v2(tag);
            file.seek(SeekFrom::Start(0)).unwrap();
            f.save_to(&mut file, WriteOptions::default().use_id3v23(true))
                .unwrap();
        }
        write(&mut file, &[field("GENRE", &["Jazz"])], None, &spare, "t").unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let f = MpegFile::read_from(&mut file, ParseOptions::new()).unwrap();
        assert_eq!(f.id3v2().unwrap().original_version(), Id3v2Version::V3);
        assert_eq!(read_back(&path, "GENRE"), ["Jazz"]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_write_cut_short_is_put_back_by_a_recovery() {
        let (path, file) = copy("flac16.flac");
        let before = std::fs::read(&path).unwrap();
        let spare = spare("a_write_cut_short_is_put_back_by_a_recovery");
        // As a write leaves things when the app dies during it: the copy, its record, and
        // a broken file.
        std::fs::write(&spare, &before).unwrap();
        std::fs::write(record_of(&spare), "the file").unwrap();
        file.set_len(100).unwrap();
        recover(&spare, |of| {
            assert_eq!(of, "the file");
            Reopened::File(File::options().write(true).open(&path).unwrap())
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!spare.exists() && !record_of(&spare).exists());

        // A copy whose file can't be opened now waits for the next try.
        std::fs::write(&spare, &before).unwrap();
        std::fs::write(record_of(&spare), "the file").unwrap();
        assert!(recover(&spare, |_| Reopened::Unavailable).is_err());
        assert!(spare.exists() && record_of(&spare).exists());
        // One whose file is gone goes.
        recover(&spare, |_| Reopened::Gone).unwrap();
        assert!(!spare.exists() && !record_of(&spare).exists());
        // A copy without its record: the write never started, or finished.
        std::fs::write(&spare, b"x").unwrap();
        recover(&spare, |_| panic!("not opened")).unwrap();
        assert!(!spare.exists());
        // A record without its copy, or nothing at all: nothing to do.
        std::fs::write(record_of(&spare), "gone").unwrap();
        recover(&spare, |_| panic!("not opened")).unwrap();
        assert!(!record_of(&spare).exists());
        recover(&spare, |_| panic!("not opened")).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn not_audio_is_unsupported() {
        let (path, mut file) = copy("cover.png");
        assert!(matches!(
            write(
                &mut file,
                &[field("ALBUM", &["x"])],
                None,
                &spare("not_audio_is_unsupported"),
                "test"
            ),
            Err(WriteError::Unsupported)
        ));
        std::fs::remove_file(path).unwrap();
    }
}
