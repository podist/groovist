// SPDX-License-Identifier: MIT
//! A track's waveform for now playing (PLY-13): how loud each stretch of it is, for finding
//! a passage by eye. Loudness (RMS), not peaks: a loud master's peaks sit at full scale
//! nearly everywhere, which draws a flat wall. Scaled to the track's loudest stretch.

/// Loudness collected as decoded chunks arrive, in 10 ms windows.
#[derive(Debug)]
pub struct Levels {
    /// Frames in a window.
    window: usize,
    /// Frames counted into the window being filled.
    filled: usize,
    /// The window's sum of squared samples, and how many.
    squares: f64,
    samples: usize,
    /// Each full window's mean square; `f32` to keep a long track's small (kept for zooming).
    windows: Vec<f32>,
}

impl Levels {
    /// For a stream at `rate` Hz.
    #[must_use]
    pub fn new(rate: u32) -> Self {
        Self {
            window: usize::try_from(rate / 100).unwrap_or(1).max(1),
            filled: 0,
            squares: 0.0,
            samples: 0,
            windows: Vec::new(),
        }
    }

    /// Takes a chunk of interleaved samples, `channels` to a frame.
    pub fn push(&mut self, samples: &[f32], channels: usize) {
        for frame in samples.chunks(channels.max(1)) {
            for &s in frame {
                self.squares += f64::from(s) * f64::from(s);
                self.samples += 1;
            }
            self.filled += 1;
            if self.filled == self.window {
                self.close();
            }
        }
    }

    fn close(&mut self) {
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "a window's sample count; a mean square from 0 to about 1"
        )]
        self.windows
            .push((self.squares / self.samples.max(1) as f64) as f32);
        self.filled = 0;
        self.squares = 0.0;
        self.samples = 0;
    }

    /// Counts the last, partial window in: call it once the stream has ended.
    pub fn finish(&mut self) {
        if self.filled > 0 {
            self.close();
        }
        self.windows.shrink_to_fit();
    }

    /// The loudness of each of `n` equal stretches, from 0 (silence) to 1 (the loudest);
    /// empty if nothing was decoded. Windows still filling aren't counted: see [`Self::finish`].
    #[must_use]
    pub fn bins(&self, n: usize) -> Vec<f32> {
        let len = self.windows.len();
        if len == 0 {
            return Vec::new();
        }
        // In u64: `i × len` passes 32 bits on a long track at the finest zoom (armeabi-v7a).
        let at = |i: usize| usize::try_from(i as u64 * len as u64 / n as u64).unwrap_or(len);
        let rms: Vec<f64> = (0..n)
            .map(|i| {
                let start = at(i).min(len - 1);
                // At least one window each, when there are fewer windows than bins.
                let end = at(i + 1).clamp(start + 1, len);
                let part = &self.windows[start..end];
                #[expect(clippy::cast_precision_loss, reason = "a bin's window count")]
                (part.iter().map(|&w| f64::from(w)).sum::<f64>() / part.len() as f64).sqrt()
            })
            .collect();
        let loudest = rms.iter().copied().fold(0.0, f64::max);
        #[expect(clippy::cast_possible_truncation, reason = "from 0 to 1")]
        rms.iter()
            .map(|&r| {
                if loudest > 0.0 {
                    (r / loudest) as f32
                } else {
                    0.0
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    #[test]
    fn each_bin_is_its_loudness_against_the_loudest() {
        // 100 Hz: one frame a window; stereo frames: both channels count.
        let mut l = Levels::new(100);
        l.push(&[0.3, -0.4, 0.0, 0.0], 2);
        l.push(&[0.6, 0.8, 0.0, 0.0], 2);
        l.finish();
        // RMS 0.354, 0, 0.707, 0: against the loudest.
        assert!(close(&l.bins(4), &[0.5, 0.0, 1.0, 0.0]));
    }

    #[test]
    fn a_short_stream_spreads_over_the_bins() {
        let mut l = Levels::new(100);
        l.push(&[0.25, 0.5], 1);
        l.finish();
        assert!(close(&l.bins(4), &[0.5, 0.5, 1.0, 1.0]));
    }

    #[test]
    fn a_bin_averages_its_windows_and_a_partial_one_counts() {
        // 200 Hz: two frames a window; four windows, the last a half.
        let mut l = Levels::new(200);
        l.push(&[0.5, 0.5, 0.5, 0.5, 1.0, 1.0, 1.0], 1);
        l.finish();
        // Bin 1: windows 0 and 1 (RMS 0.5); bin 2: window 2 and the half (RMS 1).
        assert!(close(&l.bins(2), &[0.5, 1.0]));
    }

    #[test]
    fn one_decode_gives_every_zoom() {
        // 100 Hz: one frame a window; loud, quiet, loud, quiet.
        let mut l = Levels::new(100);
        l.push(&[1.0, 0.5, 1.0, 0.5], 1);
        l.finish();
        assert!(close(&l.bins(4), &[1.0, 0.5, 1.0, 0.5]));
        // Pairs: RMS of 1 and 0.5, both alike.
        assert!(close(&l.bins(2), &[1.0, 1.0]));
    }

    #[test]
    fn silence_and_nothing() {
        assert_eq!(Levels::new(44_100).bins(10), [] as [f32; 0]);
        // A rate under 100 Hz still makes windows; silence stays at 0.
        let mut l = Levels::new(50);
        l.push(&[0.0, 0.0], 1);
        l.finish();
        assert!(close(&l.bins(2), &[0.0, 0.0]));
    }
}
