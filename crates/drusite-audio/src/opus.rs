// SPDX-License-Identifier: AGPL-3.0-or-later

//! An Ogg Opus writer for recordings made on desktops: mono speech at 16 kHz, 24 kbit/s (about
//! 11 MB an hour, like the phones' AAC and the browser's own Opus). Opus, through libopus 1.3.1
//! translated to Rust (`unsafe-libopus`), so no C toolchain is needed on any desktop.
//!
//! Each Ogg page holds about a second of sound and is written out as soon as it's full, so the
//! file on disk is always a valid stream up to its last page. If the app stops before
//! [`OpusWriter::finish`], the last page simply isn't marked as the end, and readers go on to
//! where the file stops.

use std::io::Write;

/// The rate recordings are encoded at.
const RATE: u32 = 16_000;
/// 20 ms frames.
const FRAME: usize = RATE as usize / 50;
/// Speech, mono: Opus's own recommendation for a voice call is about this.
const BITRATE: i32 = 24_000;
/// Frames per Ogg page: one second.
const FRAMES_PER_PAGE: usize = 50;
/// Ogg granule positions always count at 48 kHz.
const GRANULE_PER_SAMPLE: u64 = 48_000 / RATE as u64;

/// Writes an Ogg Opus stream to `out` as samples arrive.
pub struct OpusWriter<W: Write> {
    out: W,
    encoder: Encoder,
    serial: u32,
    sequence: u32,
    /// 16 kHz samples not yet in a frame.
    pending: Vec<i16>,
    /// Encoded frames not yet on a page.
    packets: Vec<Vec<u8>>,
    /// Samples encoded so far, in whole frames.
    encoded: u64,
    /// What the decoder skips at the start (the encoder's lookahead), at 48 kHz.
    pre_skip: u16,
}

impl<W: Write> std::fmt::Debug for OpusWriter<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpusWriter")
            .field("encoded", &self.encoded)
            .finish_non_exhaustive()
    }
}

/// libopus's encoder, freed when dropped. The only `unsafe` here: libopus's API, called as its
/// documentation says, behind this small safe wrapper.
struct Encoder(*mut unsafe_libopus::OpusEncoder);

// The encoder is plain memory, used from one thread at a time.
#[allow(unsafe_code)]
unsafe impl Send for Encoder {}

#[allow(unsafe_code)]
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: made by `opus_encoder_create` and freed only here.
        unsafe { unsafe_libopus::opus_encoder_destroy(self.0) }
    }
}

fn opus_error(what: &str, code: i32) -> std::io::Error {
    std::io::Error::other(format!("Opus couldn't {what} (error {code})"))
}

#[allow(unsafe_code)]
impl Encoder {
    fn new() -> std::io::Result<Self> {
        let mut error = 0i32;
        // SAFETY: valid rate, channels and application; `error` outlives the call.
        let raw = unsafe {
            unsafe_libopus::opus_encoder_create(
                RATE as i32,
                1,
                unsafe_libopus::OPUS_APPLICATION_VOIP,
                &raw mut error,
            )
        };
        if raw.is_null() || error != unsafe_libopus::OPUS_OK {
            return Err(opus_error("start", error));
        }
        let encoder = Self(raw);
        encoder.set(unsafe_libopus::OPUS_SET_BITRATE_REQUEST, BITRATE)?;
        encoder.set(
            unsafe_libopus::OPUS_SET_SIGNAL_REQUEST,
            unsafe_libopus::OPUS_SIGNAL_VOICE,
        )?;
        encoder.set(unsafe_libopus::OPUS_SET_COMPLEXITY_REQUEST, 10)?;
        Ok(encoder)
    }

    fn set(&self, request: i32, value: i32) -> std::io::Result<()> {
        // SAFETY: a live encoder, and a request that takes one i32.
        let code = unsafe {
            unsafe_libopus::opus_encoder_ctl_impl(self.0, request, unsafe_libopus::varargs!(value))
        };
        if code == unsafe_libopus::OPUS_OK {
            Ok(())
        } else {
            Err(opus_error("be set up", code))
        }
    }

    fn lookahead(&self) -> std::io::Result<i32> {
        let mut value = 0i32;
        // SAFETY: a live encoder, and a request that writes one i32.
        let code = unsafe {
            unsafe_libopus::opus_encoder_ctl_impl(
                self.0,
                unsafe_libopus::OPUS_GET_LOOKAHEAD_REQUEST,
                unsafe_libopus::varargs!(&mut value),
            )
        };
        if code == unsafe_libopus::OPUS_OK {
            Ok(value)
        } else {
            Err(opus_error("be set up", code))
        }
    }

    /// One 20 ms frame.
    fn encode(&mut self, frame: &[i16]) -> std::io::Result<Vec<u8>> {
        debug_assert_eq!(frame.len(), FRAME);
        let mut out = vec![0u8; 1500];
        // SAFETY: `frame` holds FRAME samples and `out` 1500 bytes, both live for the call.
        let n = unsafe {
            unsafe_libopus::opus_encode(
                self.0,
                frame.as_ptr(),
                FRAME as i32,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        if n < 0 {
            return Err(opus_error("encode", n));
        }
        out.truncate(usize::try_from(n).unwrap_or(0));
        Ok(out)
    }
}

impl<W: Write> OpusWriter<W> {
    /// Starts a stream of mono 16-bit samples at 16 kHz.
    pub fn new(out: W) -> std::io::Result<Self> {
        let encoder = Encoder::new()?;
        let pre_skip = u16::try_from(i64::from(encoder.lookahead()?) * GRANULE_PER_SAMPLE as i64)
            .unwrap_or(312);
        let mut writer = Self {
            out,
            encoder,
            // Any number; one stream per file.
            serial: 0x4452_5553,
            sequence: 0,
            pending: Vec::with_capacity(FRAME * 2),
            packets: Vec::with_capacity(FRAMES_PER_PAGE),
            encoded: 0,
            pre_skip,
        };
        let mut head = b"OpusHead".to_vec();
        head.push(1); // version
        head.push(1); // channels
        head.extend(pre_skip.to_le_bytes());
        head.extend(RATE.to_le_bytes());
        head.extend(0i16.to_le_bytes()); // output gain
        head.push(0); // mono/stereo mapping
        writer.page(&[head], 0, true, false)?;
        let mut tags = b"OpusTags".to_vec();
        let vendor = b"Drusite";
        tags.extend((vendor.len() as u32).to_le_bytes());
        tags.extend(vendor);
        tags.extend(0u32.to_le_bytes()); // no comments
        writer.page(&[tags], 0, false, false)?;
        writer.out.flush()?;
        Ok(writer)
    }

    /// Samples taken so far, whole frames and pending ones.
    pub fn samples(&self) -> u64 {
        self.encoded + self.pending.len() as u64
    }

    /// Where the stream goes.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    /// Adds samples; every second of them is written out as a page.
    pub fn push(&mut self, samples: &[i16]) -> std::io::Result<()> {
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= FRAME {
            let frame: Vec<i16> = self.pending.drain(..FRAME).collect();
            let packet = self.encoder.encode(&frame)?;
            self.packets.push(packet);
            self.encoded += FRAME as u64;
            if self.packets.len() >= FRAMES_PER_PAGE {
                self.write_packets(false)?;
            }
        }
        Ok(())
    }

    /// Pushes what's been written on to `out`. Frames not yet on a page wait for it.
    pub fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }

    fn granule(&self) -> u64 {
        self.encoded * GRANULE_PER_SAMPLE + u64::from(self.pre_skip)
    }

    fn write_packets(&mut self, last: bool) -> std::io::Result<()> {
        let packets = std::mem::take(&mut self.packets);
        let granule = self.granule();
        self.page(&packets, granule, false, last)
    }

    /// Writes the last frame (padded with silence) and ends the stream; gives back `out`.
    pub fn finish(mut self) -> std::io::Result<W> {
        if !self.pending.is_empty() {
            let mut frame = std::mem::take(&mut self.pending);
            let real = frame.len() as u64;
            frame.resize(FRAME, 0);
            let packet = self.encoder.encode(&frame)?;
            self.packets.push(packet);
            // The end's granule counts only the real samples, so players trim the padding.
            self.encoded += real;
        }
        self.write_packets(true)?;
        self.out.flush()?;
        Ok(self.out)
    }

    /// One Ogg page holding `packets` whole.
    fn page(
        &mut self,
        packets: &[Vec<u8>],
        granule: u64,
        first: bool,
        last: bool,
    ) -> std::io::Result<()> {
        let mut lacing = Vec::new();
        for p in packets {
            lacing.extend(std::iter::repeat_n(255u8, p.len() / 255));
            lacing.push((p.len() % 255) as u8);
        }
        // A page has at most 255 segments; a second of 24 kbit/s speech is far below it.
        if lacing.len() > 255 {
            return Err(std::io::Error::other("an Ogg page overflowed"));
        }
        let mut page =
            Vec::with_capacity(27 + lacing.len() + packets.iter().map(Vec::len).sum::<usize>());
        page.extend(b"OggS");
        page.push(0);
        page.push((u8::from(first) * 2) | (u8::from(last) * 4));
        page.extend(granule.to_le_bytes());
        page.extend(self.serial.to_le_bytes());
        page.extend(self.sequence.to_le_bytes());
        page.extend(0u32.to_le_bytes()); // CRC, filled in below
        page.push(lacing.len() as u8);
        page.extend(&lacing);
        for p in packets {
            page.extend(p);
        }
        let crc = crc32(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        self.sequence += 1;
        self.out.write_all(&page)
    }
}

/// Ogg's CRC-32 (polynomial 0x04c11db7, no reflection, no final xor).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in data {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn speechlike(n: usize) -> Vec<i16> {
        let mut seed = 7u32;
        (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let t = i as f64 / 16_000.0;
                let envelope = (t * 3.0).sin().abs();
                let v = envelope
                    * (0.3 * (t * 220.0 * std::f64::consts::TAU).sin()
                        + 0.1 * (t * 1900.0 * std::f64::consts::TAU).sin())
                    + f64::from((seed >> 16) as i16) / 300_000.0;
                (v * 32767.0) as i16
            })
            .collect()
    }

    fn read(bytes: Vec<u8>) -> f64 {
        crate::Parts::new(bytes, Some("ogg"), 600.0)
            .unwrap()
            .map(|p| p.unwrap().seconds)
            .sum()
    }

    #[test]
    fn a_recording_reads_back_at_its_length_and_is_small() {
        let samples = speechlike(16_000 * 10 + 123);
        let mut writer = OpusWriter::new(Vec::new()).unwrap();
        for chunk in samples.chunks(777) {
            writer.push(chunk).unwrap();
        }
        assert_eq!(writer.samples(), samples.len() as u64);
        let bytes = writer.finish().unwrap();
        // 24 kbit/s is 30 kB for ten seconds, give or take the headers and VBR.
        assert!(bytes.len() < 45_000, "{} bytes", bytes.len());
        let seconds = read(bytes.clone());
        assert!((seconds - 10.0).abs() < 0.1, "{seconds}");
        let counted = crate::seconds(std::io::Cursor::new(bytes), Some("ogg")).unwrap();
        assert!((counted - 10.0).abs() < 0.1, "{counted}");
    }

    #[test]
    fn an_unfinished_file_reads_to_its_last_page() {
        let samples = speechlike(16_000 * 5);
        let mut writer = OpusWriter::new(Vec::new()).unwrap();
        writer.push(&samples).unwrap();
        // Never finished (the app was killed), and the last page cut off partway.
        let mut bytes = std::mem::take(writer.get_mut());
        bytes.truncate(bytes.len() - 100);
        let seconds = read(bytes);
        assert!((3.0..=5.0).contains(&seconds), "{seconds}");
    }
}
