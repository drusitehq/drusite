// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pictures in a format not every screen shows, as JPEG.
//!
//! A Mac saves screenshots as HEIC, and an iPhone its photos. WebKit (the Mac and iOS apps)
//! shows them; Android, Windows, Linux and most browsers don't, and MCP clients take only PNG,
//! JPEG, GIF and WebP. So a HEIC (or other HEIF) picture is shown as a JPEG made from it, and
//! the file itself stays as it came.
//!
//! On a Mac or an iPhone the system makes it (ImageIO), which reads every HEIC they write: a
//! Mac's HDR screenshots are 10-bit, in Display P3. Elsewhere it's made here, in Rust, which reads
//! 8-bit pictures only; a 10-bit one is refused rather than shown wrong (zune-heic says it
//! refuses them, but its macOS hardware path turned a Mac's screenshot into green stripes).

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
    #[error("the picture is {0}-bit HEIC, which can only be shown on a Mac or an iPhone")]
    Deep(u8),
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

/// The bits per sample of a HEIF picture's HEVC (its first `hvcC` box), when it says.
#[must_use]
pub fn heif_bit_depth(bytes: &[u8]) -> Option<u8> {
    // The boxes that describe the picture (`meta`) come before its data, in practice within the
    // first few kilobytes; the data itself isn't searched, where the four letters could be.
    let head = &bytes[..bytes.len().min(64 * 1024)];
    let end = head
        .windows(4)
        .position(|w| w == b"mdat")
        .unwrap_or(head.len());
    let at = head[..end].windows(4).position(|w| w == b"hvcC")?;
    // HEVCDecoderConfigurationRecord: bitDepthLumaMinus8 is its 18th byte, in the low 3 bits.
    head.get(at + 4 + 17).map(|b| (b & 0x07) + 8)
}

/// A HEIF picture as a JPEG, made no wider or taller than `max_side` (keeping its shape).
pub fn heif_to_jpeg(bytes: &[u8], max_side: u32) -> Result<Vec<u8>, Error> {
    #[cfg(target_vendor = "apple")]
    if let Some(jpeg) = apple::heif_to_jpeg(bytes, max_side) {
        return Ok(jpeg);
    }
    in_rust(bytes, max_side)
}

/// `heif_to_jpeg`, made here (zune-heic), wherever this runs.
fn in_rust(bytes: &[u8], max_side: u32) -> Result<Vec<u8>, Error> {
    match heif_bit_depth(bytes) {
        Some(bits) if bits != 8 => return Err(Error::Deep(bits)),
        _ => {}
    }
    let options = DecoderOptions::default()
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE)
        // Its hardware path reads a 10-bit picture as 8-bit; the software one is checked.
        .hvec_set_use_videotoolbox(false);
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

/// Pictures made JPEG by the system, on a Mac or an iPhone (ImageIO): every HEIC they write
/// reads, 10-bit and HDR ones too, turned the right way up, its colour profile kept.
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple {
    use std::ffi::{c_char, c_void};

    type Ref = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        static kCFBooleanTrue: Ref;
        fn CFDataCreate(alloc: Ref, bytes: *const u8, len: isize) -> Ref;
        fn CFDataCreateMutable(alloc: Ref, capacity: isize) -> Ref;
        fn CFDataGetLength(data: Ref) -> isize;
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
        fn CFNumberCreate(alloc: Ref, kind: isize, value: *const c_void) -> Ref;
        fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, encoding: u32) -> Ref;
        fn CFDictionaryCreate(
            alloc: Ref,
            keys: *const Ref,
            values: *const Ref,
            count: isize,
            key_callbacks: *const u8,
            value_callbacks: *const u8,
        ) -> Ref;
        fn CFRelease(cf: Ref);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
        static kCGImageSourceCreateThumbnailWithTransform: Ref;
        static kCGImageSourceThumbnailMaxPixelSize: Ref;
        static kCGImageDestinationLossyCompressionQuality: Ref;
        fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
        fn CGImageSourceGetStatus(source: Ref) -> i32;
        fn CGImageSourceGetCount(source: Ref) -> usize;
        fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
        fn CGImageDestinationCreateWithData(
            data: Ref,
            kind: Ref,
            count: usize,
            options: Ref,
        ) -> Ref;
        fn CGImageDestinationAddImage(destination: Ref, image: Ref, properties: Ref);
        fn CGImageDestinationFinalize(destination: Ref) -> bool;
    }

    /// A Core Foundation object made here, released when dropped; `None` for a null one.
    struct Owned(Ref);

    impl Owned {
        fn new(r: Ref) -> Option<Self> {
            (!r.is_null()).then_some(Self(r))
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a non-null object this owns one reference to (a Create function's).
            unsafe { CFRelease(self.0) };
        }
    }

    /// A dictionary of Core Foundation keys and values, which it retains.
    fn dictionary(pairs: &[(Ref, Ref)]) -> Option<Owned> {
        let keys: Vec<Ref> = pairs.iter().map(|p| p.0).collect();
        let values: Vec<Ref> = pairs.iter().map(|p| p.1).collect();
        // SAFETY: `keys` and `values` hold `pairs.len()` live objects; the callbacks are
        // Core Foundation's own, for CF objects.
        Owned::new(unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                pairs.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        })
    }

    /// The picture as a JPEG no wider or taller than `max_side`, or `None` where ImageIO can't
    /// read it (it's then tried in Rust).
    pub(super) fn heif_to_jpeg(bytes: &[u8], max_side: u32) -> Option<Vec<u8>> {
        let side = i64::from(if max_side == 0 {
            super::MAX_SIDE as u32
        } else {
            max_side
        });
        let quality = f64::from(super::QUALITY) / 100.0;
        // SAFETY: every object is checked for null before it's used and released once (`Owned`);
        // the byte pointers are read within the lengths they come with.
        unsafe {
            let data = Owned::new(CFDataCreate(
                std::ptr::null(),
                bytes.as_ptr(),
                bytes.len() as isize,
            ))?;
            let source = Owned::new(CGImageSourceCreateWithData(data.0, std::ptr::null()))?;
            // kCGImageStatusComplete, with a picture in it: a file it can't read is left alone.
            if CGImageSourceGetStatus(source.0) != 0 || CGImageSourceGetCount(source.0) == 0 {
                return None;
            }
            let side = Owned::new(CFNumberCreate(
                std::ptr::null(),
                4,
                (&raw const side).cast(),
            ))?;
            let options = dictionary(&[
                (kCGImageSourceCreateThumbnailFromImageAlways, kCFBooleanTrue),
                (kCGImageSourceCreateThumbnailWithTransform, kCFBooleanTrue),
                (kCGImageSourceThumbnailMaxPixelSize, side.0),
            ])?;
            let image = Owned::new(CGImageSourceCreateThumbnailAtIndex(source.0, 0, options.0))?;
            let out = Owned::new(CFDataCreateMutable(std::ptr::null(), 0))?;
            let jpeg = Owned::new(CFStringCreateWithCString(
                std::ptr::null(),
                c"public.jpeg".as_ptr(),
                0x0800_0100, // UTF-8
            ))?;
            let destination = Owned::new(CGImageDestinationCreateWithData(
                out.0,
                jpeg.0,
                1,
                std::ptr::null(),
            ))?;
            let quality = Owned::new(CFNumberCreate(
                std::ptr::null(),
                13,
                (&raw const quality).cast(),
            ))?;
            let properties =
                dictionary(&[(kCGImageDestinationLossyCompressionQuality, quality.0)])?;
            CGImageDestinationAddImage(destination.0, image.0, properties.0);
            if !CGImageDestinationFinalize(destination.0) {
                return None;
            }
            let len = usize::try_from(CFDataGetLength(out.0)).ok()?;
            let ptr = CFDataGetBytePtr(out.0);
            (!ptr.is_null() && len > 0).then(|| std::slice::from_raw_parts(ptr, len).to_vec())
        }
    }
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
    /// A 64×48 gradient in 10-bit Display P3, as a Mac's HDR screenshots are (Core Image's
    /// `writeHEIF10Representation`).
    const TEN: &[u8] = include_bytes!("../testdata/ten.heic");

    /// A JPEG's width and height, from its SOF0 segment.
    fn jpeg_size(jpeg: &[u8]) -> (u16, u16) {
        assert!(jpeg.starts_with(&[0xff, 0xd8, 0xff]));
        let sof = jpeg
            .windows(2)
            .position(|w| w == [0xff, 0xc0] || w == [0xff, 0xc2])
            .unwrap();
        let h = u16::from_be_bytes([jpeg[sof + 5], jpeg[sof + 6]]);
        let w = u16::from_be_bytes([jpeg[sof + 7], jpeg[sof + 8]]);
        (w, h)
    }

    #[test]
    fn a_pictures_bit_depth_is_read_from_its_hevc_record() {
        assert_eq!(heif_bit_depth(SHOT), Some(8));
        assert_eq!(heif_bit_depth(TEN), Some(10));
        assert_eq!(heif_bit_depth(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"), None);
    }

    /// Made in Rust, a 10-bit picture is refused, not drawn as 8-bit (green stripes).
    #[test]
    fn a_10_bit_picture_is_refused_in_rust() {
        assert!(matches!(in_rust(TEN, 4096), Err(Error::Deep(10))));
        assert_eq!(jpeg_size(&in_rust(SHOT, 4096).unwrap()), (64, 48));
        assert_eq!(jpeg_size(&in_rust(SHOT, 32).unwrap()), (32, 24));
    }

    /// On a Mac or an iPhone the system reads it, at its size or made smaller.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_10_bit_picture_is_made_a_jpeg_by_the_system() {
        assert_eq!(jpeg_size(&heif_to_jpeg(TEN, 4096).unwrap()), (64, 48));
        assert_eq!(jpeg_size(&heif_to_jpeg(TEN, 32).unwrap()), (32, 24));
    }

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
        assert_eq!(jpeg_size(&heif_to_jpeg(SHOT, 4096).unwrap()), (64, 48));
        assert_eq!(jpeg_size(&heif_to_jpeg(SHOT, 32).unwrap()), (32, 24));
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
