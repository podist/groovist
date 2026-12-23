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
use lofty::ogg::{OpusFile, VorbisFile};
use lofty::probe::Probe;
use lofty::tag::{ItemKey, ItemValue, MergeTag, SplitTag, Tag, TagExt, TagItem, TagType};

/// Fields to write: each Vorbis comment name with its values (none: removed).
pub type Fields = [(String, Vec<String>)];

/// Why a write didn't happen, or didn't stick.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("this kind of file can't be written to")]
    Unsupported,
    #[error("{0} can't be written to this kind of file")]
    Field(String),
    #[error("the file didn't read back as written, so it was put back")]
    Check,
    #[error("the file doesn't hold the values expected, so it wasn't written")]
    Changed,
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
/// and every other field reads as before. With `expect`, writes only if the file holds
/// those values now. `spare` is where the file is copied first, to put it back if anything
/// fails (MET-4); `of` says which file it is, kept beside the copy (see [`recover`]) until
/// the write is done.
///
/// # Errors
/// If the format or a field can't be written, the file can't be read or written, it
/// doesn't hold what's expected, or the check fails. The file is as it was, unless the
/// error is [`WriteError::Restore`].
pub fn write(
    file: &mut File,
    fields: &Fields,
    expect: Option<&Fields>,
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
    if let Some(expect) = expect
        && !expect
            .iter()
            .all(|(f, want)| values_of(&before, f) == *want)
    {
        return Err(WriteError::Changed);
    }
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
    let result = apply(file, fields).and_then(|()| {
        if reads_back(file, fields, &before)? {
            Ok(())
        } else {
            Err(WriteError::Check)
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

/// Puts back a spare copy left by a write that didn't finish, the app having died during
/// it: `reopen` opens, for writing, the file named by the `of` given to [`write`]. A copy
/// whose file can't be opened (gone, or no access) is dropped: there's nothing to put it
/// into. Returns the name of the file put back, if any.
///
/// # Errors
/// If the copy can't be put back: it stays, for the next try.
pub fn recover(
    spare: &Path,
    reopen: impl FnOnce(&str) -> Option<File>,
) -> Result<Option<String>, std::io::Error> {
    let record = record_of(spare);
    if !spare.exists() {
        std::fs::remove_file(&record).ok();
        return Ok(None);
    }
    let of = match std::fs::read_to_string(&record) {
        Ok(of) => of,
        // No record: the write hadn't started, or had finished. The file is whole.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::remove_file(spare).ok();
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let restored = match reopen(&of) {
        Some(mut file) => {
            put_back(&mut file, &mut File::open(spare)?)?;
            Some(of)
        }
        None => None,
    };
    std::fs::remove_file(&record)?;
    std::fs::remove_file(spare).ok();
    Ok(restored)
}

/// Puts the copy back over `file`.
fn put_back(file: &mut File, copy: &mut File) -> Result<(), std::io::Error> {
    file.seek(SeekFrom::Start(0))?;
    copy.seek(SeekFrom::Start(0))?;
    let len = std::io::copy(copy, file)?;
    file.set_len(len)?;
    file.sync_all()
}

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

/// Whether every field reads back with the values asked for, and every other one as it
/// was `before`.
fn reads_back(
    file: &mut File,
    fields: &Fields,
    before: &[(String, String)],
) -> Result<bool, WriteError> {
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
    Ok(fields.iter().all(|(f, want)| values_of(&now, f) == *want) && rest(&now) == rest(before))
}

/// Writes `fields` into the file's own tag, made if it has none.
fn apply(file: &mut File, fields: &Fields) -> Result<(), WriteError> {
    let ty = file_type(file)?;
    let options = ParseOptions::new().read_properties(false);
    let write = WriteOptions::default();
    match ty {
        Some(FileType::Flac) => {
            let mut f = FlacFile::read_from(file, options)?;
            let mut tag = f.vorbis_comments().cloned().unwrap_or_default();
            vorbis(&mut tag, fields);
            f.set_vorbis_comments(tag);
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Vorbis) => {
            let mut f = VorbisFile::read_from(file, options)?;
            vorbis(f.vorbis_comments_mut(), fields);
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Opus) => {
            let mut f = OpusFile::read_from(file, options)?;
            vorbis(f.vorbis_comments_mut(), fields);
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Mpeg) => {
            let mut f = MpegFile::read_from(file, options)?;
            let write = id3_options(f.id3v2());
            match f.id3v2().cloned() {
                Some(tag) => f.set_id3v2(id3v2(tag, fields)?),
                None if save_scanned(file, fields)? => return Ok(()),
                None => f.set_id3v2(id3v2(Id3v2Tag::default(), fields)?),
            };
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Wav) => {
            let mut f = WavFile::read_from(file, options)?;
            let write = id3_options(f.id3v2());
            match f.id3v2().cloned() {
                Some(tag) => f.set_id3v2(id3v2(tag, fields)?),
                None if save_scanned(file, fields)? => return Ok(()),
                None => f.set_id3v2(id3v2(Id3v2Tag::default(), fields)?),
            };
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Aiff) => {
            let mut f = AiffFile::read_from(file, options)?;
            let write = id3_options(f.id3v2());
            match f.id3v2().cloned() {
                Some(tag) => f.set_id3v2(id3v2(tag, fields)?),
                None if save_scanned(file, fields)? => return Ok(()),
                None => f.set_id3v2(id3v2(Id3v2Tag::default(), fields)?),
            };
            rewind(file)?;
            f.save_to(file, write)?;
        }
        Some(FileType::Mp4) => {
            let mut f = Mp4File::read_from(file, options)?;
            let ilst = f.ilst().cloned().unwrap_or_default();
            let (rest, mut tag) = ilst.split_tag();
            generic(&mut tag, fields)?;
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

/// An `ID3v2` tag with `fields` set, keeping every frame the generic view can't hold.
fn id3v2(tag: Id3v2Tag, fields: &Fields) -> Result<Id3v2Tag, WriteError> {
    let (rest, mut generic_tag) = tag.split_tag();
    generic(&mut generic_tag, fields)?;
    Ok(rest.merge_tag(generic_tag))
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
        // ID3 and MP4 track numbers are numbers: "x" is dropped, so the check fails.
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
            assert!(matches!(err, WriteError::Check), "{name}: {err}");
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
    fn a_file_that_doesnt_hold_whats_expected_isnt_written() {
        let (path, mut file) = copy("flac16.flac");
        let before = std::fs::read(&path).unwrap();
        let spare = spare("a_file_that_doesnt_hold_whats_expected_isnt_written");
        let err = write(
            &mut file,
            &[field("ALBUM", &["Old"])],
            Some(&[field("ALBUM", &["Changed elsewhere"])]),
            &spare,
            "test",
        )
        .unwrap_err();
        assert!(matches!(err, WriteError::Changed), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        write(
            &mut file,
            &[field("ALBUM", &["Old"])],
            Some(&[field("ALBUM", &["Record"])]),
            &spare,
            "test",
        )
        .unwrap();
        assert_eq!(read_back(&path, "ALBUM"), ["Old"]);
        std::fs::remove_file(path).unwrap();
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
        let named = recover(&spare, |of| {
            assert_eq!(of, "the file");
            File::options().write(true).open(&path).ok()
        })
        .unwrap();
        assert_eq!(named.as_deref(), Some("the file"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!spare.exists() && !record_of(&spare).exists());

        // A copy without its record: the write never started, or finished.
        std::fs::write(&spare, b"x").unwrap();
        assert_eq!(recover(&spare, |_| panic!("not opened")).unwrap(), None);
        assert!(!spare.exists());
        // A record without its copy, or a file that can't be opened: dropped.
        std::fs::write(record_of(&spare), "gone").unwrap();
        assert_eq!(recover(&spare, |_| panic!("not opened")).unwrap(), None);
        std::fs::write(&spare, b"x").unwrap();
        std::fs::write(record_of(&spare), "gone").unwrap();
        assert_eq!(recover(&spare, |_| None).unwrap(), None);
        assert!(!spare.exists() && !record_of(&spare).exists());
        // Nothing left over: nothing to do.
        assert_eq!(recover(&spare, |_| panic!("not opened")).unwrap(), None);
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
