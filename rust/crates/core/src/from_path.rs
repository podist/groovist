// SPDX-License-Identifier: MIT
//! Tags from a file's path, for files with none (LIB-16, design notes "Files with no
//! tags"). Bandcamp's WAV downloads and many rips carry no tags; their names usually say
//! what they are: `Artist - Album - 01 Title.wav`, or `01 Title.mp3` in an
//! `Artist - Album` folder.
//!
//! - **File name.** `Artist - Album - 01 Title`, `Artist - 01 Title`, `01 Artist - Title`,
//!   `01 Title`, `01 - Title`, `1. Title`; ` _ ` reads as ` - ` right after an artist the
//!   folders name (`01-The Danger O's _ Title` under `The Danger O's/`).
//! - **Folders**, below the picked folder only. A `CD1` or `Disc 2` folder gives the disc and
//!   is passed over. The album's folder, cleaned of `[FLAC]`-style notes, with a `(2015)`
//!   taken as the year, reads as `Year - Artist - Album`, `Artist - Album`, `Artist--Album`
//!   or `Album`; the folder above it gives the artist only when the album's folder is dated,
//!   holds disc folders, or its files name that artist. When the folders and the name give different artists, the folders'
//!   is the album artist (a compilation stays one album).
//! - A folder gives the album only when the folders also give an artist, so a loose file in
//!   `Messages` or `Downloads` doesn't become an album of that name. With no artist from any
//!   source nothing is taken: such a file stays one with no tags (LIB-15).

/// Tags for a file with none, from its path below the picked folder; empty when the path
/// names no artist.
#[must_use]
pub fn tags(rel_path: &str) -> Vec<(String, String)> {
    let mut dirs: Vec<&str> = rel_path.split('/').collect();
    let file = dirs.pop().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);

    let disc = dirs.last().and_then(|d| disc(d));
    if disc.is_some() {
        dirs.pop();
    }

    let folder = dirs.last().map(|d| folder(d));
    // Artists the folders name, by either rule: ` _ ` only splits a name at one of them.
    let named: Vec<String> = folder
        .iter()
        .filter_map(|f| f.artist.clone())
        .chain((dirs.len() >= 2).then(|| clean(dirs[dirs.len() - 2]).0))
        .collect();
    let name = name(stem, &named);
    // The folder above names the artist only under what is plainly an album's folder: a
    // dated one, or one holding disc folders; or when the file, numbered as an album's track
    // is, names that same artist
    // (`The Danger O's/Play Their Hits/01-The Danger O's _ Song`). Otherwise it's just where
    // things were put (`WhatsApp/WhatsApp Voice Notes`, `Recordings/2025`).
    let albumish = disc.is_some()
        || folder
            .as_ref()
            .is_some_and(|f| f.year.is_some() && !f.album.is_empty());
    let above = (dirs.len() >= 2)
        .then(|| clean(dirs[dirs.len() - 2]).0)
        .filter(|a| {
            albumish
                || (name.number.is_some()
                    && name
                        .artist
                        .as_ref()
                        .is_some_and(|n| n.to_lowercase() == a.to_lowercase()))
        });
    let folder_artist = folder
        .as_ref()
        .and_then(|f| f.artist.clone())
        .or(above.filter(|a| !a.is_empty()));

    let Some(artist) = name.artist.clone().or_else(|| folder_artist.clone()) else {
        return Vec::new();
    };
    // A folder is the album when the folders name an artist too, or it's dated
    // (`2003 - Album`): either way it's an album's folder, not just where a file was put.
    let album = name.album.clone().or_else(|| {
        folder
            .as_ref()
            .filter(|f| folder_artist.is_some() || f.year.is_some())
            .map(|f| f.album.clone())
            .filter(|a| !a.is_empty())
    });

    let mut out = vec![
        ("TITLE".to_owned(), name.title),
        ("ARTIST".to_owned(), artist.clone()),
    ];
    // The folders name one artist and the file another (`VA - Summer Hits/01 Band - Song`):
    // the folder's is the album's, so the tracks stay one album.
    if let Some(album_artist) =
        folder_artist.filter(|a| name.artist.is_some() && a.to_lowercase() != artist.to_lowercase())
    {
        out.push(("ALBUMARTIST".to_owned(), album_artist));
    }
    if let Some(album) = album {
        out.push(("ALBUM".to_owned(), album));
    }
    if let Some(n) = name.number {
        out.push(("TRACKNUMBER".to_owned(), n.to_string()));
    }
    if let Some(d) = disc {
        out.push(("DISCNUMBER".to_owned(), d.to_string()));
    }
    if let Some(year) = folder.and_then(|f| f.year) {
        out.push(("DATE".to_owned(), year));
    }
    out
}

/// What a file name says.
#[derive(Debug, PartialEq, Eq)]
struct Name {
    artist: Option<String>,
    album: Option<String>,
    number: Option<u32>,
    title: String,
}

/// What a file name says; ` _ ` separates only after one of `artists` (the folders').
fn name(stem: &str, artists: &[String]) -> Name {
    // ` _ ` stands for a separator a file system wouldn't take, in `01-Artist _ Title`
    // (`Artist / Title`), when the artist is one the folders name too. Elsewhere it's part
    // of a title (`Song A _ Song B`, `Voice _ note`).
    let stem = match stem.split_once(" _ ") {
        Some((before, after))
            if !stem.contains(" - ")
                && artists
                    .iter()
                    .any(|a| numbered(before).1.to_lowercase() == a.to_lowercase()) =>
        {
            format!("{before} - {after}")
        }
        _ => stem.to_owned(),
    };
    let parts: Vec<&str> = stem.split(" - ").map(str::trim).collect();
    match parts.as_slice() {
        // `01 - Title`
        [n, rest @ ..] if !rest.is_empty() && number_only(n).is_some() => Name {
            artist: None,
            album: None,
            number: number_only(n),
            title: rest.join(" - "),
        },
        // `Artist - Album - 01 Title`: the album is everything between.
        [artist, album @ .., last] if !album.is_empty() => {
            let (number, title) = numbered(last);
            Name {
                artist: Some((*artist).to_owned()),
                album: Some(album.join(" - ")),
                number,
                title,
            }
        }
        // `Artist - 01 Title`, or `01 Artist - Title`.
        [first, last] => {
            let (number, title) = numbered(last);
            let (before, artist) = numbered(first);
            Name {
                artist: Some(artist),
                album: None,
                number: number.or(before),
                title,
            }
        }
        _ => {
            let (number, title) = numbered(stem.trim());
            Name {
                artist: None,
                album: None,
                number,
                title,
            }
        }
    }
}

/// `01 Title`, `1. Title`, `01-Title` → (1, `Title`); otherwise no number.
fn numbered(text: &str) -> (Option<u32>, String) {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let rest = &text[digits..];
        let title = rest.trim_start_matches(['.', '-', '_', ' ', ')']);
        if title.len() < rest.len() && !title.is_empty() {
            return (text[..digits].parse().ok(), title.to_owned());
        }
    }
    (None, text.to_owned())
}

/// A whole part that is a track number: `01`.
fn number_only(text: &str) -> Option<u32> {
    (text.len() <= 3 && !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// `CD1`, `CD 2`, `Disc 2`, `Disk2` → the disc number.
fn disc(dir: &str) -> Option<u32> {
    let lower = dir.to_lowercase();
    let rest = ["cd", "disc", "disk"]
        .iter()
        .find_map(|p| lower.strip_prefix(p))?
        .trim();
    (!rest.is_empty() && rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit()))
        .then(|| rest.parse().ok())
        .flatten()
}

/// What an album folder's name says.
#[derive(Debug, PartialEq, Eq)]
struct Folder {
    artist: Option<String>,
    album: String,
    year: Option<String>,
}

fn folder(dir: &str) -> Folder {
    let (mut cleaned, mut year) = clean(dir);
    // `(2011) Weightless`, `[2011] Weightless`
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(rest) = cleaned.strip_prefix(open)
            && let Some((inner, after)) = rest.split_once(close)
            && is_year(inner)
        {
            year = Some(inner.to_owned());
            cleaned = after.trim().to_owned();
        }
    }
    // `State-Champs--Kings-of-the-New-Age`: words joined by hyphens, parts by two.
    let spaced;
    let text = if !cleaned.contains(' ') && cleaned.contains("--") {
        spaced = cleaned
            .replace("--", " - ")
            .replace('-', " ")
            .replace("   ", " - ");
        spaced.as_str()
    } else {
        cleaned.as_str()
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split(" - ").map(str::trim).filter(|p| !p.is_empty()) {
        if year.is_none() && is_year(part) {
            year = Some(part.to_owned());
        } else {
            parts.push(part);
        }
    }
    match parts.as_slice() {
        [] => Folder {
            artist: None,
            album: String::new(),
            year,
        },
        [album] => Folder {
            artist: None,
            album: (*album).to_owned(),
            year,
        },
        [artist, album @ ..] => Folder {
            artist: Some((*artist).to_owned()),
            album: album.join(" - "),
            year,
        },
    }
}

/// A folder name without its trailing notes (`[FLAC]`, `{FLAC}`, `(2015)`), and the year
/// such a note held.
fn clean(dir: &str) -> (String, Option<String>) {
    let mut text = dir.trim().to_owned();
    let mut year = None;
    while let Some(close) = text.chars().last() {
        let open = match close {
            ']' => '[',
            '}' => '{',
            ')' => '(',
            _ => break,
        };
        let Some(start) = text.rfind(open) else {
            break;
        };
        let inner = &text[start + 1..text.len() - 1];
        if close == ')' {
            if !is_year(inner) {
                break;
            }
            year = Some(inner.to_owned());
        }
        text.truncate(start);
        text = text.trim_end().trim_end_matches(['-', ' ']).to_owned();
    }
    // `Band Discography`: the folder holds the band's albums.
    let cut = text.len().saturating_sub(12);
    if text
        .get(cut..)
        .is_some_and(|end| end.eq_ignore_ascii_case(" discography"))
    {
        text.truncate(cut);
    }
    (text, year)
}

fn is_year(text: &str) -> bool {
    text.len() == 4
        && text.chars().all(|c| c.is_ascii_digit())
        && (text.starts_with("19") || text.starts_with("20"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag<'a>(tags: &'a [(String, String)], field: &str) -> Option<&'a str> {
        tags.iter()
            .find(|(f, _)| f == field)
            .map(|(_, v)| v.as_str())
    }

    /// (artist, album, number, title, disc, year) as found.
    fn read(path: &str) -> [Option<String>; 6] {
        let t = tags(path);
        [
            "ARTIST",
            "ALBUM",
            "TRACKNUMBER",
            "TITLE",
            "DISCNUMBER",
            "DATE",
        ]
        .map(|f| tag(&t, f).map(str::to_owned))
    }

    fn some(v: [Option<&str>; 6]) -> [Option<String>; 6] {
        v.map(|o| o.map(str::to_owned))
    }

    #[test]
    fn bandcamp_names_say_everything() {
        assert_eq!(
            read(
                "Heaven's Gate - Heaven's Gate 3-16/Heaven's Gate - Heaven's Gate 3-16 - 01 Sonic Drift '02.wav"
            ),
            some([
                Some("Heaven's Gate"),
                Some("Heaven's Gate 3-16"),
                Some("1"),
                Some("Sonic Drift '02"),
                None,
                None
            ])
        );
        // At the top of the picked folder too.
        assert_eq!(
            read("Band - A Record - Live - 12 Last One.wav"),
            some([
                Some("Band"),
                Some("A Record - Live"),
                Some("12"),
                Some("Last One"),
                None,
                None
            ])
        );
    }

    #[test]
    fn folders_give_the_artist_and_album() {
        assert_eq!(
            read("Sweet Pill - Where the Heart Is/03 Empty Mind.mp3"),
            some([
                Some("Sweet Pill"),
                Some("Where the Heart Is"),
                Some("3"),
                Some("Empty Mind"),
                None,
                None
            ])
        );
        assert_eq!(
            read(
                "Green Day/2004 - Green Day - American Idiot [HDTracks 24-192 FLAC][2012]/01 American Idiot.flac"
            ),
            some([
                Some("Green Day"),
                Some("American Idiot"),
                Some("1"),
                Some("American Idiot"),
                None,
                Some("2004")
            ])
        );
        assert_eq!(
            read("Death Cab For Cutie - Kintsugi (2015) [FLAC]/1. No Room in Frame.flac"),
            some([
                Some("Death Cab For Cutie"),
                Some("Kintsugi"),
                Some("1"),
                Some("No Room in Frame"),
                None,
                Some("2015")
            ])
        );
        assert_eq!(
            read("State-Champs--Kings-of-the-New-Age/01 Here To Stay.mp3"),
            some([
                Some("State Champs"),
                Some("Kings of the New Age"),
                Some("1"),
                Some("Here To Stay"),
                None,
                None
            ])
        );
        // Artist/Album, with the disc in its own folder.
        assert_eq!(
            read("Equipment/Alternate Side/CD2/01 - Opener.flac"),
            some([
                Some("Equipment"),
                Some("Alternate Side"),
                Some("1"),
                Some("Opener"),
                Some("2"),
                None
            ])
        );
    }

    #[test]
    fn a_number_before_the_artist_and_years_in_front() {
        assert_eq!(
            read("2003 - The Fall of Troy/01 TFOT - Rockstar Nailbomb!.mp3"),
            some([
                Some("TFOT"),
                Some("The Fall of Troy"),
                Some("1"),
                Some("Rockstar Nailbomb!"),
                None,
                Some("2003")
            ])
        );
        assert_eq!(
            read(
                "Animals as Leaders Discography [FLAC] [Progressive Metal, Djent]/(2011) Weightless/02 - Odessa.flac"
            ),
            some([
                Some("Animals as Leaders"),
                Some("Weightless"),
                Some("2"),
                Some("Odessa"),
                None,
                Some("2011")
            ])
        );
    }

    #[test]
    fn underscores_separate_and_an_artist_folder_named_in_the_file_counts() {
        assert_eq!(
            read("The Danger O's/Play Their Hits/01-The Danger O's _ Birthday Shoes.wav"),
            some([
                Some("The Danger O's"),
                Some("Play Their Hits"),
                Some("1"),
                Some("Birthday Shoes"),
                None,
                None
            ])
        );
        assert_eq!(
            read(
                "The Danger O's/The Danger O's - Present A Sequence/05-The Danger O's _ Linolium Mile.wav"
            ),
            some([
                Some("The Danger O's"),
                Some("Present A Sequence"),
                Some("5"),
                Some("Linolium Mile"),
                None,
                None
            ])
        );
    }

    #[test]
    fn underscores_elsewhere_and_unnumbered_files_stay_as_they_were() {
        assert_eq!(
            read("Band - Album/03 Song A _ Song B.flac"),
            some([
                Some("Band"),
                Some("Album"),
                Some("3"),
                Some("Song A _ Song B"),
                None,
                None
            ])
        );
        assert_eq!(tags("Messages/Voice _ note.mp3"), []);
        // Loose in an artist's folder, unnumbered: a single, not an album named Singles.
        assert_eq!(
            read("Band/Singles/Band - Song.mp3"),
            some([Some("Band"), None, None, Some("Song"), None, None])
        );
    }

    #[test]
    fn compilations_keep_together_and_long_folders_keep_their_ends() {
        let t = tags("VA - Summer Hits/01 Band A - Song.mp3");
        assert_eq!(tag(&t, "ALBUMARTIST"), Some("VA"));
        assert_eq!(tag(&t, "ARTIST"), Some("Band A"));
        assert_eq!(tag(&t, "ALBUM"), Some("Summer Hits"));
        // The same artist twice is no compilation.
        assert_eq!(
            tag(&tags("Band - Album/01 Band - Song.mp3"), "ALBUMARTIST"),
            None
        );
        assert_eq!(folder("Band - A Record - Live").album, "A Record - Live");
        // Not on a character's middle.
        assert_eq!(clean("東京事変!").0, "東京事変!");
        assert_eq!(clean("Sigur Rós Discography").0, "Sigur Rós");
    }

    #[test]
    fn a_folder_alone_is_no_album() {
        // Folders above loose files name nothing.
        assert_eq!(tags("WhatsApp/WhatsApp Voice Notes/PTT-20250607.opus"), []);
        assert_eq!(tags("Recordings/2025/memo.m4a"), []);
        assert_eq!(
            read("Music/Downloads/Some Band - 04 Song.mp3"),
            some([Some("Some Band"), None, Some("4"), Some("Song"), None, None])
        );
        // No artist anywhere: a voice note, a recording. Nothing is taken.
        assert_eq!(tags("Messages/20250607_190706.mp3"), []);
        assert_eq!(tags("christmas somewhere.wav"), []);
        assert_eq!(tags("1997 - Dude Ranch/1. Pathetic.mp3"), []);
        // An artist from the name, but the folder is just where it was put: a single.
        assert_eq!(
            read("Downloads/Some Band - 04 Song.mp3"),
            some([Some("Some Band"), None, Some("4"), Some("Song"), None, None])
        );
    }

    #[test]
    fn names_without_numbers_keep_their_titles() {
        assert_eq!(numbered("Intro"), (None, "Intro".to_owned()));
        assert_eq!(numbered("1979"), (None, "1979".to_owned()));
        assert_eq!(numbered("99 Problems"), (Some(99), "Problems".to_owned()));
        assert_eq!(numbered("07-Ambien"), (Some(7), "Ambien".to_owned()));
        assert_eq!(name("02 - Eventually", &[]).number, Some(2));
        assert_eq!(disc("Disc 2"), Some(2));
        assert_eq!(disc("Discography"), None);
        assert_eq!(folder("Album [FLAC] (live)").album, "Album [FLAC] (live)");
        assert_eq!(folder("[FLAC]").album, "");
    }
}
