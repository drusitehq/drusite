// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meeting audio, ready to transcribe: a recording or an uploaded file (M4A/AAC, MP3, WAV,
//! FLAC, Ogg Vorbis or Opus, WebM, MP4 or MOV, from which only the sound is kept), decoded,
//! mixed to mono, brought to 16 kHz, and cut into parts of about the length asked for. Each
//! cut falls at the quietest moment near its mark, so no word is split. Every part is a
//! 16-bit WAV, which every transcription API takes.
//!
//! [`Parts`] reads the recording as it goes, so only one part is in memory at a time, however
//! long the meeting.

use std::io::Cursor;

#[cfg(feature = "encode")]
pub mod opus;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// The sample rate parts are written at: what speech models are trained on.
pub const RATE: u32 = 16_000;
/// How far either side of a mark a cut may move to find a pause, in seconds.
const WINDOW_SECS: f64 = 30.0;
/// The stretch loudness is measured over when looking for a pause, in seconds.
const FRAME_SECS: f64 = 0.2;
/// Quieter than this all the way through (about -50 dBFS) is silence: a muted microphone.
pub const SILENCE_RMS: f32 = 0.003;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("this file's sound can't be read ({0})")]
    Unsupported(String),
    #[error("the sound stopped partway ({0})")]
    Damaged(String),
}

/// One part of a recording.
#[derive(Clone)]
pub struct Part {
    pub index: usize,
    /// Where it starts in the recording, in seconds.
    pub start: f64,
    pub seconds: f64,
    /// 16 kHz mono 16-bit WAV.
    pub wav: Vec<u8>,
    /// How loud it is (root mean square, 0 to 1).
    pub loudness: f32,
}

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Part")
            .field("index", &self.index)
            .field("start", &self.start)
            .field("seconds", &self.seconds)
            .field("bytes", &self.wav.len())
            .finish_non_exhaustive()
    }
}

impl Part {
    pub fn silent(&self) -> bool {
        self.loudness < SILENCE_RMS
    }
}

/// The longest part that fits in `max_bytes` as WAV, in seconds, rounded down to a minute.
pub fn part_seconds_for(max_bytes: usize) -> f64 {
    let bytes_per_second = f64::from(RATE) * 2.0;
    // The cut may move up to the window past the mark.
    let secs = usize_f64(max_bytes.saturating_sub(64)) / bytes_per_second - WINDOW_SECS;
    ((secs / 60.0).floor() * 60.0).clamp(60.0, 600.0)
}

#[allow(clippy::cast_precision_loss)]
const fn usize_f64(n: usize) -> f64 {
    n as f64
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn secs_to_samples(secs: f64) -> usize {
    (secs * f64::from(RATE)).max(0.0) as usize
}

/// A stream from any rate down (or up) to [`RATE`]: each output sample is the mean of the input
/// samples it covers, which is enough of a low-pass for speech.
#[derive(Debug)]
pub struct Resampler {
    step: f64,
    buf: Vec<f32>,
    pos: f64,
}

impl Resampler {
    /// From `from` samples a second to [`RATE`].
    pub fn new(from: u32) -> Self {
        Self {
            step: f64::from(from.max(1)) / f64::from(RATE),
            buf: Vec::new(),
            pos: 0.0,
        }
    }

    /// Adds mono samples (-1 to 1), and appends what they make at [`RATE`] to `out`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn push(&mut self, input: &[f32], out: &mut Vec<i16>) {
        self.buf.extend_from_slice(input);
        while self.pos + self.step <= usize_f64(self.buf.len()) {
            let from = self.pos.floor() as usize;
            let to = ((self.pos + self.step).floor() as usize)
                .max(from + 1)
                .min(self.buf.len());
            let slice = &self.buf[from..to];
            let mean = slice.iter().sum::<f32>() / slice.len().max(1) as f32;
            out.push((mean.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16);
            self.pos += self.step;
        }
        let used = (self.pos.floor() as usize).min(self.buf.len());
        self.buf.drain(..used);
        self.pos -= usize_f64(used);
    }
}

/// How long a recording is, in seconds, from its packets' lengths (nothing is decoded, so an
/// hour takes a moment). A file cut short counts up to where it stops. `None` if it isn't audio.
pub fn seconds<S: symphonia::core::io::MediaSource + 'static>(
    source: S,
    extension: Option<&str>,
) -> Option<f64> {
    let mut hint = Hint::new();
    if let Some(e) = extension {
        hint.with_extension(e);
    }
    let mss = MediaSourceStream::new(Box::new(source), Default::default());
    let mut reader = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;
    let track = reader.default_track(TrackType::Audio)?;
    let id = track.id;
    let rate = track.codec_params.as_ref()?.audio()?.sample_rate?;
    let mut total = 0u64;
    while let Ok(Some(packet)) = reader.next_packet() {
        if packet.track_id == id {
            total += packet.dur.get();
        }
    }
    #[allow(clippy::cast_precision_loss)]
    Some(total as f64 / f64::from(rate.max(1)))
}

/// A recording, read part by part.
pub struct Parts {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    resampler: Option<Resampler>,
    /// 16 kHz mono samples not yet in a part.
    pending: Vec<i16>,
    interleaved: Vec<f32>,
    mono: Vec<f32>,
    part: usize,
    window: usize,
    /// Samples already in parts.
    done_samples: usize,
    ended: bool,
    index: usize,
    /// How long the recording is, when its container says.
    total: Option<f64>,
    part_seconds: f64,
}

impl std::fmt::Debug for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parts")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

fn codecs() -> CodecRegistry {
    let mut registry = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut registry);
    registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    registry
}

impl Parts {
    /// Opens a recording; `extension` (`m4a`, `webm`, …) helps tell its format. Parts are about
    /// `part_seconds` long.
    pub fn new(
        bytes: Vec<u8>,
        extension: Option<&str>,
        part_seconds: f64,
    ) -> Result<Self, AudioError> {
        let mut hint = Hint::new();
        if let Some(e) = extension {
            hint.with_extension(e);
        }
        let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| AudioError::Unsupported(e.to_string()))?;
        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| AudioError::Unsupported("there's no sound in it".to_owned()))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| AudioError::Unsupported("there's no sound in it".to_owned()))?
            .clone();
        #[allow(clippy::cast_precision_loss)]
        let total = match (track.num_frames, params.sample_rate) {
            (Some(n), Some(rate)) if rate > 0 => Some(n as f64 / f64::from(rate)),
            _ => None,
        };
        let track = track.id;
        let decoder = codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| AudioError::Unsupported(e.to_string()))?;
        let window = secs_to_samples(WINDOW_SECS.min(part_seconds / 4.0));
        Ok(Self {
            reader,
            decoder,
            track,
            resampler: None,
            pending: Vec::new(),
            interleaved: Vec::new(),
            mono: Vec::new(),
            part: secs_to_samples(part_seconds).max(1),
            window,
            done_samples: 0,
            ended: false,
            index: 0,
            total,
            part_seconds,
        })
    }

    /// How long the recording is, in seconds, when its container says.
    pub fn total_seconds(&self) -> Option<f64> {
        self.total
    }

    /// About how many parts it makes, when its length is known.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn estimated_parts(&self) -> Option<usize> {
        self.total
            .map(|t| ((t / self.part_seconds).round() as usize).max(1))
    }

    /// Decodes until there's enough for a part, or the recording ends.
    fn fill(&mut self) -> Result<(), AudioError> {
        while !self.ended && self.pending.len() < self.part + self.window {
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.ended = true;
                    break;
                }
                // A file cut short (a recording the app didn't finish): keep what there is.
                Err(SymError::IoError(_)) => {
                    self.ended = true;
                    break;
                }
                Err(e) => return Err(AudioError::Damaged(e.to_string())),
            };
            if packet.track_id != self.track {
                continue;
            }
            let buffer = match self.decoder.decode(&packet) {
                Ok(b) => b,
                // One bad packet: skip it, as players do.
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return Err(AudioError::Damaged(e.to_string())),
            };
            let rate = buffer.spec().rate();
            let channels = buffer.spec().channels().count().max(1);
            self.interleaved.resize(buffer.samples_interleaved(), 0.0);
            buffer.copy_to_slice_interleaved(&mut self.interleaved);
            self.mono.clear();
            #[allow(clippy::cast_precision_loss)]
            self.mono.extend(
                self.interleaved
                    .chunks(channels)
                    .map(|frame| frame.iter().sum::<f32>() / channels as f32),
            );
            let resampler = self.resampler.get_or_insert_with(|| Resampler::new(rate));
            resampler.push(&self.mono, &mut self.pending);
        }
        Ok(())
    }

    /// Where to cut: the quietest moment within the window around the mark.
    fn cut(&self) -> usize {
        if self.ended && self.pending.len() <= self.part + self.window {
            return self.pending.len();
        }
        let frame = secs_to_samples(FRAME_SECS).max(1);
        let from = self.part.saturating_sub(self.window);
        let to = (self.part + self.window).min(self.pending.len());
        let mut best = (f64::MAX, self.part.min(self.pending.len()));
        let mut at = from;
        while at + frame <= to {
            let energy: f64 = self.pending[at..at + frame]
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum();
            if energy < best.0 {
                best = (energy, at + frame / 2);
            }
            at += frame / 2;
        }
        best.1
    }
}

impl Iterator for Parts {
    type Item = Result<Part, AudioError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Err(e) = self.fill() {
            return Some(Err(e));
        }
        if self.pending.is_empty() {
            return None;
        }
        let cut = self.cut().max(1);
        let samples: Vec<i16> = self.pending.drain(..cut).collect();
        let start = usize_f64(self.done_samples) / f64::from(RATE);
        self.done_samples += samples.len();
        let part = Part {
            index: self.index,
            start,
            seconds: usize_f64(samples.len()) / f64::from(RATE),
            loudness: rms(&samples),
            wav: wav(&samples),
        };
        self.index += 1;
        Some(Ok(part))
    }
}

#[allow(clippy::cast_possible_truncation)]
fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s) / f64::from(i16::MAX);
            v * v
        })
        .sum();
    (sum / usize_f64(samples.len())).sqrt() as f32
}

/// 16-bit mono WAV at [`RATE`].
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX - 64);
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss
    )]

    use super::*;

    /// A WAV at `rate` with `channels`: a tone, with silence at the given seconds.
    fn recording(rate: u32, channels: u16, secs: f64, quiet: &[(f64, f64)]) -> Vec<u8> {
        let frames = (secs * f64::from(rate)) as usize;
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for i in 0..frames {
            let t = i as f64 / f64::from(rate);
            let silent = quiet.iter().any(|&(a, b)| t >= a && t < b);
            let v = if silent {
                0.0
            } else {
                (t * 440.0 * std::f64::consts::TAU).sin() * 0.4
            };
            for _ in 0..channels {
                samples.push((v * f64::from(i16::MAX)) as i16);
            }
        }
        let data = (samples.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2 * u32::from(channels)).to_le_bytes());
        out.extend_from_slice(&(2 * channels).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn cuts_fall_in_the_pauses_and_add_up() {
        // Three minutes of stereo at 44.1 kHz, cut every minute; pauses at 70–72 s and 115–117 s.
        let audio = recording(44_100, 2, 180.0, &[(70.0, 72.0), (115.0, 117.0)]);
        let parts: Vec<Part> = Parts::new(audio, Some("wav"), 60.0)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(parts.len() >= 3, "{parts:?}");
        let opened = Parts::new(recording(8_000, 1, 180.0, &[]), Some("wav"), 60.0).unwrap();
        assert_eq!(opened.estimated_parts(), Some(3));
        // The first cut moved to the pause after its mark (within 15 s: a quarter of a part).
        let first = parts[0].start + parts[0].seconds;
        assert!((70.0..=72.0).contains(&first), "first cut at {first}");
        let second = parts[1].start + parts[1].seconds;
        assert!((115.0..=117.0).contains(&second), "second cut at {second}");
        let total: f64 = parts.iter().map(|p| p.seconds).sum();
        assert!((total - 180.0).abs() < 0.1, "{total}");
        for (i, p) in parts.iter().enumerate() {
            assert_eq!(p.index, i);
            assert_eq!(&p.wav[..4], b"RIFF");
            assert_eq!(
                p.wav.len(),
                44 + (p.seconds * f64::from(RATE)).round() as usize * 2
            );
            assert!(!p.silent());
        }
    }

    #[test]
    fn silence_is_noticed() {
        let audio = recording(16_000, 1, 10.0, &[(0.0, 10.0)]);
        let parts: Vec<Part> = Parts::new(audio, Some("wav"), 60.0)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(parts.len(), 1);
        assert!(parts[0].silent());
    }

    #[test]
    fn what_isnt_audio_is_said_plainly() {
        let e = Parts::new(b"not audio at all".to_vec(), Some("m4a"), 60.0).unwrap_err();
        assert!(
            e.to_string().starts_with("this file's sound can't be read"),
            "{e}"
        );
    }

    #[test]
    fn parts_fit_each_providers_limit() {
        assert_eq!(part_seconds_for(24 * 1024 * 1024), 600.0);
        assert_eq!(part_seconds_for(14 * 1024 * 1024), 420.0);
        // A part cut a whole window late still fits.
        let secs = part_seconds_for(14 * 1024 * 1024) + WINDOW_SECS;
        assert!(secs * f64::from(RATE) * 2.0 < 14.0 * 1024.0 * 1024.0);
    }
}
