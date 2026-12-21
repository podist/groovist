#!/bin/sh
# SPDX-License-Identifier: MIT
# Regenerates the scanner's test files: a fraction of a second of silence in each format
# groovist reads (LIB-2), tagged. Needs ffmpeg (with libmp3lame and libopus) and metaflac.
# The files are checked in; run this only to change them.
set -eu
out="$(cd "$(dirname "$0")/.." && pwd)/rust/crates/core/tests/data"
mkdir -p "$out"
cd "$out"
src="-f lavfi -i anullsrc=r=44100:cl=stereo -t 0.2"
tags="-metadata title=Song -metadata artist=Band -metadata album=Record -metadata album_artist=Band -metadata track=3/9 -metadata disc=1/2 -metadata date=1999"
ff() { ffmpeg -hide_banner -loglevel error -y $src "$@"; }

ff $tags -c:a flac -sample_fmt s16 flac16.flac
ff $tags -c:a flac -sample_fmt s32 -ar 96000 flac24.flac
ff $tags -c:a pcm_s24le wav24.wav
ff $tags -c:a pcm_s16be -write_id3v2 1 aiff16.aiff
ff $tags -c:a alac m4a-alac.m4a
ff $tags -c:a aac -b:a 64k m4a-aac.m4a
ff $tags -c:a libmp3lame -b:a 64k -id3v2_version 4 mp3.mp3
ff $tags -c:a libopus -b:a 32k opus.opus
ff $tags -c:a vorbis -strict -2 -ac 2 vorbis.ogg
# Raw AAC (ADTS) has no tag of its own: also the untagged case.
ff -c:a aac -b:a 64k -f adts adts.aac

# Multi-value fields and MusicBrainz IDs (FLAC: one comment per value).
metaflac --remove-tag=ARTIST --set-tag=ARTIST=One --set-tag=ARTIST=Two \
  --set-tag=MUSICBRAINZ_ALBUMID=0b0b0b0b-0000-4000-8000-000000000001 flac16.flac

printf 'not audio\n' > broken.flac

# Artwork (LIB-11): a folder image, and the same picture embedded as the front cover.
ffmpeg -hide_banner -loglevel error -y -f lavfi -i color=c=red:s=64x64 -frames:v 1 cover.png
cp flac16.flac art.flac
metaflac --import-picture-from='3||||cover.png' art.flac
