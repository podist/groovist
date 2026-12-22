#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Makes two small albums for the device checklist (docs/Device checklist.md), in
# build/test-albums, for the user to copy to the phone:
#
# "groovist test: gapless and formats", one continuous chord split into five tracks:
#   1. 44.1 kHz 16-bit FLAC
#   2. 96 kHz 24-bit FLAC   (a sample-rate change: listen for the gap at 1→2 and 2→3)
#   3. 44.1 kHz 16-bit FLAC
#   4. AAC (.m4a)            (gapless: its priming and padding must be trimmed)
#   5. Opus                  (gapless: its pre-skip must be trimmed)
#   A click or gap between 3, 4 and 5 is a bug; a short gap at 1→2 and 2→3 is the
#   stream reopening at the new rate (PLY-4).
#
# "groovist test: ReplayGain", the same music at two levels, 20 dB apart, each with its
# track gain tagged (no album gain, so every mode uses it): with ReplayGain on they play
# at the same level; with it off the second is much quieter (PLY-6).
#
# "groovist test: ReplayGain 1 to 3": the ReplayGain test plan's albums (see below and
# docs/Device checklist.md).
#
# Needs ffmpeg (with libopus and libmp3lame) and metaflac.
set -euo pipefail

out="$(cd "$(dirname "$0")/.." && pwd)/build/test-albums"
rm -rf "$out"
gapless="$out/gapless and formats"
gain="$out/replaygain"
mkdir -p "$gapless" "$gain"

ff() { ffmpeg -hide_banner -loglevel error -y "$@"; }

# An A-major chord with a slow swell, as a function of time t offset by $1 seconds, so
# consecutive tracks continue the same waveform. Amplitude $2.
chord() {
	local t="(t+$1)" a="$2"
	echo "$a*(0.5+0.5*sin(2*PI*0.25*$t))*(sin(2*PI*220*$t)+0.7*sin(2*PI*277.18*$t)+0.6*sin(2*PI*329.63*$t))/2.3"
}
len=12

# track number, title, rate, offset, then encoder args (output file last)
make() {
	local n="$1" title="$2" rate="$3" offset="$4" album="$5"
	shift 5
	ff -f lavfi -i "aevalsrc=$(chord "$offset" 0.5)|$(chord "$offset" 0.5):s=$rate:d=$len" \
		-metadata title="$title" -metadata album="$album" -metadata artist="groovist" \
		-metadata album_artist="groovist" -metadata track="$n/5" -metadata date="2026" "$@"
}

album="groovist test: gapless and formats"
make 1 "44.1 kHz FLAC" 44100 0 "$album" -c:a flac -sample_fmt s16 "$gapless/01 44.1 kHz FLAC.flac"
make 2 "96 kHz FLAC (rate change)" 96000 $len "$album" -c:a flac -sample_fmt s32 -bits_per_raw_sample 24 \
	"$gapless/02 96 kHz FLAC.flac"
make 3 "44.1 kHz FLAC (rate change back)" 44100 $((2 * len)) "$album" -c:a flac -sample_fmt s16 \
	"$gapless/03 44.1 kHz FLAC.flac"
make 4 "AAC" 44100 $((3 * len)) "$album" -c:a aac -b:a 256k "$gapless/04 AAC.m4a"
make 5 "Opus" 48000 $((4 * len)) "$album" -c:a libopus -b:a 160k "$gapless/05 Opus.opus"

# ReplayGain: the same chord at 0.7 and 0.07 (20 dB apart), track gain from EBU R128
# loudness (ReplayGain 2.0: gain = -18 LUFS - loudness), peak from the samples.
for spec in "1 loud 0.7" "2 quiet 0.07"; do
	read -r n name level <<<"$spec"
	f="$gain/0$n $name.flac"
	ff -f lavfi -i "aevalsrc=$(chord 0 "$level")|$(chord 0 "$level"):s=44100:d=$len" \
		-metadata title="ReplayGain $name" -metadata album="groovist test: ReplayGain" \
		-metadata artist="groovist" -metadata album_artist="groovist" -metadata track="$n/2" \
		-metadata date="2026" -c:a flac -sample_fmt s16 "$f"
	stats="$(ffmpeg -hide_banner -nostats -i "$f" -af ebur128=peak=sample -f null - 2>&1)"
	lufs="$(echo "$stats" | awk '/Integrated loudness:/{f=1} f&&/I:/{print $2; exit}')"
	peak_db="$(echo "$stats" | awk '/Sample peak:/{f=1} f&&/Peak:/{print $2; exit}')"
	track_gain="$(awk -v l="$lufs" 'BEGIN{printf "%.2f", -18 - l}')"
	peak="$(awk -v p="$peak_db" 'BEGIN{printf "%.6f", 10^(p/20)}')"
	metaflac --set-tag="REPLAYGAIN_TRACK_GAIN=$track_gain dB" --set-tag="REPLAYGAIN_TRACK_PEAK=$peak" "$f"
	echo "$name: $lufs LUFS, gain $track_gain dB, peak $peak"
done

# The ReplayGain test plan (docs/Device checklist.md): each test track should play exactly
# as loud as the untagged reference before it. Steps are 6 dB, so a mistake is obvious.
# Track amplitude $1, title $2, album $3, track $4, output $5, then extra ffmpeg args.
rg() {
	local level="$1" title="$2" album="$3" n="$4" f="$5"
	shift 5
	ff -f lavfi -i "aevalsrc=$(chord 0 "$level")|$(chord 0 "$level"):s=44100:d=8" \
		-metadata title="$title" -metadata album="$album" -metadata artist="groovist" \
		-metadata album_artist="groovist" -metadata track="$n" -metadata date="2026" "$@" "$f"
}
flac() { rg "$@" -c:a flac -sample_fmt s16; }

d="$out/replaygain 1 modes"
mkdir -p "$d"
a="groovist test: ReplayGain 1 modes"
flac 0.25 "A reference (-6 dB)" "$a" 1 "$d/1.flac"
flac 0.5 "test: track mode = A, album mode = B" "$a" 2 "$d/2.flac"
metaflac --set-tag="REPLAYGAIN_TRACK_GAIN=-6.02 dB" --set-tag="REPLAYGAIN_TRACK_PEAK=0.5" \
	--set-tag="REPLAYGAIN_ALBUM_GAIN=-12.04 dB" --set-tag="REPLAYGAIN_ALBUM_PEAK=0.5" "$d/2.flac"
flac 0.125 "B reference (-12 dB)" "$a" 3 "$d/3.flac"

d="$out/replaygain 2 fallbacks and formats"
mkdir -p "$d"
a="groovist test: ReplayGain 2 fallbacks and formats"
flac 0.25 "reference" "$a" 1 "$d/1.flac"
flac 0.5 "only album gain: = reference" "$a" 2 "$d/2.flac"
metaflac --set-tag="REPLAYGAIN_ALBUM_GAIN=-6.02 dB" --set-tag="REPLAYGAIN_ALBUM_PEAK=0.5" "$d/2.flac"
flac 0.5 "only track gain: = reference" "$a" 3 "$d/3.flac"
metaflac --set-tag="REPLAYGAIN_TRACK_GAIN=-6.02 dB" --set-tag="REPLAYGAIN_TRACK_PEAK=0.5" "$d/3.flac"
# Opus's R128 gain is Q7.8 dB against -23 LUFS: ReplayGain's -6.02 is (-6.02 - 5) * 256.
rg 0.5 "Opus R128 gain: = reference" "$a" 4 "$d/4.opus" -c:a libopus -b:a 160k \
	-metadata R128_TRACK_GAIN=-2821
rg 0.5 "MP3 ID3 gain: = reference" "$a" 5 "$d/5.mp3" -c:a libmp3lame -b:a 256k -id3v2_version 4 \
	-metadata REPLAYGAIN_TRACK_GAIN="-6.02 dB" -metadata REPLAYGAIN_TRACK_PEAK=0.5

d="$out/replaygain 3 peaks and preamp"
mkdir -p "$d"
a="groovist test: ReplayGain 3 peaks and preamp"
flac 0.25 "reference (untagged: the preamp never moves it)" "$a" 1 "$d/1.flac"
flac 0.125 "+12 dB, peak 0.5: raised only 6 dB" "$a" 2 "$d/2.flac"
metaflac --set-tag="REPLAYGAIN_TRACK_GAIN=+12.00 dB" --set-tag="REPLAYGAIN_TRACK_PEAK=0.5" "$d/2.flac"
flac 0.25 "+6 dB, no peak: not raised" "$a" 3 "$d/3.flac"
metaflac --set-tag="REPLAYGAIN_TRACK_GAIN=+6.00 dB" "$d/3.flac"
flac 0.5 "-6 dB, peak 0.5: follows the preamp" "$a" 4 "$d/4.flac"
metaflac --set-tag="REPLAYGAIN_TRACK_GAIN=-6.02 dB" --set-tag="REPLAYGAIN_TRACK_PEAK=0.5" "$d/4.flac"

echo "made $out"
find "$out" -type f | sort
