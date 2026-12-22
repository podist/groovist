// SPDX-License-Identifier: MIT
//! ReplayGain (PLY-6): the gains a track's tags carry, and the one a mode picks.
//!
//! Read from the stored tags: `REPLAYGAIN_{TRACK,ALBUM}_{GAIN,PEAK}` from every format
//! (lofty gives MP3's `TXXX` and MP4's freeform atoms the same names), and Opus's
//! `R128_{TRACK,ALBUM}_GAIN` (RFC 7845), moved to ReplayGain's reference level.

use crate::db::{Db, DbError};

/// One gain from the tags: dB to apply, and the peak it was measured with (full scale 1.0)
/// to keep it from clipping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gain {
    pub db: f32,
    pub peak: Option<f32>,
}

/// A track's gains; either may be missing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gains {
    pub track: Option<Gain>,
    pub album: Option<Gain>,
}

/// The ReplayGain setting (PLY-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    Off,
    /// Album gain for album blocks, track gain for song shuffles and single tracks.
    #[default]
    Smart,
    Track,
    Album,
}

impl Mode {
    /// The setting's stored value.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Smart => "smart",
            Self::Track => "track",
            Self::Album => "album",
        }
    }

    /// The mode stored as `key`; smart (the default) for anything else.
    #[must_use]
    pub fn from_key(key: Option<&str>) -> Self {
        match key {
            Some("off") => Self::Off,
            Some("track") => Self::Track,
            Some("album") => Self::Album,
            _ => Self::Smart,
        }
    }
}

/// Whether a tag field carries a gain or peak.
#[must_use]
pub fn is_gain_field(field: &str) -> bool {
    field.starts_with("REPLAYGAIN_") || field.starts_with("R128_")
}

/// Opus's R128 gains are relative to −23 LUFS; ReplayGain's reference is about −18.
const R128_TO_REPLAYGAIN_DB: f32 = 5.0;

impl Gains {
    /// The gains in `tags` (field, value), upper-case field names as stored.
    #[must_use]
    pub fn from_tags<'a>(tags: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let (mut track_db, mut track_peak, mut album_db, mut album_peak) = (None, None, None, None);
        let (mut track_r128, mut album_r128) = (None, None);
        for (field, value) in tags {
            match field {
                "REPLAYGAIN_TRACK_GAIN" => track_db = track_db.or(decibels(value)),
                "REPLAYGAIN_TRACK_PEAK" => track_peak = track_peak.or(peak(value)),
                "REPLAYGAIN_ALBUM_GAIN" => album_db = album_db.or(decibels(value)),
                "REPLAYGAIN_ALBUM_PEAK" => album_peak = album_peak.or(peak(value)),
                "R128_TRACK_GAIN" => track_r128 = track_r128.or(r128(value)),
                "R128_ALBUM_GAIN" => album_r128 = album_r128.or(r128(value)),
                _ => {}
            }
        }
        let gain = |db: Option<f32>, peak, r128: Option<f32>| match db {
            Some(db) => Some(Gain { db, peak }),
            None => r128.map(|db| Gain { db, peak }),
        };
        Self {
            track: gain(track_db, track_peak, track_r128),
            album: gain(album_db, album_peak, album_r128),
        }
    }

    /// The gain `mode` applies; `in_album` says whether the track plays as part of its
    /// album. Each falls back on the other gain when its own is missing. Its peak is the
    /// track's (what this track reaches), else the album's (never lower).
    #[must_use]
    pub fn pick(self, mode: Mode, in_album: bool) -> Option<Gain> {
        let album_first = match mode {
            Mode::Off => return None,
            Mode::Smart => in_album,
            Mode::Track => false,
            Mode::Album => true,
        };
        let gain = if album_first {
            self.album.or(self.track)
        } else {
            self.track.or(self.album)
        }?;
        let peak = |g: Option<Gain>| g.and_then(|g| g.peak);
        Some(Gain {
            db: gain.db,
            peak: peak(self.track).or(peak(self.album)),
        })
    }
}

/// The linear factor for `gain` with `preamp_db` added, lowered if needed so the gain's
/// peak stays at or under full scale; without a peak it never raises the level, as the
/// track may already reach full scale. 1.0 without a gain (the preamp is for tagged
/// tracks).
#[must_use]
pub fn factor(gain: Option<Gain>, preamp_db: f32) -> f32 {
    let Some(gain) = gain else {
        return 1.0;
    };
    let factor = 10f32.powf((gain.db + preamp_db) / 20.0);
    match gain.peak {
        Some(peak) if peak > 0.0 => factor.min(1.0 / peak),
        _ => factor.min(1.0),
    }
}

/// "-6.54 dB", "+1.2 dB", "-6.54": the number.
fn decibels(value: &str) -> Option<f32> {
    let number = value.trim();
    let number = number
        .strip_suffix("dB")
        .or_else(|| number.strip_suffix("db"))
        .or_else(|| number.strip_suffix("DB"))
        .unwrap_or(number)
        .trim();
    number
        .strip_prefix('+')
        .unwrap_or(number)
        .parse::<f32>()
        .ok()
        .filter(|db| db.is_finite() && db.abs() <= 60.0)
}

fn peak(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|p| p.is_finite() && *p > 0.0)
}

/// An R128 gain: a Q7.8 integer (dB × 256), as ReplayGain dB.
fn r128(value: &str) -> Option<f32> {
    let q = value.trim().parse::<i16>().ok()?;
    Some(f32::from(q) / 256.0 + R128_TO_REPLAYGAIN_DB)
}

impl Db {
    /// Track `id`'s gains, from its stored tags; none if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_gains(&self, id: i64) -> Result<Gains, DbError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT field, value FROM library.tag
             WHERE track_id = ?1 AND (field LIKE 'REPLAYGAIN\\_%' ESCAPE '\\'
                                      OR field LIKE 'R128\\_%' ESCAPE '\\')
             ORDER BY field, ord",
        )?;
        let tags = stmt
            .query_map([id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Gains::from_tags(
            tags.iter().map(|(f, v)| (f.as_str(), v.as_str())),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Entry, Track};

    fn gains(tags: &[(&str, &str)]) -> Gains {
        Gains::from_tags(tags.iter().copied())
    }

    #[test]
    fn gains_read_as_taggers_write_them() {
        let g = gains(&[
            ("REPLAYGAIN_TRACK_GAIN", "-6.54 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.988403"),
            ("REPLAYGAIN_ALBUM_GAIN", "+1.5dB"),
            ("REPLAYGAIN_ALBUM_PEAK", "1.2"),
        ]);
        assert_eq!(
            g.track,
            Some(Gain {
                db: -6.54,
                peak: Some(0.988_403)
            })
        );
        assert_eq!(
            g.album,
            Some(Gain {
                db: 1.5,
                peak: Some(1.2)
            })
        );
        // No unit; only the first of a repeated field; nonsense ignored.
        let g = gains(&[
            ("REPLAYGAIN_TRACK_GAIN", "-3"),
            ("REPLAYGAIN_TRACK_GAIN", "-9 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "zero"),
            ("REPLAYGAIN_ALBUM_GAIN", "loud"),
            ("REPLAYGAIN_ALBUM_PEAK", "0"),
        ]);
        assert_eq!(
            g.track,
            Some(Gain {
                db: -3.0,
                peak: None
            })
        );
        assert_eq!(g.album, None);
        assert_eq!(
            gains(&[("REPLAYGAIN_TRACK_GAIN", "-900 dB")]),
            Gains::default()
        );
    }

    #[test]
    fn opus_r128_gains_move_to_replaygains_level() {
        // −1.5 dB against −23 LUFS (Q7.8) is +3.5 dB against ReplayGain's −18.
        let g = gains(&[("R128_TRACK_GAIN", "-384"), ("R128_ALBUM_GAIN", "x")]);
        assert_eq!(
            g.track,
            Some(Gain {
                db: 3.5,
                peak: None
            })
        );
        assert_eq!(g.album, None);
        // An R128 gain keeps a ReplayGain peak.
        let g = gains(&[("R128_TRACK_GAIN", "0"), ("REPLAYGAIN_TRACK_PEAK", "0.5")]);
        assert_eq!(
            g.track,
            Some(Gain {
                db: 5.0,
                peak: Some(0.5)
            })
        );
        // A ReplayGain tag wins over an R128 one.
        let g = gains(&[("R128_TRACK_GAIN", "0"), ("REPLAYGAIN_TRACK_GAIN", "-2 dB")]);
        assert_eq!(g.track.unwrap().db, -2.0);
    }

    #[test]
    fn modes_pick_and_fall_back() {
        let t = Gain {
            db: -1.0,
            peak: None,
        };
        let a = Gain {
            db: -2.0,
            peak: None,
        };
        let both = Gains {
            track: Some(t),
            album: Some(a),
        };
        assert_eq!(both.pick(Mode::Off, true), None);
        assert_eq!(both.pick(Mode::Smart, true), Some(a));
        assert_eq!(both.pick(Mode::Smart, false), Some(t));
        assert_eq!(both.pick(Mode::Track, true), Some(t));
        assert_eq!(both.pick(Mode::Album, false), Some(a));
        let track_only = Gains {
            track: Some(t),
            album: None,
        };
        assert_eq!(track_only.pick(Mode::Album, true), Some(t));
        let album_only = Gains {
            track: None,
            album: Some(a),
        };
        assert_eq!(album_only.pick(Mode::Track, false), Some(a));
        assert_eq!(Gains::default().pick(Mode::Smart, true), None);
        // The track's peak goes with the album's gain; the album's when it's the only one.
        let peaks = Gains {
            track: Some(Gain {
                db: -1.0,
                peak: Some(0.5),
            }),
            album: Some(Gain {
                db: -2.0,
                peak: Some(0.9),
            }),
        };
        assert_eq!(
            peaks.pick(Mode::Album, true),
            Some(Gain {
                db: -2.0,
                peak: Some(0.5)
            })
        );
        let album_peak = Gains {
            track: Some(Gain {
                db: -1.0,
                peak: None,
            }),
            album: Some(Gain {
                db: -2.0,
                peak: Some(0.9),
            }),
        };
        assert_eq!(
            album_peak.pick(Mode::Track, true),
            Some(Gain {
                db: -1.0,
                peak: Some(0.9)
            })
        );
    }

    #[test]
    fn modes_are_stored_by_name() {
        for m in [Mode::Off, Mode::Smart, Mode::Track, Mode::Album] {
            assert_eq!(Mode::from_key(Some(m.key())), m);
        }
        assert_eq!(Mode::from_key(None), Mode::Smart);
        assert_eq!(Mode::from_key(Some("loud")), Mode::Smart);
    }

    #[test]
    fn the_factor_adds_the_preamp_and_stops_at_the_peak() {
        assert_eq!(factor(None, 6.0), 1.0);
        let quiet = Gain {
            db: -6.0,
            peak: Some(0.5),
        };
        assert!((factor(Some(quiet), 0.0) - 0.501).abs() < 1e-3);
        // +6 dB more would be ×1.0; the peak allows up to ×2.
        assert!((factor(Some(quiet), 6.0) - 0.999).abs() < 1e-3);
        // +12: ×1.995, held at 1 / 0.5.
        assert!((factor(Some(quiet), 12.0) - 1.995).abs() < 1e-3);
        let hot = Gain {
            db: 3.0,
            peak: Some(0.9),
        };
        assert!((factor(Some(hot), 0.0) - 1.0 / 0.9).abs() < 1e-6);
        let no_peak = Gain {
            db: 6.0,
            peak: None,
        };
        // No peak: never above the track's own level.
        assert_eq!(factor(Some(no_peak), 0.0), 1.0);
        let quiet_no_peak = Gain {
            db: -6.0,
            peak: None,
        };
        assert!((factor(Some(quiet_no_peak), 3.0) - 0.708).abs() < 1e-3);
    }

    #[test]
    fn a_tracks_gains_come_from_its_stored_tags() {
        let mut db = Db::open_in_memory().unwrap();
        let track = Track {
            codec: "flac".into(),
            duration_ms: 1000,
            sample_rate: Some(44_100),
            bit_depth: Some(16),
            channels: Some(2),
            bitrate: None,
            tags: vec![
                ("TITLE".into(), "A".into()),
                ("REPLAYGAIN_TRACK_GAIN".into(), "-7.1 dB".into()),
                ("REPLAYGAIN_TRACK_PEAK".into(), "0.9".into()),
                ("R128XGAIN".into(), "1".into()),
            ],
            content_hash: vec![1],
            picture: None,
            cover: None,
        };
        let entry = Entry {
            rel_path: "a.flac".into(),
            size: 1,
            mtime_ms: 1,
        };
        db.store_track("f", &entry, &track).unwrap();
        let id: i64 = db
            .conn
            .query_row("SELECT id FROM library.track", [], |r| r.get(0))
            .unwrap();
        let g = db.track_gains(id).unwrap();
        assert_eq!(
            g.track,
            Some(Gain {
                db: -7.1,
                peak: Some(0.9)
            })
        );
        assert_eq!(g.album, None);
        assert_eq!(db.track_gains(id + 1).unwrap(), Gains::default());
    }

    /// Every format's tag carries the gains to the scanner under the same names.
    #[test]
    fn every_format_gives_its_gains_to_the_scan() {
        use lofty::config::WriteOptions;
        use lofty::prelude::*;
        use lofty::tag::ItemKey;

        let dir = std::env::temp_dir().join(format!("groovist-rg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        for name in [
            "flac16.flac",
            "mp3.mp3",
            "m4a-aac.m4a",
            "vorbis.ogg",
            "opus.opus",
        ] {
            let opus = name == "opus.opus";
            let path = dir.join(name);
            std::fs::copy(data.join(name), &path).unwrap();
            let mut file = lofty::read_from_path(&path).unwrap();
            let tag = file.primary_tag_mut().unwrap();
            if opus {
                tag.insert_text(ItemKey::R128TrackGain, "-384".into());
            } else {
                tag.insert_text(ItemKey::ReplayGainTrackGain, "-6.5 dB".into());
                tag.insert_text(ItemKey::ReplayGainTrackPeak, "0.75".into());
                tag.insert_text(ItemKey::ReplayGainAlbumGain, "-7 dB".into());
            }
            file.save_to_path(&path, WriteOptions::default()).unwrap();
            let track = crate::scan::read(std::fs::File::open(&path).unwrap()).unwrap();
            let g = Gains::from_tags(track.tags.iter().map(|(f, v)| (f.as_str(), v.as_str())));
            if opus {
                assert_eq!(
                    g.track,
                    Some(Gain {
                        db: 3.5,
                        peak: None
                    }),
                    "{name}"
                );
            } else {
                assert_eq!(
                    g.track,
                    Some(Gain {
                        db: -6.5,
                        peak: Some(0.75)
                    }),
                    "{name}"
                );
                assert_eq!(
                    g.album,
                    Some(Gain {
                        db: -7.0,
                        peak: None
                    }),
                    "{name}"
                );
            }
        }
    }

    /// mp3gain's APE tag beside an `ID3v2` one: its gains count; the `ID3v2` tag's win.
    #[test]
    fn an_mp3s_ape_tag_gives_its_gains() {
        use lofty::config::WriteOptions;
        use lofty::prelude::*;
        use lofty::tag::{ItemKey, Tag, TagType};

        let dir = std::env::temp_dir().join(format!("groovist-rg-ape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mp3.mp3");
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        std::fs::copy(data.join("mp3.mp3"), &path).unwrap();
        let mut file = lofty::read_from_path(&path).unwrap();
        file.primary_tag_mut()
            .unwrap()
            .insert_text(ItemKey::ReplayGainTrackPeak, "0.5".into());
        let mut ape = Tag::new(TagType::Ape);
        ape.insert_text(ItemKey::ReplayGainTrackGain, "-8 dB".into());
        ape.insert_text(ItemKey::ReplayGainTrackPeak, "0.9".into());
        file.insert_tag(ape);
        file.save_to_path(&path, WriteOptions::default()).unwrap();
        let track = crate::scan::read(std::fs::File::open(&path).unwrap()).unwrap();
        let g = Gains::from_tags(track.tags.iter().map(|(f, v)| (f.as_str(), v.as_str())));
        assert_eq!(
            g.track,
            Some(Gain {
                db: -8.0,
                peak: Some(0.5)
            })
        );
        assert_eq!(track.tags.iter().filter(|(f, _)| f == "TITLE").count(), 1);
    }
}
