// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pictures in a format not every screen shows, as JPEG.
//!
//! A Mac saves screenshots as HEIC, and an iPhone its photos. WebKit (the Mac and iOS apps)
//! shows them; Android, Windows, Linux and most browsers don't, and MCP clients take only PNG,
//! JPEG, GIF and WebP. So a HEIC (or other HEIF) picture is shown as a JPEG made from it, and
//! the file itself stays as it came.

use zune_heic::HeifDecoder;
use zune_heic::zune_core::bytestream::ZCursor;
use zune_heic::zune_core::colorspace::ColorSpace;
use zune_heic::zune_core::options::DecoderOptions;

/// The widest or tallest picture read; HEIF itself allows no more.
const MAX_SIDE: usize = 16_384;
/// The most pixels read (a 48 MP iPhone photo is well within), so a picture can't take more
/// memory than about 300 MB while it's turned.
const MAX_PIXELS: usize = 100_000_000;
/// JPEG quality: no visible loss in screenshots' text, a fraction of the size of a PNG.
const QUALITY: u8 = 88;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the picture can't be read: {0}")]
    Unreadable(String),
    #[error("the picture is too large to show ({width}×{height})")]
    TooLarge { width: usize, height: usize },
}

/// Whether `bytes` are a HEIF picture (HEIC is HEIF holding HEVC), by its `ftyp` box's brands.
#[must_use]
pub fn is_heif(bytes: &[u8]) -> bool {
    const BRANDS: [&[u8; 4]; 9] = [
        b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs", b"mif1",
    ];
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = size.clamp(16, bytes.len().min(256));
    // The major brand, then (after the minor version) the compatible ones. AVIF says mif1
    // too, but also avif first, and isn't HEVC: browsers show it.
    let brands: Vec<&[u8]> = std::iter::once(&bytes[8..12])
        .chain(
            bytes[16..end]
                .as_chunks::<4>()
                .0
                .iter()
                .map(<[u8; 4]>::as_slice),
        )
        .collect();
    if brands.iter().any(|b| *b == b"avif" || *b == b"avis") {
        return false;
    }
    brands
        .iter()
        .any(|b| BRANDS.iter().any(|h| *b == h.as_slice()))
}

/// A HEIF picture as a JPEG, made no wider or taller than `max_side` (keeping its shape).
pub fn heif_to_jpeg(bytes: &[u8], max_side: u32) -> Result<Vec<u8>, Error> {
    let options = DecoderOptions::default()
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE);
    let mut decoder = HeifDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder
        .decode_headers()
        .map_err(|e| Error::Unreadable(format!("{e:?}")))?;
    let (Some(width), Some(height)) = (decoder.width(), decoder.height()) else {
        return Err(Error::Unreadable("no size".to_owned()));
    };
    if width == 0 || height == 0 || width.saturating_mul(height) > MAX_PIXELS {
        return Err(Error::TooLarge { width, height });
    }
    let colorspace = decoder
        .colorspace()
        .ok_or_else(|| Error::Unreadable("no colour space".to_owned()))?;
    let pixels = decoder
        .decode()
        .map_err(|e| Error::Unreadable(format!("{e:?}")))?;
    let (rgb, channels) = opaque(pixels, colorspace)?;
    let (w, h) = fit(width, height, max_side as usize);
    let rgb = if (w, h) == (width, height) {
        rgb
    } else {
        shrink(&rgb, channels, width, height, w, h)
    };
    let kind = if channels == 1 {
        jpeg_encoder::ColorType::Luma
    } else {
        jpeg_encoder::ColorType::Rgb
    };
    let mut out = Vec::with_capacity(rgb.len() / 8);
    let (w16, h16) = (u16::try_from(w), u16::try_from(h));
    let (Ok(w16), Ok(h16)) = (w16, h16) else {
        return Err(Error::TooLarge { width, height });
    };
    jpeg_encoder::Encoder::new(&mut out, QUALITY)
        .encode(&rgb, w16, h16, kind)
        .map_err(|e| Error::Unreadable(e.to_string()))?;
    Ok(out)
}

/// The pixels with any transparency laid on white (JPEG has none): grey or RGB, and how many
/// channels that is.
fn opaque(pixels: Vec<u8>, colorspace: ColorSpace) -> Result<(Vec<u8>, usize), Error> {
    let over_white = |v: u8, a: u8| -> u8 {
        let (v, a) = (u16::from(v), u16::from(a));
        // v·a + 255·(255 − a), over 255, rounded; at most 255.
        ((v * a + 255 * (255 - a) + 127) / 255) as u8
    };
    match colorspace {
        ColorSpace::RGB => Ok((pixels, 3)),
        ColorSpace::Luma => Ok((pixels, 1)),
        ColorSpace::RGBA => Ok((
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| {
                    [
                        over_white(p[0], p[3]),
                        over_white(p[1], p[3]),
                        over_white(p[2], p[3]),
                    ]
                })
                .collect(),
            3,
        )),
        ColorSpace::LumaA => Ok((
            pixels
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| over_white(p[0], p[1]))
                .collect(),
            1,
        )),
        other => Err(Error::Unreadable(format!("colour space {other:?}"))),
    }
}

/// The size a `width`×`height` picture is shown at so neither side is over `max_side`.
fn fit(width: usize, height: usize, max_side: usize) -> (usize, usize) {
    let longest = width.max(height);
    if max_side == 0 || longest <= max_side {
        return (width, height);
    }
    let scale = |side: usize| ((side * max_side + longest / 2) / longest).max(1);
    (scale(width), scale(height))
}

/// Makes a picture smaller by averaging each new pixel's share of the old ones (a box filter:
/// sharp enough for text, with no moiré).
fn shrink(src: &[u8], channels: usize, sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(dw * dh * channels);
    let mut sums = vec![0u32; channels];
    for y in 0..dh {
        let (y0, y1) = (y * sh / dh, ((y + 1) * sh / dh).max(y * sh / dh + 1));
        for x in 0..dw {
            let (x0, x1) = (x * sw / dw, ((x + 1) * sw / dw).max(x * sw / dw + 1));
            sums.iter_mut().for_each(|s| *s = 0);
            for row in y0..y1 {
                let start = (row * sw + x0) * channels;
                let end = (row * sw + x1) * channels;
                for (i, v) in src[start..end].iter().enumerate() {
                    sums[i % channels] += u32::from(*v);
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            out.extend(sums.iter().map(|s| ((s + n / 2) / n) as u8));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// A 64×48 screenshot as macOS writes one (`sips -s format heic`).
    const SHOT: &[u8] = include_bytes!("../testdata/shot.heic");

    #[test]
    fn heif_is_known_by_its_brands() {
        assert!(is_heif(SHOT));
        assert!(!is_heif(b"\x89PNG\r\n\x1a\n0000000000"));
        assert!(!is_heif(b"\0\0\0\x1cftypavif\0\0\0\0avifmif1miaf"));
        assert!(is_heif(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic"));
        assert!(!is_heif(b"\0\0\0\x18ftypisom\0\0\0\0isommp41"));
        assert!(!is_heif(b"ftyp"));
    }

    #[test]
    fn a_heic_screenshot_becomes_a_jpeg() {
        let jpeg = heif_to_jpeg(SHOT, 4096).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8, 0xff]));
        // Its size is in the SOF0 segment: height, then width.
        let sof = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        let h = u16::from_be_bytes([jpeg[sof + 5], jpeg[sof + 6]]);
        let w = u16::from_be_bytes([jpeg[sof + 7], jpeg[sof + 8]]);
        assert_eq!((w, h), (64, 48));
        let small = heif_to_jpeg(SHOT, 32).unwrap();
        let sof = small.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        let h = u16::from_be_bytes([small[sof + 5], small[sof + 6]]);
        let w = u16::from_be_bytes([small[sof + 7], small[sof + 8]]);
        assert_eq!((w, h), (32, 24));
    }

    #[test]
    fn what_isnt_a_picture_is_refused() {
        assert!(heif_to_jpeg(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", 100).is_err());
    }

    #[test]
    fn shrinking_averages_and_keeps_the_shape() {
        assert_eq!(fit(4000, 3000, 2000), (2000, 1500));
        assert_eq!(fit(100, 50, 2000), (100, 50));
        assert_eq!(fit(1, 9000, 100), (1, 100));
        let src = [0, 255, 0, 255, 0, 255, 0, 255];
        assert_eq!(shrink(&src, 1, 4, 2, 2, 1), vec![128, 128]);
        let rgba = [10, 20, 30, 0, 10, 20, 30, 255];
        let (rgb, n) = opaque(rgba.to_vec(), ColorSpace::RGBA).unwrap();
        assert_eq!((rgb, n), (vec![255, 255, 255, 10, 20, 30], 3));
    }
}
