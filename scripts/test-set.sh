#!/bin/sh
# SPDX-License-Identifier: MIT
# The playback test set (PLY-1, PLY-2; M2's exit criterion): FLAC and WAV at 16, 24 and 32
# bits and every standard rate from 44.1 to 384 kHz, float WAV, and one file of each other
# format; then decodes each as groovist plays it and compares it with ffmpeg's decode.
# Lossless files must match it exactly; lossy ones in length, and within float rounding.
# Needs ffmpeg (with libmp3lame and libopus). Writes to build/test-set; not run by the gates.
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/build/test-set"
rm -rf "$out"
mkdir -p "$out"
cd "$out"

# Half a second of seeded white noise at 0.7 of full scale, so every bit of every sample
# carries something; the right channel is the left at half level, so a swap shows.
noise() { echo "anoisesrc=r=$1:a=0.7:seed=7:c=white,pan=stereo|c0=c0|c1=0.5*c0"; }
ff() {
  rate="$1"
  shift
  ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$(noise "$rate")" -t 0.5 "$@"
}

for rate in 44100 48000 88200 96000 176400 192000 352800 384000; do
  ff "$rate" -c:a flac -sample_fmt s16 "flac-16-$rate.flac"
  ff "$rate" -c:a flac -sample_fmt s32 -bits_per_raw_sample 24 "flac-24-$rate.flac"
  ff "$rate" -c:a flac -sample_fmt s32 -strict experimental "flac-32-$rate.flac"
  ff "$rate" -c:a pcm_s16le "wav-16-$rate.wav"
  ff "$rate" -c:a pcm_s24le "wav-24-$rate.wav"
  ff "$rate" -c:a pcm_s32le "wav-32-$rate.wav"
done
ff 96000 -c:a pcm_f32le "wav-float-96000.wav"
ff 44100 -c:a pcm_s16be "aiff-16-44100.aiff"
ff 96000 -c:a pcm_s24be "aiff-24-96000.aiff"
ff 44100 -c:a alac -sample_fmt s16p "alac-16-44100.m4a"
ff 96000 -c:a alac -sample_fmt s32p -bits_per_raw_sample 24 "alac-24-96000.m4a"
ff 44100 -c:a libmp3lame -b:a 256k "mp3-44100.mp3"
ff 44100 -c:a aac -b:a 256k "aac-44100.m4a"
ff 48000 -c:a libopus -b:a 192k "opus-48000.opus"
ff 44100 -c:a vorbis -strict -2 -ac 2 -b:a 192k "vorbis-44100.ogg"

cd "$root/rust"
TEST_SET="$out" cargo test -q -p groovist-ffi --test test_set -- --ignored --nocapture
