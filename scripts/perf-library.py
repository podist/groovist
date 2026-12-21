#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Write a synthetic music library for the performance targets (PRF-1 to PRF-3).

    scripts/perf-library.py <tracks> <out-dir> [--folder-covers]

Every track is the same second of silent 8 kHz FLAC with its own tags, so 10,000 tracks fit
in about 30 MB plus covers. Albums have ten tracks in Artist/Album folders; every tenth
album is a two-disc set in disc subfolders, every twentieth a Various Artists compilation.
Half the albums embed a cover in each track, the other half have a cover.jpg in the folder;
with --folder-covers all of them use cover.jpg, which keeps 50,000 tracks to about 200 MB.
Needs ffmpeg for the template audio and the cover image.
"""

import random
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

WORDS = (
    "amber black blue broken burning city cold crystal dark dawn deep desert distant dream "
    "echo electric empty endless falling fire floating forest ghost glass gold golden green "
    "grey heavy hidden hollow iron last light little lost low midnight mirror morning neon "
    "night ocean pale paper quiet rain red river rust salt shadow silent silver slow small "
    "smoke snow soft southern static stone storm summer sun sweet tide velvet violet wild "
    "winter wire wooden"
).split()


def block(kind: int, body: bytes, last: bool) -> bytes:
    return struct.pack(">I", (0x80 if last else 0) << 24 | kind << 24 | len(body)) + body


def comments(tags: list[tuple[str, str]]) -> bytes:
    vendor = b"groovist perf-library"
    out = struct.pack("<I", len(vendor)) + vendor + struct.pack("<I", len(tags))
    for key, value in tags:
        field = f"{key}={value}".encode()
        out += struct.pack("<I", len(field)) + field
    return out


def picture(jpeg: bytes) -> bytes:
    mime = b"image/jpeg"
    return (
        struct.pack(">II", 3, len(mime)) + mime + struct.pack(">I", 0)
        + struct.pack(">IIIII", 600, 600, 24, 0, len(jpeg)) + jpeg
    )


def template(tmp: Path) -> tuple[bytes, bytes, bytes]:
    """The STREAMINFO block body and the audio frames of a silent second, and a cover."""
    flac, jpeg = tmp / "t.flac", tmp / "c.jpg"
    run = ["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi"]
    subprocess.run([*run, "-i", "anullsrc=r=8000:cl=mono", "-t", "1", "-sample_fmt", "s16",
                    str(flac)], check=True)
    subprocess.run([*run, "-i", "testsrc=size=600x600:rate=1", "-frames:v", "1", "-q:v", "5",
                    str(jpeg)], check=True)
    data = flac.read_bytes()
    pos, info = 4, b""
    while True:
        head = data[pos]
        size = int.from_bytes(data[pos + 1:pos + 4], "big")
        if head & 0x7F == 0:
            info = data[pos + 4:pos + 4 + size]
        pos += 4 + size
        if head & 0x80:
            return info, data[pos:], jpeg.read_bytes()


def name(rng: random.Random, words: int) -> str:
    return " ".join(rng.choice(WORDS) for _ in range(words)).title()


def main() -> None:
    tracks, out = int(sys.argv[1]), Path(sys.argv[2])
    folder_covers = "--folder-covers" in sys.argv[3:]
    rng = random.Random(tracks)
    with tempfile.TemporaryDirectory() as tmp:
        info, frames, jpeg = template(Path(tmp))
    artists = [f"{name(rng, 2)} {i}" for i in range(max(1, tracks // 40))]
    written = 0
    album = 0
    while written < tracks:
        album += 1
        compilation = album % 20 == 0
        discs = 2 if album % 10 == 0 else 1
        artist = "Various Artists" if compilation else rng.choice(artists)
        title = f"{name(rng, rng.randint(1, 3))} {album}"
        year = str(rng.randint(1960, 2025))
        folder = out / artist / f"{year} - {title}"
        embedded = album % 2 == 0 and not folder_covers
        folder.mkdir(parents=True, exist_ok=True)
        if not embedded:
            (folder / "cover.jpg").write_bytes(jpeg)
        for disc in range(1, discs + 1):
            here = folder / f"CD{disc}" if discs > 1 else folder
            here.mkdir(exist_ok=True)
            for number in range(1, 11):
                if written == tracks:
                    break
                track_title = name(rng, rng.randint(1, 4))
                tags = [
                    ("TITLE", track_title),
                    ("ARTIST", rng.choice(artists) if compilation else artist),
                    ("ALBUM", title),
                    ("ALBUMARTIST", artist),
                    ("DATE", year),
                    ("TRACKNUMBER", str(number)),
                    ("DISCNUMBER", str(disc)),
                ]
                if compilation:
                    tags.append(("COMPILATION", "1"))
                blocks = [block(0, info, False)]
                if embedded:
                    blocks.append(block(6, picture(jpeg), False))
                blocks.append(block(4, comments(tags), True))
                path = here / f"{number:02} {track_title}.flac"
                path.write_bytes(b"fLaC" + b"".join(blocks) + frames)
                written += 1
    print(f"{written} tracks in {album} albums under {out}")


if __name__ == "__main__":
    main()
