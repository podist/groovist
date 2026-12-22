// SPDX-License-Identifier: MIT
//! ReplayGain in playback (PLY-6): the setting, and a decoder that applies it.
//!
//! The gain is applied as each chunk is decoded, on tonearm's decode thread, so a change
//! of setting reaches tracks already open: it's heard once the audio already decoded
//! (at most tonearm's buffer, 4 s) has played.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering};

use groovist_core::replaygain::{Gains, Mode, factor};
use tonearm::decode::{DecodeError, Decoder, Format};

/// The ReplayGain mode (PLY-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReplayGainMode {
    Off,
    /// Album gain for albums, track gain for song shuffles and single tracks.
    Smart,
    Track,
    Album,
}

/// The ReplayGain settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReplayGain {
    pub mode: ReplayGainMode,
    /// Added to tagged tracks' gain, in whole dB.
    pub preamp_db: i32,
}

/// The preamp's range, dB.
pub const PREAMP_DB: std::ops::RangeInclusive<i32> = -12..=12;

/// Settings keys.
pub const MODE_KEY: &str = "replaygain";
pub const PREAMP_KEY: &str = "replaygain_preamp";

impl From<Mode> for ReplayGainMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Off => Self::Off,
            Mode::Smart => Self::Smart,
            Mode::Track => Self::Track,
            Mode::Album => Self::Album,
        }
    }
}

impl From<ReplayGainMode> for Mode {
    fn from(mode: ReplayGainMode) -> Self {
        match mode {
            ReplayGainMode::Off => Self::Off,
            ReplayGainMode::Smart => Self::Smart,
            ReplayGainMode::Track => Self::Track,
            ReplayGainMode::Album => Self::Album,
        }
    }
}

impl ReplayGain {
    /// From the stored values; the defaults (smart, 0 dB) for missing or unknown ones.
    #[must_use]
    pub fn from_settings(mode: Option<&str>, preamp: Option<&str>) -> Self {
        Self {
            mode: Mode::from_key(mode).into(),
            preamp_db: preamp
                .and_then(|p| p.parse().ok())
                .unwrap_or(0)
                .clamp(*PREAMP_DB.start(), *PREAMP_DB.end()),
        }
    }
}

/// The settings as playback reads them, shared with every open decoder.
#[derive(Debug)]
pub struct Level {
    mode: AtomicU8,
    preamp_db: AtomicI32,
}

const MODES: [Mode; 4] = [Mode::Off, Mode::Smart, Mode::Track, Mode::Album];

impl Level {
    #[must_use]
    pub fn new(settings: ReplayGain) -> Self {
        let level = Self {
            mode: AtomicU8::new(0),
            preamp_db: AtomicI32::new(0),
        };
        level.set(settings);
        level
    }

    pub fn set(&self, settings: ReplayGain) {
        let mode = Mode::from(settings.mode);
        let index = MODES.iter().position(|m| *m == mode).unwrap_or(1);
        self.mode
            .store(u8::try_from(index).unwrap_or(1), Ordering::Relaxed);
        self.preamp_db.store(
            settings
                .preamp_db
                .clamp(*PREAMP_DB.start(), *PREAMP_DB.end()),
            Ordering::Relaxed,
        );
    }

    fn mode(&self) -> Mode {
        MODES
            .get(usize::from(self.mode.load(Ordering::Relaxed)))
            .copied()
            .unwrap_or_default()
    }

    #[expect(clippy::cast_precision_loss, reason = "within ±12")]
    fn preamp_db(&self) -> f32 {
        self.preamp_db.load(Ordering::Relaxed) as f32
    }
}

/// A decoder whose output carries its track's ReplayGain.
pub struct Gained {
    inner: Box<dyn Decoder>,
    gains: Gains,
    /// Played as part of its album (smart mode's album gain).
    in_album: bool,
    level: Arc<Level>,
}

impl Gained {
    #[must_use]
    pub fn new(inner: Box<dyn Decoder>, gains: Gains, in_album: bool, level: Arc<Level>) -> Self {
        Self {
            inner,
            gains,
            in_album,
            level,
        }
    }
}

impl Decoder for Gained {
    fn format(&self) -> Format {
        self.inner.format()
    }

    fn duration_ms(&self) -> Option<u64> {
        self.inner.duration_ms()
    }

    fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<bool, DecodeError> {
        let more = self.inner.next_chunk(out)?;
        let gain = self.gains.pick(self.level.mode(), self.in_album);
        let f = factor(gain, self.level.preamp_db());
        #[expect(clippy::float_cmp, reason = "exactly 1.0 when there's no gain")]
        if f != 1.0 {
            for s in out.iter_mut() {
                *s *= f;
            }
        }
        Ok(more)
    }

    fn seek(&mut self, ms: u64) -> Result<u64, DecodeError> {
        self.inner.seek(ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use groovist_core::replaygain::Gain;

    /// Two chunks of 0.5, then the end.
    struct Half(u8);

    impl Decoder for Half {
        fn format(&self) -> Format {
            Format {
                sample_rate: 44_100,
                channels: 2,
            }
        }
        fn duration_ms(&self) -> Option<u64> {
            Some(7)
        }
        fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<bool, DecodeError> {
            out.clear();
            if self.0 == 0 {
                return Ok(false);
            }
            self.0 -= 1;
            out.extend([0.5; 4]);
            Ok(true)
        }
        fn seek(&mut self, ms: u64) -> Result<u64, DecodeError> {
            Ok(ms + 1)
        }
    }

    #[test]
    fn settings_read_back_with_defaults() {
        assert_eq!(
            ReplayGain::from_settings(None, None),
            ReplayGain {
                mode: ReplayGainMode::Smart,
                preamp_db: 0
            }
        );
        assert_eq!(
            ReplayGain::from_settings(Some("track"), Some("-3")),
            ReplayGain {
                mode: ReplayGainMode::Track,
                preamp_db: -3
            }
        );
        assert_eq!(
            ReplayGain::from_settings(Some("?"), Some("99")).preamp_db,
            12
        );
        assert_eq!(ReplayGain::from_settings(None, Some("x")).preamp_db, 0);
    }

    #[test]
    fn the_gain_follows_the_setting_while_playing() {
        let gains = Gains {
            track: Some(Gain {
                db: -6.020_6,
                peak: None,
            }),
            album: None,
        };
        let level = Arc::new(Level::new(ReplayGain {
            mode: ReplayGainMode::Smart,
            preamp_db: 0,
        }));
        let mut d = Gained::new(Box::new(Half(2)), gains, true, Arc::clone(&level));
        assert_eq!(d.format().channels, 2);
        assert_eq!(d.duration_ms(), Some(7));
        assert_eq!(d.seek(3).unwrap(), 4);
        let mut out = Vec::new();
        assert!(d.next_chunk(&mut out).unwrap());
        // Smart with only a track gain: −6 dB halves it.
        assert!((out[0] - 0.25).abs() < 1e-4, "{out:?}");
        level.set(ReplayGain {
            mode: ReplayGainMode::Off,
            preamp_db: 6,
        });
        assert!(d.next_chunk(&mut out).unwrap());
        assert_eq!(out, [0.5; 4]);
        assert!(!d.next_chunk(&mut out).unwrap());
    }

    #[test]
    fn every_mode_round_trips_through_the_level() {
        for mode in [
            ReplayGainMode::Off,
            ReplayGainMode::Smart,
            ReplayGainMode::Track,
            ReplayGainMode::Album,
        ] {
            let level = Level::new(ReplayGain {
                mode,
                preamp_db: -20,
            });
            assert_eq!(ReplayGainMode::from(level.mode()), mode);
            assert_eq!(level.preamp_db(), -12.0);
        }
    }
}
