// SPDX-License-Identifier: MIT
//! The details view (DET-1, DET-3) and the signal path (DET-4, DET-5).

use groovist_core::details::{TrackFile, TrackFormat};

use crate::player::StreamInfo;
use crate::{App, AppError};

/// A track's or an album's audio format.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AudioFormat {
    /// `flac`, `pcm`, `alac`, `mp3`, `aac`, `vorbis`, `opus`, …
    pub codec: Option<String>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
}

impl From<TrackFormat> for AudioFormat {
    fn from(f: TrackFormat) -> Self {
        Self {
            codec: f.codec,
            bit_depth: f.bit_depth,
            sample_rate: f.sample_rate,
        }
    }
}

/// A track's file facts (DET-1).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrackDetails {
    pub id: i64,
    pub title: String,
    pub album_id: Option<i64>,
    /// The picked folder's key, and the path inside it.
    pub folder: String,
    pub path: String,
    /// `flac`, `wav`, `aiff`, `mp4`, `mp3`, `adts`, `ogg`.
    pub container: Option<String>,
    pub format: AudioFormat,
    pub lossless: Option<bool>,
    pub channels: Option<u32>,
    pub bitrate: Option<u32>,
    pub duration_ms: u64,
    pub size: u64,
}

impl From<TrackFile> for TrackDetails {
    fn from(t: TrackFile) -> Self {
        Self {
            id: t.id,
            title: t.title,
            album_id: t.album_id,
            folder: t.folder,
            path: t.rel_path,
            container: t.container,
            format: t.format.into(),
            lossless: t.lossless,
            channels: t.channels,
            bitrate: t.bitrate,
            duration_ms: t.duration_ms,
            size: t.size,
        }
    }
}

/// One of an album's tracks with its format.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FormatTrack {
    pub id: i64,
    pub title: String,
    pub format: AudioFormat,
    /// Not the album's common format.
    pub differs: bool,
}

/// An album's format summary (DET-3).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumFormats {
    /// The format most tracks share, and how many do.
    pub common: AudioFormat,
    pub common_count: u32,
    /// Every track in album order.
    pub tracks: Vec<FormatTrack>,
}

/// What kind of output Android routed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DeviceKind {
    Speaker,
    /// Wired headphones or headset (the phone's jack or its USB-C adapter).
    Wired,
    Bluetooth,
    /// A USB audio interface or DAC.
    Usb,
    Other,
}

/// What Android says about the output device (Kotlin asks it).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutputDevice {
    pub kind: DeviceKind,
    /// Its product name ("Studio 24c"), if Android gives one.
    pub name: Option<String>,
    /// The rates it accepts; empty if Android doesn't say (or any).
    pub rates: Vec<u32>,
    /// The rate Android mixes at for it, if Android reports one (the phone's primary
    /// output, i.e. speaker and wired).
    pub mixer_rate: Option<u32>,
}

/// Whether Android resamples the stream after the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidRate {
    /// It reaches the device at the stream's rate.
    Kept,
    /// Resampled; to this rate where Android says.
    Resampled { rate: Option<u32> },
    /// Android doesn't say.
    Unknown,
}

/// The playing track's signal path (DET-4): every stage, as far as Android reports it
/// (DET-5).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignalPath {
    /// The file's format (the library's).
    pub file: AudioFormat,
    /// Decoded: float samples at this rate.
    pub decoded_rate: u32,
    pub decoded_channels: u32,
    /// The app resampled to this rate, because the device refused the file's.
    pub app_resampled_to: Option<u32>,
    /// The stream handed to Android.
    pub output_rate: u32,
    /// Mixed with other apps' audio by Android (shared stream); `None` if unknown.
    pub mixed: Option<bool>,
    pub android_rate: AndroidRate,
    /// `None` if Android doesn't say which device.
    pub device: Option<OutputDevice>,
}

/// What Android does to the rate, from what it reports.
fn android_rate(stream: &StreamInfo, device: Option<&OutputDevice>) -> AndroidRate {
    let rate = stream.output_rate;
    if stream.mixed == Some(false) {
        // Exclusive: straight to the device at the stream's rate.
        return AndroidRate::Kept;
    }
    let Some(device) = device else {
        return AndroidRate::Unknown;
    };
    if let Some(mixer) = device.mixer_rate {
        return if mixer == rate {
            AndroidRate::Kept
        } else {
            AndroidRate::Resampled { rate: Some(mixer) }
        };
    }
    match device.rates.as_slice() {
        // It runs at its only rate.
        [only] if *only == rate => AndroidRate::Kept,
        [only] => AndroidRate::Resampled { rate: Some(*only) },
        rates if !rates.is_empty() && !rates.contains(&rate) => {
            AndroidRate::Resampled { rate: None }
        }
        // It could take the stream's rate, but Android doesn't say whether it does.
        _ => AndroidRate::Unknown,
    }
}

#[uniffi::export]
impl App {
    /// Track `id`'s file facts (DET-1); null if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_details(&self, id: i64) -> Result<Option<TrackDetails>, AppError> {
        Ok(self.db().track_file(id)?.map(Into::into))
    }

    /// Album `id`'s formats (DET-3); null if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_formats(&self, id: i64) -> Result<Option<AlbumFormats>, AppError> {
        Ok(self.db().album_formats(id)?.map(|a| AlbumFormats {
            common_count: a.common_count,
            tracks: a
                .tracks
                .iter()
                .map(|(id, title, f)| FormatTrack {
                    id: *id,
                    title: title.clone(),
                    differs: *f != a.common,
                    format: f.clone().into(),
                })
                .collect(),
            common: a.common.into(),
        }))
    }

    /// The signal path of track `track` playing as `stream` reports, on `device` (what
    /// Android says about the device `stream` names). Null if the track is gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn signal_path(
        &self,
        track: i64,
        stream: StreamInfo,
        device: Option<OutputDevice>,
    ) -> Result<Option<SignalPath>, AppError> {
        let Some(file) = self.db().track_file(track)? else {
            return Ok(None);
        };
        Ok(Some(SignalPath {
            file: file.format.into(),
            decoded_rate: stream.decoded_rate,
            decoded_channels: stream.decoded_channels,
            app_resampled_to: (stream.output_rate != stream.decoded_rate)
                .then_some(stream.output_rate),
            output_rate: stream.output_rate,
            mixed: stream.mixed,
            android_rate: android_rate(&stream, device.as_ref()),
            device,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(rate: u32, mixed: Option<bool>) -> StreamInfo {
        StreamInfo {
            decoded_rate: 96_000,
            decoded_channels: 2,
            output_rate: rate,
            output_channels: 2,
            device_id: Some(3),
            mixed,
        }
    }

    fn device(rates: &[u32], mixer: Option<u32>) -> OutputDevice {
        OutputDevice {
            kind: DeviceKind::Usb,
            name: Some("Studio 24c".into()),
            rates: rates.to_vec(),
            mixer_rate: mixer,
        }
    }

    #[test]
    fn android_resampling_is_what_android_reports() {
        let shared = stream(96_000, Some(true));
        // Exclusive: no mixer.
        assert_eq!(
            android_rate(&stream(96_000, Some(false)), None),
            AndroidRate::Kept
        );
        assert_eq!(android_rate(&shared, None), AndroidRate::Unknown);
        // The primary output's mixer rate.
        assert_eq!(
            android_rate(&shared, Some(&device(&[], Some(48_000)))),
            AndroidRate::Resampled { rate: Some(48_000) }
        );
        assert_eq!(
            android_rate(&shared, Some(&device(&[], Some(96_000)))),
            AndroidRate::Kept
        );
        // A device with one rate, or rates without the stream's.
        assert_eq!(
            android_rate(&shared, Some(&device(&[48_000], None))),
            AndroidRate::Resampled { rate: Some(48_000) }
        );
        assert_eq!(
            android_rate(&shared, Some(&device(&[44_100, 48_000], None))),
            AndroidRate::Resampled { rate: None }
        );
        // It could: Android doesn't say.
        assert_eq!(
            android_rate(&shared, Some(&device(&[48_000, 96_000], None))),
            AndroidRate::Unknown
        );
        assert_eq!(
            android_rate(&shared, Some(&device(&[96_000], None))),
            AndroidRate::Kept
        );
        assert_eq!(
            android_rate(&stream(96_000, None), Some(&device(&[], None))),
            AndroidRate::Unknown
        );
    }
}
