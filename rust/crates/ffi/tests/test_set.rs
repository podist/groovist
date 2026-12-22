// SPDX-License-Identifier: MIT
//! The playback test set (M2's exit criterion): every file `scripts/test-set.sh` made,
//! decoded as groovist plays it, against ffmpeg's decode of the same file. Every file must
//! decode to the half second encoded (gapless: no priming, padding or pre-skip left).
//! Lossless files must match ffmpeg sample for sample; lossy ones within float rounding,
//! compared over the frames both give (ffmpeg leaves Vorbis's end padding in).
//! Opt-in (`--ignored`, with `TEST_SET` naming the files' directory): it needs ffmpeg.
#![cfg(test)]

use std::fs::File;
use std::path::Path;
use std::process::Command;

use tonearm::decode::{DecodeOptions, Decoder, SymphoniaDecoder};

/// Lossy decoders differ from ffmpeg's in float rounding: this far below the signal at most.
const LOSSY_SNR_DB: f64 = 80.0;

/// The file as groovist decodes it: samples, channels, rate.
fn decode(path: &Path) -> Result<(Vec<f32>, u16, u32), String> {
    let options = DecodeOptions {
        platform_codecs: false,
        mp4_gapless: true,
    };
    let mut d = SymphoniaDecoder::open_with(Box::new(File::open(path).unwrap()), options)
        .map_err(|e| e.to_string())?;
    let format = d.format();
    let (mut all, mut chunk) = (Vec::new(), Vec::new());
    while d.next_chunk(&mut chunk).map_err(|e| e.to_string())? {
        all.extend_from_slice(&chunk);
    }
    Ok((all, format.channels, format.sample_rate))
}

/// ffmpeg's decode, as interleaved f32 at the file's rate and channels.
fn reference(path: &Path) -> Vec<f32> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-c:a", "pcm_f32le", "-"])
        .output()
        .expect("ffmpeg runs");
    assert!(out.status.success(), "ffmpeg failed on {}", path.display());
    out.stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

fn snr_db(ours: &[f32], theirs: &[f32]) -> f64 {
    let (mut signal, mut noise) = (0f64, 0f64);
    for (a, b) in ours.iter().zip(theirs) {
        signal += f64::from(*b).powi(2);
        noise += (f64::from(*a) - f64::from(*b)).powi(2);
    }
    if noise == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (signal / noise).log10()
    }
}

#[test]
#[ignore = "needs ffmpeg and scripts/test-set.sh's files"]
fn every_file_in_the_test_set_matches_ffmpeg() {
    let Ok(dir) = std::env::var("TEST_SET") else {
        panic!("TEST_SET names the test set's directory: run scripts/test-set.sh");
    };
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no files in {dir}");
    let mut failures = Vec::new();
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let lossy = ["mp3-", "aac-", "opus-", "vorbis-"]
            .iter()
            .any(|p| name.starts_with(p));
        // 32-bit FLAC is unsupported for now (PLY-2): symphonia can't decode it, and it
        // must fail as damaged, not hang or panic.
        let unsupported = name.starts_with("flac-32-");
        let (ours, channels, rate) = match decode(path) {
            Err(e) if unsupported && e.starts_with("damaged") => {
                println!("ok   {name}: unsupported, {e}");
                continue;
            }
            Ok(_) if unsupported => {
                println!("FAIL {name}: decodes now; PLY-2 can support it");
                failures.push(name);
                continue;
            }
            Ok(d) => d,
            Err(e) => {
                println!("FAIL {name}: {e}");
                failures.push(name);
                continue;
            }
        };
        let theirs = reference(path);
        let frames = ours.len() / usize::from(channels);
        let both = ours.len().min(theirs.len());
        let exact = ours[..both] == theirs[..both];
        let snr = snr_db(&ours[..both], &theirs[..both]);
        let whole = frames == usize::try_from(rate / 2).unwrap();
        let ok = whole && both > 0 && (exact || (lossy && snr >= LOSSY_SNR_DB));
        println!(
            "{} {name}: {channels} ch, {rate} Hz, {frames} frames{}, {}",
            if ok { "ok  " } else { "FAIL" },
            if ours.len() == theirs.len() {
                String::new()
            } else {
                format!(" (ffmpeg {})", theirs.len() / usize::from(channels))
            },
            if exact {
                "bit-exact".to_owned()
            } else {
                format!("{snr:.1} dB SNR")
            },
        );
        if !ok {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "differ from ffmpeg: {failures:?}");
}
