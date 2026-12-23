// SPDX-License-Identifier: MIT
//! A cover's own accent (BRW-13): its most prominent vivid colour, made to read on black.
//! Album and artist pages can use it instead of the user's accent.

use std::path::Path;

use image::ImageReader;

/// Hue sectors the colours are grouped into (30° each).
const SECTORS: usize = 12;

/// Below this saturation a pixel is grey, white or black: not a candidate.
const MIN_SATURATION: f32 = 0.35;

/// Below this brightness a pixel is too dark to judge its hue.
const MIN_VALUE: f32 = 0.2;

/// The share of the picture a sector must cover to count.
const MIN_SHARE: f32 = 0.05;

/// The relative luminance an accent needs for 4.5:1 contrast on black (WCAG).
const MIN_LUMINANCE: f32 = 0.175;

/// The cover's accent from its pixels: the average of the most prominent vivid hue
/// (prominence is how many pixels, weighted by how saturated), brightened to read on
/// black; none if it has no vivid colour worth the name.
#[must_use]
pub fn prominent(pixels: &[[u8; 3]]) -> Option<[u8; 3]> {
    let mut score = [0.0f32; SECTORS];
    let mut count = [0usize; SECTORS];
    let mut sum = [[0.0f32; 3]; SECTORS];
    for &p in pixels {
        let (h, s, v) = hsv(p);
        if s < MIN_SATURATION || v < MIN_VALUE {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a hue sector"
        )]
        let sector = (h / 30.0) as usize % SECTORS;
        score[sector] += s;
        count[sector] += 1;
        for (total, c) in sum[sector].iter_mut().zip(p) {
            *total += f32::from(c);
        }
    }
    let best = (0..SECTORS).max_by(|&a, &b| score[a].total_cmp(&score[b]))?;
    #[expect(clippy::cast_precision_loss, reason = "pixel counts of a thumbnail")]
    if count[best] == 0 || (count[best] as f32) < MIN_SHARE * pixels.len() as f32 {
        return None;
    }
    #[expect(clippy::cast_precision_loss, reason = "pixel counts of a thumbnail")]
    let n = count[best] as f32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "an average of bytes"
    )]
    let average = sum[best].map(|t| (t / n).round() as u8);
    Some(readable(average))
}

/// `rgb` brightened until it reads on black: first scaled up (hue and saturation kept),
/// then, if still too dark (a deep blue), mixed toward white.
#[must_use]
pub fn readable(rgb: [u8; 3]) -> [u8; 3] {
    if luminance(rgb) >= MIN_LUMINANCE {
        return rgb;
    }
    let top = rgb.iter().copied().max().unwrap_or(0).max(1);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "scaled within 0 to 255"
    )]
    let scaled = rgb.map(|c| (f32::from(c) * 255.0 / f32::from(top)).round() as u8);
    if luminance(scaled) >= MIN_LUMINANCE {
        return scaled;
    }
    // The least white that reaches it, in small steps.
    (1..=20u8)
        .map(|i| {
            let t = f32::from(i) / 20.0;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "mixed within 0 to 255"
            )]
            scaled.map(|c| (f32::from(c) + (255.0 - f32::from(c)) * t).round() as u8)
        })
        .find(|&c| luminance(c) >= MIN_LUMINANCE)
        .unwrap_or([255, 255, 255])
}

/// The accent of the image at `path` (a thumbnail), read at 32 px.
///
/// # Errors
/// If the image can't be read or decoded.
pub fn of_image(path: &Path) -> Result<Option<[u8; 3]>, image::ImageError> {
    let image = ImageReader::open(path)?.with_guessed_format()?.decode()?;
    let small = image.thumbnail(32, 32).to_rgb8();
    let pixels: Vec<[u8; 3]> = small.pixels().map(|p| p.0).collect();
    Ok(prominent(&pixels))
}

/// Hue (degrees), saturation and value, from 0 to 1.
fn hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let [red, green, blue] = rgb.map(|c| f32::from(c) / 255.0);
    let top = rgb.iter().copied().max().unwrap_or(0);
    let max = red.max(green).max(blue);
    let delta = max - red.min(green).min(blue);
    // Which channel is largest, told by the bytes (exact), not the floats.
    let hue = if delta <= 0.0 {
        0.0
    } else if rgb[0] == top {
        60.0 * ((green - blue) / delta).rem_euclid(6.0)
    } else if rgb[1] == top {
        60.0 * ((blue - red) / delta + 2.0)
    } else {
        60.0 * ((red - green) / delta + 4.0)
    };
    let saturation = if max <= 0.0 { 0.0 } else { delta / max };
    (hue, saturation, max)
}

/// Relative luminance (WCAG), from 0 (black) to 1 (white).
fn luminance(rgb: [u8; 3]) -> f32 {
    let [r, g, b] = rgb.map(|c| {
        let c = f32::from(c) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_prominent_vivid_colour_wins() {
        // Mostly grey, a large orange patch and a small blue one: orange.
        let mut pixels = vec![[128, 128, 128]; 600];
        pixels.extend(vec![[240, 150, 9]; 300]);
        pixels.extend(vec![[27, 161, 226]; 100]);
        assert_eq!(prominent(&pixels), Some([240, 150, 9]));
    }

    #[test]
    fn greys_whites_blacks_and_specks_give_none() {
        let mut pixels = vec![[0, 0, 0]; 500];
        pixels.extend(vec![[255, 255, 255]; 400]);
        pixels.extend(vec![[200, 190, 185]; 96]);
        // Four vivid pixels in a thousand: under the share that counts.
        pixels.extend(vec![[230, 20, 0]; 4]);
        assert_eq!(prominent(&pixels), None);
        assert_eq!(prominent(&[]), None);
    }

    #[test]
    fn a_dark_colour_is_brightened_to_read_on_black() {
        // A dark red scales up, keeping its hue.
        assert_eq!(readable([100, 10, 10]), [255, 26, 26]);
        // A deep blue at full brightness is still too dark: mixed toward white.
        let blue = readable([0, 0, 255]);
        assert!(luminance(blue) >= MIN_LUMINANCE, "{blue:?}");
        assert!(
            blue[2] == 255 && blue[0] == blue[1] && blue[0] > 0,
            "{blue:?}"
        );
        // Bright enough already: unchanged; black becomes the least grey that reads.
        assert_eq!(readable([140, 191, 38]), [140, 191, 38]);
        assert!(luminance(readable([0, 0, 0])) >= MIN_LUMINANCE);
    }

    #[test]
    fn hues_land_in_their_sectors() {
        assert_eq!(hsv([255, 0, 0]).0, 0.0);
        assert_eq!(hsv([0, 255, 0]).0, 120.0);
        assert_eq!(hsv([0, 0, 255]).0, 240.0);
        assert_eq!(hsv([255, 0, 128]).0.round(), 330.0);
    }

    #[test]
    fn an_image_file_is_read_small() {
        let dir = std::env::temp_dir().join(format!("groovist-accent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cover.png");
        image::RgbImage::from_pixel(64, 64, image::Rgb([51, 153, 51]))
            .save(&path)
            .unwrap();
        assert_eq!(of_image(&path).unwrap(), Some([51, 153, 51]));
        assert!(of_image(&dir.join("none.png")).is_err());
    }
}
