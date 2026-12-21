// SPDX-License-Identifier: MIT
//! A track's content hash (LIB-4, design notes "Identity"): the second key that rematches a
//! file after it was moved or renamed. It covers the core tags, the duration and the first
//! audio bytes, so a tag block grown or rewritten elsewhere (a new comment, embedded art)
//! leaves it unchanged, while a different recording doesn't.

use std::io::{self, Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};

/// How much audio is hashed: enough to tell recordings apart, little enough to read fast.
const AUDIO_BYTES: u64 = 64 * 1024;

/// The tag fields in the hash.
const CORE: &[&str] = &["ARTIST", "ALBUM", "TITLE", "TRACKNUMBER"];

/// The hash's length in bytes (SHA-256, truncated: this tells files apart, it isn't a
/// security boundary).
pub const LEN: usize = 16;

/// The content hash of a file whose tags and duration have been read, from its first
/// audio bytes.
///
/// # Errors
/// If the file can't be read.
pub fn content_hash<R: Read + Seek>(
    file: &mut R,
    tags: &[(String, String)],
    duration_ms: u64,
) -> io::Result<Vec<u8>> {
    let mut h = Sha256::new();
    for field in CORE {
        for (f, v) in tags.iter().filter(|(f, _)| f == field) {
            h.update(f.as_bytes());
            h.update([0]);
            h.update(v.as_bytes());
            h.update([0]);
        }
    }
    h.update(duration_ms.to_le_bytes());
    let (start, len) = audio_range(file)?;
    let audio = if is_ogg(file)? {
        ogg_payload(file, start)?
    } else {
        file.seek(SeekFrom::Start(start))?;
        let mut audio = Vec::new();
        file.take(len.map_or(AUDIO_BYTES, |l| l.min(AUDIO_BYTES)))
            .read_to_end(&mut audio)?;
        audio
    };
    h.update(&audio);
    Ok(h.finalize()[..LEN].to_vec())
}

/// Where the audio starts (see [`audio_range`]).
///
/// # Errors
/// If the file can't be read.
pub fn audio_start<R: Read + Seek>(file: &mut R) -> io::Result<u64> {
    Ok(audio_range(file)?.0)
}

/// Where the audio starts, past any tag or header blocks: FLAC metadata, `ID3v2` (MP3,
/// ADTS AAC), RIFF and AIFF chunks up to the sample data, MP4 atoms up to `mdat`, Ogg
/// header pages; 0 for anything else. Then its length, where the container gives one
/// (WAV, AIFF, MP4), since tags can follow the audio there.
///
/// # Errors
/// If the file can't be read.
pub fn audio_range<R: Read + Seek>(file: &mut R) -> io::Result<(u64, Option<u64>)> {
    let mut head = [0u8; 12];
    file.seek(SeekFrom::Start(0))?;
    let n = read_up_to(file, &mut head)?;
    let head = &head[..n];
    Ok(if head.starts_with(b"fLaC") || head.starts_with(b"ID3") {
        (past_id3_and_flac(file)?, None)
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE") {
        chunks(file, 12, *b"data", false)?.map_or((0, None), |(at, len)| (at + 8, Some(len)))
    } else if head.starts_with(b"FORM") && matches!(head.get(8..12), Some(b"AIFF" | b"AIFC")) {
        // SSND's own header (offset, block size) comes before the samples.
        chunks(file, 12, *b"SSND", true)?.map_or((0, None), |(at, len)| {
            (at + 16, Some(len.saturating_sub(8)))
        })
    } else if head.get(4..8) == Some(b"ftyp") {
        mp4(file)?.map_or((0, None), |(at, len)| (at, Some(len)))
    } else if head.starts_with(b"OggS") {
        (ogg(file)?, None)
    } else {
        (0, None)
    })
}

/// Fills as much of `buf` as the file has; returns how much.
fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Reads exactly `N` bytes at `at`, or None past the end.
fn bytes_at<const N: usize, R: Read + Seek>(r: &mut R, at: u64) -> io::Result<Option<[u8; N]>> {
    let mut buf = [0u8; N];
    r.seek(SeekFrom::Start(at))?;
    Ok((read_up_to(r, &mut buf)? == N).then_some(buf))
}

/// Past any `ID3v2` tags (MP3, ADTS AAC, sometimes FLAC), one after another, then past
/// FLAC's metadata blocks if a FLAC stream follows.
fn past_id3_and_flac<R: Read + Seek>(r: &mut R) -> io::Result<u64> {
    let mut at = 0;
    while let Some(h) = bytes_at::<10, _>(r, at)? {
        if h.starts_with(b"ID3") {
            at += id3(&h);
        } else {
            if h.starts_with(b"fLaC") {
                at = flac(r, at)?;
            }
            break;
        }
    }
    Ok(at)
}

/// Past FLAC's metadata blocks (each a 4-byte header with a last-block flag and a 24-bit
/// length), from the `fLaC` marker at `at`.
fn flac<R: Read + Seek>(r: &mut R, mut at: u64) -> io::Result<u64> {
    at += 4;
    while let Some(h) = bytes_at::<4, _>(r, at)? {
        at += 4 + u64::from(u32::from_be_bytes([0, h[1], h[2], h[3]]));
        if h[0] & 0x80 != 0 {
            break;
        }
    }
    Ok(at)
}

/// Past an `ID3v2` tag: its synchsafe size, plus the footer if flagged.
fn id3(head: &[u8; 10]) -> u64 {
    let size = head[6..10]
        .iter()
        .fold(0u64, |acc, b| (acc << 7) | u64::from(b & 0x7f));
    let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
    10 + size + footer
}

/// The offset and length of the chunk `id` in a RIFF (little-endian sizes) or AIFF
/// (big-endian) file, walking chunks from `at`. Chunks are padded to an even length.
fn chunks<R: Read + Seek>(
    r: &mut R,
    mut at: u64,
    id: [u8; 4],
    big_endian: bool,
) -> io::Result<Option<(u64, u64)>> {
    while let Some(h) = bytes_at::<8, _>(r, at)? {
        let size = [h[4], h[5], h[6], h[7]];
        let size = u64::from(if big_endian {
            u32::from_be_bytes(size)
        } else {
            u32::from_le_bytes(size)
        });
        if h[..4] == id {
            return Ok(Some((at, size)));
        }
        at += 8 + size + (size & 1);
    }
    Ok(None)
}

/// The start and length of an MP4's `mdat` payload, walking its top-level atoms.
fn mp4<R: Read + Seek>(r: &mut R) -> io::Result<Option<(u64, u64)>> {
    let mut at = 0;
    while let Some(h) = bytes_at::<8, _>(r, at)? {
        let (mut size, mut header) = (u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]])), 8);
        if size == 1 {
            // A 64-bit size follows the type.
            let Some(big) = bytes_at::<8, _>(r, at + 8)? else {
                break;
            };
            size = u64::from_be_bytes(big);
            header = 16;
        }
        let mdat = &h[4..8] == b"mdat";
        if size == 0 && mdat {
            // The payload runs to the end of the file.
            return Ok(Some((at + header, u64::MAX)));
        }
        if size < header {
            // 0 ("to the end", not mdat) or damaged: no mdat to find.
            break;
        }
        if mdat {
            return Ok(Some((at + header, size - header)));
        }
        // A size past any real file ends the walk rather than wrapping around.
        let Some(next) = at.checked_add(size) else {
            break;
        };
        at = next;
    }
    Ok(None)
}

/// Whether the file is an Ogg stream.
fn is_ogg<R: Read + Seek>(r: &mut R) -> io::Result<bool> {
    Ok(bytes_at::<4, _>(r, 0)? == Some(*b"OggS"))
}

/// Up to [`AUDIO_BYTES`] of Ogg page payloads from the page at `at`, without the page
/// headers: their sequence numbers and checksums change whenever the comment header
/// grows by a page, while the audio packets don't.
fn ogg_payload<R: Read + Seek>(r: &mut R, mut at: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    while (out.len() as u64) < AUDIO_BYTES {
        let Some(h) = bytes_at::<27, _>(r, at)? else {
            break;
        };
        if &h[..4] != b"OggS" {
            break;
        }
        let segments = usize::from(h[26]);
        let mut table = vec![0u8; segments];
        if read_up_to(r, &mut table)? < segments {
            break;
        }
        let body: u64 = table.iter().map(|&b| u64::from(b)).sum();
        let want = body.min(AUDIO_BYTES - out.len() as u64);
        r.take(want).read_to_end(&mut out)?;
        at += 27 + segments as u64 + body;
    }
    Ok(out)
}

/// The first Ogg page past the codec's header pages: the first with a granule position
/// (header pages have 0).
fn ogg<R: Read + Seek>(r: &mut R) -> io::Result<u64> {
    let mut at = 0;
    while let Some(h) = bytes_at::<27, _>(r, at)? {
        if &h[..4] != b"OggS" {
            break;
        }
        let granule = u64::from_le_bytes([h[6], h[7], h[8], h[9], h[10], h[11], h[12], h[13]]);
        if granule != 0 && granule != u64::MAX {
            return Ok(at);
        }
        let segments = usize::from(h[26]);
        let mut table = vec![0u8; segments];
        r.seek(SeekFrom::Start(at + 27))?;
        if read_up_to(r, &mut table)? < segments {
            break;
        }
        let body: u64 = table.iter().map(|&b| u64::from(b)).sum();
        at += 27 + segments as u64 + body;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Cursor;
    use std::path::{Path, PathBuf};

    use lofty::config::WriteOptions;
    use lofty::prelude::*;

    use super::*;

    fn data(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name)
    }

    /// The file's bytes from its audio start.
    fn audio(name: &str) -> (u64, Vec<u8>) {
        let bytes = std::fs::read(data(name)).unwrap();
        let start = audio_start(&mut Cursor::new(&bytes)).unwrap();
        (start, bytes)
    }

    #[test]
    fn finds_the_audio_in_every_format() {
        for name in ["flac16.flac", "flac24.flac"] {
            let (at, b) = audio(name);
            let at = usize::try_from(at).unwrap();
            // A FLAC frame's sync code.
            assert_eq!((b[at], b[at + 1] & 0xfe), (0xff, 0xf8), "{name}");
        }
        let (at, b) = audio("mp3.mp3");
        let at = usize::try_from(at).unwrap();
        assert!(
            at > 10 && b[at] == 0xff && b[at + 1] & 0xe0 == 0xe0,
            "mp3 frame sync"
        );
        let (at, b) = audio("adts.aac");
        assert_eq!((at, b[0], b[1] & 0xf0), (0, 0xff, 0xf0));
        let (at, b) = audio("wav24.wav");
        let at = usize::try_from(at).unwrap();
        assert_eq!(&b[at - 8..at - 4], b"data");
        let (at, b) = audio("aiff16.aiff");
        let at = usize::try_from(at).unwrap();
        assert_eq!(&b[at - 16..at - 12], b"SSND");
        for name in ["m4a-aac.m4a", "m4a-alac.m4a"] {
            let (at, b) = audio(name);
            let at = usize::try_from(at).unwrap();
            assert_eq!(&b[at - 4..at], b"mdat", "{name}");
        }
        for name in ["vorbis.ogg", "opus.opus"] {
            let (at, b) = audio(name);
            let at = usize::try_from(at).unwrap();
            assert!(at > 0, "{name}");
            assert_eq!(&b[at..at + 4], b"OggS", "{name}");
        }
    }

    #[test]
    fn anything_else_starts_at_zero() {
        for bytes in [&b"just some bytes"[..], b"", b"ID3", b"OggSxx"] {
            assert_eq!(audio_start(&mut Cursor::new(bytes)).unwrap(), 0);
        }
        // An MP4 whose first atom runs to the end (size 0) has no mdat to find.
        let mp4 = [&[0, 0, 0, 0][..], b"ftypM4A ", &[0; 8]].concat();
        assert_eq!(audio_start(&mut Cursor::new(mp4)).unwrap(), 0);
        // A 64-bit atom size, then mdat.
        let mut big = [&[0, 0, 0, 1][..], b"ftyp", &24u64.to_be_bytes(), &[0; 8]].concat();
        big.extend_from_slice(&[0, 0, 0, 8]);
        big.extend_from_slice(b"mdat");
        assert_eq!(audio_start(&mut Cursor::new(big)).unwrap(), 32);
        // A WAV with no data chunk.
        let wav = [&b"RIFF"[..], &[0; 4], b"WAVEfmt ", &[2, 0, 0, 0, 1, 2]].concat();
        assert_eq!(audio_start(&mut Cursor::new(wav)).unwrap(), 0);
        // An MP4 cut off inside a 64-bit atom size.
        let cut = [&[0, 0, 0, 1][..], b"ftypM4A "].concat();
        assert_eq!(audio_start(&mut Cursor::new(cut)).unwrap(), 0);
        // An Ogg header page whose segment table is cut off, and one followed by junk.
        let mut page = [&b"OggS"[..], &[0; 22], &[1]].concat();
        assert_eq!(audio_start(&mut Cursor::new(&page)).unwrap(), 0);
        page.extend_from_slice(&[0]);
        page.extend_from_slice(&[b'x'; 27]);
        assert_eq!(audio_start(&mut Cursor::new(&page)).unwrap(), 0);
    }

    #[test]
    fn damaged_mp4_sizes_end_the_walk() {
        let ftyp = [&[0, 0, 0, 8][..], b"ftyp"].concat();
        // A 64-bit size that would wrap the offset back to the start.
        let wrap = [
            &ftyp[..],
            &[0, 0, 0, 1],
            b"free",
            &(u64::MAX - 7).to_be_bytes(),
        ]
        .concat();
        assert_eq!(audio_start(&mut Cursor::new(wrap)).unwrap(), 0);
        // An mdat smaller than its own header.
        let tiny = [&ftyp[..], &[0, 0, 0, 4], b"mdat"].concat();
        assert_eq!(audio_start(&mut Cursor::new(tiny)).unwrap(), 0);
        // An mdat that runs to the end of the file (size 0) is fine.
        let open = [&ftyp[..], &[0, 0, 0, 0], b"mdat", &[7; 4]].concat();
        let mut file = Cursor::new(open);
        assert_eq!(audio_range(&mut file).unwrap(), (16, Some(u64::MAX)));
        let audio = content_hash(&mut file, &[], 0).unwrap();
        assert_eq!(audio.len(), LEN);
    }

    #[test]
    fn skips_every_id3_tag_and_flac_blocks_behind_one() {
        let flac = std::fs::read(data("flac16.flac")).unwrap();
        let start = audio_start(&mut Cursor::new(&flac)).unwrap();
        let tag = [&b"ID3"[..], &[4, 0, 0], &[0, 0, 0, 5], &[0; 5]].concat();
        let tagged = [&tag[..], &tag, &flac].concat();
        assert_eq!(audio_start(&mut Cursor::new(tagged)).unwrap(), start + 30);
    }

    #[test]
    fn damaged_ogg_audio_still_hashes() {
        let full = std::fs::read(data("vorbis.ogg")).unwrap();
        let at = usize::try_from(audio_start(&mut Cursor::new(&full)).unwrap()).unwrap();
        let hash = |b: &[u8]| content_hash(&mut Cursor::new(b), &[], 0).unwrap();
        // Junk after the last page is left out.
        let mut junk = full.clone();
        junk.extend_from_slice(&[b'x'; 64]);
        assert_eq!(hash(&junk), hash(&full));
        // Cut off in the first audio page's segment table: no audio left to hash.
        assert_ne!(hash(&full[..at + 28]), hash(&full));
    }

    fn hash(path: &Path) -> Vec<u8> {
        let t = crate::scan::read(File::open(path).unwrap()).unwrap();
        assert_eq!(t.content_hash.len(), LEN);
        t.content_hash
    }

    /// A copy of a test file in a fresh directory.
    fn copy(name: &str, test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("groovist-hash-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join(name);
        std::fs::copy(data(name), &to).unwrap();
        to
    }

    fn retag(path: &Path, key: ItemKey, value: &str) {
        let mut file = lofty::read_from_path(path).unwrap();
        if file.primary_tag_mut().is_none() {
            // A WAV with only RIFF INFO: edit that.
            file.first_tag_mut()
                .unwrap()
                .insert_text(key, value.to_owned());
        } else {
            file.primary_tag_mut()
                .unwrap()
                .insert_text(key, value.to_owned());
        }
        file.save_to_path(path, WriteOptions::default()).unwrap();
    }

    #[test]
    fn a_grown_tag_block_keeps_the_hash_a_new_title_doesnt() {
        for name in [
            "flac16.flac",
            "mp3.mp3",
            "m4a-alac.m4a",
            "vorbis.ogg",
            "opus.opus",
            "wav24.wav",
            "aiff16.aiff",
        ] {
            let path = copy(name, "retag");
            let before = hash(&path);
            let size = std::fs::metadata(&path).unwrap().len();
            // A long comment moves the audio further into the file.
            retag(&path, ItemKey::Comment, &"x".repeat(20_000));
            assert!(
                std::fs::metadata(&path).unwrap().len() > size,
                "{name}: tag grew"
            );
            assert_eq!(hash(&path), before, "{name}");
            retag(&path, ItemKey::TrackTitle, "Another Song");
            assert_ne!(hash(&path), before, "{name}");
        }
    }

    #[test]
    fn different_recordings_hash_differently() {
        assert_ne!(hash(&data("flac16.flac")), hash(&data("flac24.flac")));
    }
}
