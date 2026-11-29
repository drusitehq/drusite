// SPDX-License-Identifier: AGPL-3.0-or-later

//! A FLAC writer for recordings made on desktops: mono, 16-bit, written a frame (about a quarter
//! of a second) at a time, so the file on disk is always a FLAC stream that can be read up to
//! its last whole frame. If the app stops before [`FlacWriter::finish`], the header says the
//! length is unknown, which FLAC allows, and readers go on to the end of the file.
//!
//! Only what speech needs: FLAC's fixed predictors (orders 0 to 4) with partitioned Rice coding
//! of what's left, chosen per frame by size, or a constant frame for digital silence.

use std::io::{Seek, SeekFrom, Write};

/// Samples per frame: 256 ms at 16 kHz.
pub const BLOCK: usize = 4096;
const BITS: u32 = 16;
/// The highest Rice partition order tried.
const MAX_PARTITION_ORDER: u32 = 6;

/// Writes a FLAC stream to `out` as samples arrive.
pub struct FlacWriter<W: Write + Seek> {
    out: W,
    rate: u32,
    pending: Vec<i16>,
    frames: u64,
    samples: u64,
    min_frame: u32,
    max_frame: u32,
}

impl<W: Write + Seek> std::fmt::Debug for FlacWriter<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlacWriter")
            .field("rate", &self.rate)
            .field("samples", &self.samples)
            .finish_non_exhaustive()
    }
}

impl<W: Write + Seek> FlacWriter<W> {
    /// Starts a stream of mono 16-bit samples at `rate`.
    pub fn new(mut out: W, rate: u32) -> std::io::Result<Self> {
        out.write_all(b"fLaC")?;
        out.write_all(&stream_info(rate, 0, 0, 0))?;
        Ok(Self {
            out,
            rate,
            pending: Vec::with_capacity(BLOCK * 2),
            frames: 0,
            samples: 0,
            min_frame: 0,
            max_frame: 0,
        })
    }

    /// Samples written so far, whole frames and pending ones.
    pub fn samples(&self) -> u64 {
        self.samples + self.pending.len() as u64
    }

    /// Adds samples; every whole frame is written out at once.
    pub fn push(&mut self, samples: &[i16]) -> std::io::Result<()> {
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= BLOCK {
            let block: Vec<i16> = self.pending.drain(..BLOCK).collect();
            self.write_frame(&block)?;
        }
        Ok(())
    }

    /// Where the stream goes.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    /// Pushes what's been written to the disk (or wherever `out` goes).
    pub fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }

    fn write_frame(&mut self, block: &[i16]) -> std::io::Result<()> {
        let frame = encode_frame(block, self.frames);
        self.out.write_all(&frame)?;
        let size = u32::try_from(frame.len()).unwrap_or(u32::MAX);
        self.min_frame = if self.frames == 0 {
            size
        } else {
            self.min_frame.min(size)
        };
        self.max_frame = self.max_frame.max(size);
        self.frames += 1;
        self.samples += block.len() as u64;
        Ok(())
    }

    /// Writes the last frame and the stream's length, and gives back `out`.
    pub fn finish(mut self) -> std::io::Result<W> {
        if !self.pending.is_empty() {
            let block = std::mem::take(&mut self.pending);
            self.write_frame(&block)?;
        }
        self.out.seek(SeekFrom::Start(4))?;
        self.out.write_all(&stream_info(
            self.rate,
            self.samples,
            self.min_frame,
            self.max_frame,
        ))?;
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// The STREAMINFO block, header included, the only (so last) metadata block.
fn stream_info(rate: u32, samples: u64, min_frame: u32, max_frame: u32) -> Vec<u8> {
    let mut w = Bits::default();
    w.put(1, 1); // last metadata block
    w.put(0, 7); // STREAMINFO
    w.put(34, 24);
    w.put(BLOCK as u64, 16);
    w.put(BLOCK as u64, 16);
    w.put(u64::from(min_frame), 24);
    w.put(u64::from(max_frame), 24);
    w.put(u64::from(rate), 20);
    w.put(0, 3); // one channel
    w.put(u64::from(BITS - 1), 5);
    w.put(samples.min((1 << 36) - 1), 36);
    // No MD5: allowed, and meaning "not computed".
    for _ in 0..4 {
        w.put(0, 32);
    }
    w.bytes
}

/// One frame: header, a mono subframe, padding, CRC-16.
fn encode_frame(block: &[i16], number: u64) -> Vec<u8> {
    let mut w = Bits::default();
    w.put(0b11_1111_1111_1110, 14);
    w.put(0, 1);
    w.put(0, 1); // fixed block size
    let size_code = if block.len() == BLOCK { 0b1100 } else { 0b0111 };
    w.put(size_code, 4);
    w.put(0, 4); // sample rate: from STREAMINFO
    w.put(0, 4); // mono
    w.put(0b100, 3); // 16 bits
    w.put(0, 1);
    utf8_number(&mut w, number);
    if size_code == 0b0111 {
        w.put(block.len() as u64 - 1, 16);
    }
    let crc = crc8(&w.bytes);
    w.put(u64::from(crc), 8);
    subframe(&mut w, block);
    w.align();
    let crc = crc16(&w.bytes);
    w.put(u64::from(crc), 16);
    w.bytes
}

/// FLAC's UTF-8-like coding of the frame number.
fn utf8_number(w: &mut Bits, n: u64) {
    if n < 0x80 {
        w.put(n, 8);
        return;
    }
    let bits = 64 - n.leading_zeros();
    // Continuation bytes carry 6 bits each; the first byte has 7 - len bits.
    let mut len = 2u32;
    while bits > 6 * (len - 1) + (7 - len) {
        len += 1;
    }
    let lead = (0xFFu64 << (8 - len)) & 0xFF;
    w.put(lead | (n >> (6 * (len - 1))), 8);
    for i in (0..len - 1).rev() {
        w.put(0x80 | ((n >> (6 * i)) & 0x3F), 8);
    }
}

fn residuals(block: &[i16], order: usize) -> Vec<i32> {
    let x = |i: usize| i64::from(block[i]);
    (order..block.len())
        .map(|i| {
            let r = match order {
                0 => x(i),
                1 => x(i) - x(i - 1),
                2 => x(i) - 2 * x(i - 1) + x(i - 2),
                3 => x(i) - 3 * x(i - 1) + 3 * x(i - 2) - x(i - 3),
                _ => x(i) - 4 * x(i - 1) + 6 * x(i - 2) - 4 * x(i - 3) + x(i - 4),
            };
            // A 16-bit signal's order-4 residual fits in 20 bits.
            i32::try_from(r).unwrap_or(0)
        })
        .collect()
}

fn zigzag(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

/// The best Rice parameter for `values` (zigzagged), and the bits it takes.
fn rice_cost(values: &[u32]) -> (u32, u64) {
    let mut best = (0, u64::MAX);
    for k in 0..=14u32 {
        let bits: u64 = values
            .iter()
            .map(|&u| u64::from(u >> k) + 1 + u64::from(k))
            .sum();
        if bits < best.1 {
            best = (k, bits);
        }
    }
    best
}

/// The partition order and per-partition parameters that code `values` smallest.
fn plan_residual(values: &[u32], len: usize, order: usize) -> (u32, Vec<u32>, u64) {
    let mut best: (u32, Vec<u32>, u64) = (0, Vec::new(), u64::MAX);
    for p in 0..=MAX_PARTITION_ORDER {
        let parts = 1usize << p;
        if !len.is_multiple_of(parts) || len / parts <= order {
            break;
        }
        let each = len / parts;
        let mut params = Vec::with_capacity(parts);
        let mut bits = 0u64;
        let mut at = 0;
        for i in 0..parts {
            let n = if i == 0 { each - order } else { each };
            let (k, b) = rice_cost(&values[at..at + n]);
            params.push(k);
            bits += b + 4;
            at += n;
        }
        if bits < best.2 {
            best = (p, params, bits);
        }
    }
    best
}

/// A fixed-predictor subframe, planned.
struct Fixed {
    order: usize,
    /// The residual, zigzagged.
    values: Vec<u32>,
    partition_order: u32,
    params: Vec<u32>,
    bits: u64,
}

fn subframe(w: &mut Bits, block: &[i16]) {
    // Digital silence, or any one value throughout.
    if block.iter().all(|&s| s == block[0]) {
        w.put(0, 1);
        w.put(0, 6);
        w.put(0, 1);
        w.put_signed(i64::from(block[0]), BITS);
        return;
    }
    let verbatim = block.len() as u64 * u64::from(BITS);
    let mut best: Option<Fixed> = None;
    for order in 0..=4usize.min(block.len().saturating_sub(1)) {
        let values: Vec<u32> = residuals(block, order).into_iter().map(zigzag).collect();
        let (p, params, bits) = plan_residual(&values, block.len(), order);
        if params.is_empty() {
            continue;
        }
        let total = bits + order as u64 * u64::from(BITS);
        if best.as_ref().is_none_or(|b| total < b.bits) {
            best = Some(Fixed {
                order,
                values,
                partition_order: p,
                params,
                bits: total,
            });
        }
    }
    match best {
        Some(Fixed {
            order,
            values,
            partition_order: p,
            params,
            bits,
        }) if bits < verbatim => {
            w.put(0, 1);
            w.put(0b001_000 | order as u64, 6);
            w.put(0, 1);
            for &s in &block[..order] {
                w.put_signed(i64::from(s), BITS);
            }
            w.put(0, 2); // Rice, 4-bit parameters
            w.put(u64::from(p), 4);
            let each = block.len() >> p;
            let mut at = 0;
            for (i, &k) in params.iter().enumerate() {
                let n = if i == 0 { each - order } else { each };
                w.put(u64::from(k), 4);
                for &u in &values[at..at + n] {
                    w.unary(u >> k);
                    if k > 0 {
                        w.put(u64::from(u & ((1 << k) - 1)), k);
                    }
                }
                at += n;
            }
        }
        _ => {
            w.put(0, 1);
            w.put(1, 6);
            w.put(0, 1);
            for &s in block {
                w.put_signed(i64::from(s), BITS);
            }
        }
    }
}

/// A big-endian bit writer.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, value: u64, bits: u32) {
        debug_assert!(bits <= 56);
        if bits == 0 {
            return;
        }
        self.acc = (self.acc << bits) | (value & ((1u64 << bits) - 1));
        self.n += bits;
        while self.n >= 8 {
            self.n -= 8;
            self.bytes.push((self.acc >> self.n) as u8);
        }
        self.acc &= (1u64 << self.n) - 1;
    }

    fn put_signed(&mut self, value: i64, bits: u32) {
        self.put(value as u64, bits);
    }

    /// `q` zeros, then a one.
    fn unary(&mut self, mut q: u32) {
        while q >= 32 {
            self.put(0, 32);
            q -= 32;
        }
        self.put(1, q + 1);
    }

    fn align(&mut self) {
        if self.n > 0 {
            self.put(0, 8 - self.n);
        }
    }
}

fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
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

    use std::io::Cursor;

    use super::*;

    fn speechlike(n: usize) -> Vec<i16> {
        // Two tones that come and go, a little noise, and a stretch of silence.
        let mut seed = 7u32;
        (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let t = i as f64 / 16_000.0;
                if (2.0..2.5).contains(&t) {
                    return 0;
                }
                let envelope = (t * 3.0).sin().abs();
                let v = envelope
                    * (0.3 * (t * 220.0 * std::f64::consts::TAU).sin()
                        + 0.1 * (t * 1900.0 * std::f64::consts::TAU).sin())
                    + f64::from((seed >> 16) as i16) / 300_000.0;
                (v * 32767.0) as i16
            })
            .collect()
    }

    fn decode(bytes: Vec<u8>) -> Vec<i16> {
        use symphonia::core::codecs::audio::AudioDecoderOptions;
        use symphonia::core::formats::probe::Hint;
        use symphonia::core::formats::{FormatOptions, TrackType};
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("flac");
        let mut reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .unwrap();
        let track = reader.default_track(TrackType::Audio).unwrap();
        let params = track
            .codec_params
            .as_ref()
            .unwrap()
            .audio()
            .unwrap()
            .clone();
        let mut decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .unwrap();
        let mut out = Vec::new();
        while let Ok(Some(packet)) = reader.next_packet() {
            let buffer = decoder.decode(&packet).unwrap();
            let mut samples = vec![0i16; buffer.samples_interleaved()];
            buffer.copy_to_slice_interleaved(&mut samples);
            out.extend(samples);
        }
        out
    }

    #[test]
    fn what_goes_in_comes_out() {
        let samples = speechlike(16_000 * 5 + 1234);
        let mut writer = FlacWriter::new(Cursor::new(Vec::new()), 16_000).unwrap();
        for chunk in samples.chunks(777) {
            writer.push(chunk).unwrap();
        }
        assert_eq!(writer.samples(), samples.len() as u64);
        let bytes = writer.finish().unwrap().into_inner();
        assert!(bytes.len() < samples.len() * 2, "smaller than raw");
        assert_eq!(decode(bytes), samples);
    }

    #[test]
    fn an_unfinished_file_reads_to_its_last_whole_frame() {
        let samples = speechlike(16_000 * 3);
        let mut writer = FlacWriter::new(Cursor::new(Vec::new()), 16_000).unwrap();
        writer.push(&samples).unwrap();
        // Never finished: the app was killed. And the last frame was cut off partway.
        let mut bytes = writer.out.into_inner();
        bytes.truncate(bytes.len() - 100);
        let decoded = decode(bytes);
        let whole = (samples.len() / BLOCK - 1) * BLOCK;
        assert!(decoded.len() >= whole, "{} < {whole}", decoded.len());
        assert_eq!(decoded[..whole], samples[..whole]);
    }

    #[test]
    fn frame_numbers_past_one_byte() {
        for n in [0u64, 0x7F, 0x80, 0x7FF, 0x800, 0xFFFF, 0x1_0000, 0x7FF_FFFF] {
            let mut w = Bits::default();
            utf8_number(&mut w, n);
            let s = String::from_utf8(w.bytes.clone());
            // Within Unicode's range it's real UTF-8.
            if n <= 0x10_FFFF && !(0xD800..0xE000).contains(&n) {
                assert_eq!(s.unwrap().chars().next().unwrap() as u64, n);
            }
        }
    }
}
