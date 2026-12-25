// SPDX-License-Identifier: AGPL-3.0-or-later

//! Recording a meeting on a desktop, natively rather than in the webview, so it goes on with
//! the window hidden or minimised. The microphone comes through cpal (Core Audio, WASAPI, or
//! PulseAudio/PipeWire with ALSA as the fallback). The computer's sound, when asked for, is
//! mixed in: ScreenCaptureKit on macOS, WASAPI loopback on Windows, the default output's monitor
//! source on Linux.
//!
//! Everything is brought to 16 kHz mono and written as Ogg Opus (about 11 MB an hour), a page
//! a second, flushed every couple of seconds, so if the app is killed the file keeps all but the
//! last moment.
//!
//! Capture runs on a thread that owns the streams (they can't always move between threads); a
//! second thread mixes and writes. Pausing drops what arrives, so the devices stay open.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use drusite_audio::opus::OpusWriter;
use drusite_audio::{RATE, Resampler};

use crate::record::{Finished, Started, Status};
use crate::{Error, Result};

/// How often the file is pushed to disk.
const FLUSH_EVERY: Duration = Duration::from_secs(2);
/// The most of the computer's sound kept waiting for the microphone, in samples at [`RATE`].
const MAX_BACKLOG: usize = RATE as usize * 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Microphone,
    Computer,
    /// Nothing more: the recording has stopped. Sent rather than waiting for every sender to go,
    /// since a platform may hold on to a callback (and its sender) after its stream is dropped.
    End,
}

/// Mono samples from one source, at that source's rate.
struct Chunk {
    source: Source,
    rate: u32,
    samples: Vec<f32>,
    /// Heard while paused: never written, even if the writer only gets to it after resuming.
    paused: bool,
}

/// What the capture and writer threads share with the app.
struct Shared {
    paused: AtomicBool,
    /// The microphone's loudness, as f32 bits.
    level: AtomicU32,
    /// Samples written so far.
    samples: AtomicU32,
    problem: Mutex<Option<String>>,
}

impl Shared {
    fn note(&self, problem: String) {
        if let Ok(mut p) = self.problem.lock() {
            p.get_or_insert(problem);
        }
    }
}

/// A recording in progress.
pub(crate) struct Recorder {
    path: PathBuf,
    shared: Arc<Shared>,
    device: String,
    stop: Option<std::sync::mpsc::Sender<()>>,
    capture: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// Mono, -1 to 1, from any of cpal's sample formats.
fn mono<T: cpal::Sample>(data: &[T], channels: usize) -> Vec<f32>
where
    f32: cpal::FromSample<T>,
{
    let channels = channels.max(1);
    #[allow(clippy::cast_precision_loss)]
    let scale = 1.0 / channels as f32;
    data.chunks(channels)
        .map(|frame| {
            frame
                .iter()
                .map(|&s| <f32 as cpal::FromSample<T>>::from_sample_(s))
                .sum::<f32>()
                * scale
        })
        .collect()
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let mean = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
    mean.sqrt()
}

/// An input stream from `device` that sends mono chunks tagged `source`.
fn input_stream(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    source: Source,
    tx: SyncSender<Chunk>,
    shared: Arc<Shared>,
) -> std::result::Result<cpal::Stream, cpal::Error> {
    let channels = usize::from(config.channels());
    let rate = config.sample_rate();
    let format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let on_error = {
        let shared = Arc::clone(&shared);
        move |e: cpal::Error| {
            if matches!(
                e.kind(),
                cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated
            ) {
                shared.note(match source {
                    Source::Microphone => {
                        "The microphone went away. What was recorded before is kept.".to_owned()
                    }
                    Source::Computer | Source::End => {
                        "The computer's sound stopped coming through.".to_owned()
                    }
                });
            }
        }
    };
    macro_rules! build {
        ($t:ty) => {{
            let shared = Arc::clone(&shared);
            device.build_input_stream::<$t, _, _>(
                stream_config,
                move |data: &[$t], _| {
                    let samples = mono(data, channels);
                    if source == Source::Microphone {
                        shared
                            .level
                            .store((rms(&samples) * 6.0).min(1.0).to_bits(), Ordering::Relaxed);
                    }
                    // Never block the audio thread: if the writer is behind, drop a moment.
                    let _ = tx.try_send(Chunk {
                        source,
                        rate,
                        samples,
                        paused: shared.paused.load(Ordering::SeqCst),
                    });
                },
                on_error,
                None,
            )
        }};
    }
    match format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::F64 => build!(f64),
        cpal::SampleFormat::I8 => build!(i8),
        cpal::SampleFormat::U8 => build!(u8),
        other => Err(cpal::Error::with_message(
            cpal::ErrorKind::UnsupportedConfig,
            format!("the microphone's sample format ({other}) isn't supported"),
        )),
    }
}

/// The host to record from: PulseAudio (which PipeWire also speaks) on Linux when it's
/// running, as it knows the person's chosen devices and has monitor sources; otherwise the
/// platform's default.
fn host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Ok(host) = cpal::host_from_id(cpal::HostId::PulseAudio) {
        return host;
    }
    cpal::default_host()
}

/// Where to allow the microphone, in this platform's words.
fn microphone_settings() -> &'static str {
    if cfg!(target_os = "macos") {
        "System Settings › Privacy & Security › Microphone"
    } else if cfg!(target_os = "windows") {
        "Settings › Privacy & security › Microphone, and turn on “Let desktop apps access your microphone”"
    } else {
        "your system's sound settings"
    }
}

fn microphone_error(e: &cpal::Error) -> Error {
    match e.kind() {
        cpal::ErrorKind::PermissionDenied => {
            // Windows: take the person to the switch.
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("explorer")
                .arg("ms-settings:privacy-microphone")
                .spawn();
            Error::Platform(format!(
                "Drusite can't use the microphone. Allow it in {}.",
                microphone_settings()
            ))
        }
        cpal::ErrorKind::DeviceBusy => Error::Platform(
            "The microphone is busy: another app may be using it.".to_owned(),
        ),
        cpal::ErrorKind::DeviceNotAvailable => Error::Platform(
            "No microphone was found. Plug one in, or choose another in your system's sound settings."
                .to_owned(),
        ),
        _ => Error::Platform(format!("The microphone couldn't start: {e}")),
    }
}

/// A new file only this account can read, from the moment it exists: the recording is plain audio
/// until it's kept with its page.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// The streams one recording holds. Dropped on the capture thread.
struct Streams {
    _microphone: cpal::Stream,
    _computer: Option<ComputerSound>,
}

impl Recorder {
    /// Starts recording the microphone, and the computer's sound if `computer_sound`, into a
    /// new Ogg Opus file at `path`.
    pub(crate) fn start(path: &Path, computer_sound: bool) -> Result<(Self, Started)> {
        let file = create_private(path)
            .map_err(|e| Error::Platform(format!("can't make the recording's file: {e}")))?;
        let shared = Arc::new(Shared {
            paused: AtomicBool::new(false),
            level: AtomicU32::new(0),
            samples: AtomicU32::new(0),
            problem: Mutex::new(None),
        });
        // About ten seconds of chunks at typical buffer sizes.
        let (tx, rx) = sync_channel::<Chunk>(1024);
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<Started>>();

        let writer = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("drusite-recording".to_owned())
                .spawn(move || write(file, &rx, &shared))
                .map_err(|e| Error::Platform(e.to_string()))?
        };

        let capture = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("drusite-capture".to_owned())
                .spawn(move || {
                    let streams = match open_streams(computer_sound, &tx, &shared) {
                        Ok((streams, started)) => {
                            let _ = ready_tx.send(Ok(started));
                            streams
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };
                    // Until stopped (or the recorder is dropped).
                    let _ = stop_rx.recv();
                    drop(streams);
                    let _ = tx.send(Chunk {
                        source: Source::End,
                        rate: 0,
                        samples: Vec::new(),
                        paused: false,
                    });
                })
                .map_err(|e| Error::Platform(e.to_string()))?
        };

        let started = ready_rx
            .recv()
            .map_err(|_| Error::Platform("the recorder stopped before it started".to_owned()))?;
        match started {
            Ok(started) => Ok((
                Self {
                    path: path.to_owned(),
                    shared,
                    device: started.device.clone(),
                    stop: Some(stop_tx),
                    capture: Some(capture),
                    writer: Some(writer),
                },
                started,
            )),
            Err(e) => {
                let _ = capture.join();
                let _ = writer.join();
                let _ = std::fs::remove_file(path);
                Err(e)
            }
        }
    }

    pub(crate) fn pause(&self) {
        self.shared.paused.store(true, Ordering::SeqCst);
    }

    pub(crate) fn resume(&self) {
        self.shared.paused.store(false, Ordering::SeqCst);
    }

    fn seconds(&self) -> f64 {
        f64::from(self.shared.samples.load(Ordering::Relaxed)) / f64::from(RATE)
    }

    pub(crate) fn status(&self) -> Status {
        let paused = self.shared.paused.load(Ordering::Relaxed);
        Status {
            recording: true,
            seconds: self.seconds(),
            level: if paused {
                0.0
            } else {
                f32::from_bits(self.shared.level.load(Ordering::Relaxed))
            },
            paused,
            interrupted: false,
            stopped: false,
            device: self.device.clone(),
            problem: self.shared.problem.lock().ok().and_then(|p| p.clone()),
        }
    }

    /// Stops and finishes the file.
    pub(crate) fn stop(mut self) -> Result<Finished> {
        self.finish()?;
        Ok(Finished {
            path: self.path.clone(),
            seconds: self.seconds(),
        })
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(capture) = self.capture.take() {
            let _ = capture.join();
        }
        match self.writer.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => Err(Error::Platform(format!(
                "the recording couldn't be written: {e}"
            ))),
            Some(Err(_)) => Err(Error::Platform("the recording stopped writing".to_owned())),
            _ => Ok(()),
        }
    }

    /// Stops and deletes the file.
    pub(crate) fn discard(mut self) {
        let _ = self.finish();
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn open_streams(
    computer_sound: bool,
    tx: &SyncSender<Chunk>,
    shared: &Arc<Shared>,
) -> Result<(Streams, Started)> {
    let host = host();
    let device = host.default_input_device().ok_or_else(|| {
        Error::Platform(
            "No microphone was found. Plug one in, or choose another in your system's sound settings."
                .to_owned(),
        )
    })?;
    let name = device
        .description()
        .map(|d| d.name().to_owned())
        .unwrap_or_else(|_| "the microphone".to_owned());
    let config = device
        .default_input_config()
        .map_err(|e| microphone_error(&e))?;
    let microphone = input_stream(
        &device,
        config,
        Source::Microphone,
        tx.clone(),
        Arc::clone(shared),
    )
    .map_err(|e| microphone_error(&e))?;
    microphone.play().map_err(|e| microphone_error(&e))?;

    let (computer, problem) = if computer_sound {
        match ComputerSound::start(&host, tx.clone(), Arc::clone(shared)) {
            Ok(c) => (Some(c), None),
            Err(problem) => (None, Some(problem)),
        }
    } else {
        (None, None)
    };
    if let Some(p) = &problem {
        shared.note(p.clone());
    }
    let started = Started {
        device: name,
        computer_sound: computer.is_some(),
        problem,
    };
    Ok((
        Streams {
            _microphone: microphone,
            _computer: computer,
        },
        started,
    ))
}

/// The writer thread: resamples each source to 16 kHz, mixes the computer's sound into the
/// microphone's, and writes Ogg Opus until the recording ends.
fn write(file: File, rx: &Receiver<Chunk>, shared: &Shared) -> std::io::Result<()> {
    let mut opus = OpusWriter::new(BufWriter::with_capacity(1 << 16, file))?;
    let mut microphone: Option<(u32, Resampler)> = None;
    let mut computer: Option<(u32, Resampler)> = None;
    let mut mic = Vec::<i16>::new();
    let mut other = std::collections::VecDeque::<i16>::new();
    let mut mixed = Vec::<i16>::new();
    let mut flushed = Instant::now();
    let mut scratch = Vec::<i16>::new();
    while let Ok(chunk) = rx.recv() {
        if chunk.source == Source::End {
            break;
        }
        if chunk.paused || shared.paused.load(Ordering::SeqCst) {
            other.clear();
            continue;
        }
        let slot = match chunk.source {
            Source::Microphone => &mut microphone,
            Source::Computer | Source::End => &mut computer,
        };
        if slot.as_ref().is_none_or(|(rate, _)| *rate != chunk.rate) {
            *slot = Some((chunk.rate, Resampler::new(chunk.rate)));
        }
        let Some((_, resampler)) = slot.as_mut() else {
            continue;
        };
        scratch.clear();
        resampler.push(&chunk.samples, &mut scratch);
        match chunk.source {
            Source::Microphone => mic.extend_from_slice(&scratch),
            Source::Computer | Source::End => {
                other.extend(scratch.iter().copied());
                // The microphone keeps time; the computer's sound never runs ahead of it.
                while other.len() > MAX_BACKLOG {
                    other.pop_front();
                }
            }
        }
        if mic.is_empty() {
            continue;
        }
        mixed.clear();
        mixed.extend(mic.drain(..).map(|m| {
            let o = other.pop_front().unwrap_or(0);
            // Summed, then softly limited so loud moments on both sides don't clip.
            let sum = f32::from(m) + f32::from(o);
            let limited = if sum.abs() > 24_000.0 {
                sum.signum() * (24_000.0 + (sum.abs() - 24_000.0) * 0.3)
            } else {
                sum
            };
            #[allow(clippy::cast_possible_truncation)]
            let out = limited.clamp(-32_768.0, 32_767.0) as i16;
            out
        }));
        opus.push(&mixed)?;
        shared.samples.store(
            u32::try_from(opus.samples()).unwrap_or(u32::MAX),
            Ordering::Relaxed,
        );
        if flushed.elapsed() >= FLUSH_EVERY {
            opus.flush()?;
            opus.get_mut().get_ref().sync_data()?;
            flushed = Instant::now();
        }
    }
    let out = opus.finish()?;
    out.into_inner()
        .map_err(std::io::IntoInnerError::into_error)?
        .sync_all()
}

/// The computer's sound, while it's being recorded.
struct ComputerSound {
    #[cfg(target_os = "macos")]
    _stream: screencapturekit::stream::SCStream,
    #[cfg(not(target_os = "macos"))]
    _stream: cpal::Stream,
}

#[cfg(target_os = "macos")]
impl Drop for ComputerSound {
    fn drop(&mut self) {
        // Stopped outright, so the menu bar's recording indicator goes at once.
        let _ = self._stream.stop_capture();
    }
}

impl ComputerSound {
    /// Starts recording what the computer plays. Fails with words for the person.
    #[cfg(target_os = "macos")]
    fn start(
        _host: &cpal::Host,
        tx: SyncSender<Chunk>,
        shared: Arc<Shared>,
    ) -> std::result::Result<Self, String> {
        use screencapturekit::prelude::*;

        const SAMPLE_RATE: u32 = 48_000;
        let denied = || {
            "Drusite can't record the computer's sound, so only the microphone is recorded. \
             Allow it in System Settings › Privacy & Security › Screen & System Audio \
             Recording, then record again."
                .to_owned()
        };

        struct Audio {
            tx: SyncSender<Chunk>,
            shared: Arc<Shared>,
        }
        impl SCStreamOutputTrait for Audio {
            fn did_output_sample_buffer(&self, sample: CMSampleBuffer, of: SCStreamOutputType) {
                if !matches!(of, SCStreamOutputType::Audio) {
                    return;
                }
                let Ok(list) = sample.audio_buffer_list() else {
                    return;
                };
                // Float samples, one buffer per channel: averaged to mono.
                let mut samples: Vec<f32> = Vec::new();
                let mut channels = 0usize;
                for i in 0.. {
                    let Some(buffer) = list.buffer(i) else {
                        break;
                    };
                    let data: Vec<f32> = buffer
                        .data()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_ne_bytes(*b))
                        .collect();
                    if samples.is_empty() {
                        samples = data;
                    } else {
                        for (s, d) in samples.iter_mut().zip(data) {
                            *s += d;
                        }
                    }
                    channels += 1;
                }
                if channels > 1 {
                    #[allow(clippy::cast_precision_loss)]
                    let scale = 1.0 / channels as f32;
                    for s in &mut samples {
                        *s *= scale;
                    }
                }
                let _ = self.tx.try_send(Chunk {
                    source: Source::Computer,
                    rate: SAMPLE_RATE,
                    samples,
                    paused: self.shared.paused.load(Ordering::SeqCst),
                });
            }
        }
        /// Screen frames are asked for as rarely and small as allowed, and ignored.
        struct Frames;
        impl SCStreamOutputTrait for Frames {
            fn did_output_sample_buffer(&self, _: CMSampleBuffer, _: SCStreamOutputType) {}
        }

        let major = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|v| v.trim().split('.').next()?.parse::<u32>().ok())
            .unwrap_or(13);
        if major < 13 {
            return Err(
                "Recording the computer's sound needs macOS 13 or later, so only the \
                 microphone is recorded."
                    .to_owned(),
            );
        }
        // The first time, this asks for the Screen & System Audio Recording permission, and
        // fails until it's given.
        let content = SCShareableContent::get().map_err(|_| denied())?;
        let display =
            content.displays().into_iter().next().ok_or_else(|| {
                "There's no display to record the computer's sound from.".to_owned()
            })?;
        let filter = SCContentFilter::create()
            .with_display(&display)
            .with_excluding_windows(&[])
            .build()
            .map_err(|e| format!("The computer's sound couldn't be recorded: {e}"))?;
        let config = SCStreamConfiguration::new()
            .with_width(2)
            .with_height(2)
            .with_minimum_frame_interval(&CMTime::new(1, 1))
            .with_captures_audio(true)
            .with_excludes_current_process_audio(true)
            .with_sample_rate(i32::try_from(SAMPLE_RATE).unwrap_or(48_000))
            .with_channel_count(1);
        let mut stream = SCStream::new(&filter, &config)
            .map_err(|e| format!("The computer's sound couldn't be recorded: {e}"))?;
        stream
            .add_output_handler(Audio { tx, shared }, SCStreamOutputType::Audio)
            .map_err(|e| format!("The computer's sound couldn't be recorded: {e}"))?;
        let _ = stream.add_output_handler(Frames, SCStreamOutputType::Screen);
        stream.start_capture().map_err(|_| denied())?;
        Ok(Self { _stream: stream })
    }

    /// Windows: the default output device, opened for input, which WASAPI records in loopback.
    #[cfg(target_os = "windows")]
    fn start(
        host: &cpal::Host,
        tx: SyncSender<Chunk>,
        shared: Arc<Shared>,
    ) -> std::result::Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| {
            format!("The computer's sound couldn't be recorded ({e}), so only the microphone is.")
        };
        let device = host
            .default_output_device()
            .ok_or_else(|| "There's no speaker or headset to record the sound of.".to_owned())?;
        let config = device.default_output_config().map_err(|e| failed(&e))?;
        let stream =
            input_stream(&device, config, Source::Computer, tx, shared).map_err(|e| failed(&e))?;
        stream.play().map_err(|e| failed(&e))?;
        Ok(Self { _stream: stream })
    }

    /// Linux: the monitor source of the default output, through PulseAudio (or PipeWire's
    /// PulseAudio server).
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn start(
        host: &cpal::Host,
        tx: SyncSender<Chunk>,
        shared: Arc<Shared>,
    ) -> std::result::Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| {
            format!("The computer's sound couldn't be recorded ({e}), so only the microphone is.")
        };
        #[cfg(target_os = "linux")]
        let pulse = host.id() == cpal::HostId::PulseAudio;
        #[cfg(not(target_os = "linux"))]
        let pulse = false;
        if !pulse {
            return Err(
                "Recording the computer's sound needs PulseAudio or PipeWire, so only the \
                 microphone is recorded."
                    .to_owned(),
            );
        }
        let sink = host
            .default_output_device()
            .and_then(|d| d.id().ok())
            .ok_or_else(|| "There's no speaker or headset to record the sound of.".to_owned())?;
        let monitor = format!("{}.monitor", sink.id());
        let device = host
            .input_devices()
            .map_err(|e| failed(&e))?
            .find(|d| d.id().is_ok_and(|id| id.id() == monitor))
            .ok_or_else(|| failed(&"the output has no monitor source"))?;
        let config = device.default_input_config().map_err(|e| failed(&e))?;
        let stream =
            input_stream(&device, config, Source::Computer, tx, shared).map_err(|e| failed(&e))?;
        stream.play().map_err(|e| failed(&e))?;
        Ok(Self { _stream: stream })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// The writer, fed by hand: a microphone at 48 kHz and the computer's sound at 44.1 kHz,
    /// mixed into one 16 kHz Ogg Opus file that reads back at the right length.
    #[test]
    fn mixes_both_sources_into_opus() {
        let dir = std::env::temp_dir().join(format!("drusite-record-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mix.ogg");
        let shared = Shared {
            paused: AtomicBool::new(false),
            level: AtomicU32::new(0),
            samples: AtomicU32::new(0),
            problem: Mutex::new(None),
        };
        let (tx, rx) = sync_channel::<Chunk>(4096);
        let tone = |rate: u32, hz: f32, n: usize| -> Vec<f32> {
            #[allow(clippy::cast_precision_loss)]
            (0..n)
                .map(|i| 0.2 * (i as f32 / rate as f32 * hz * std::f32::consts::TAU).sin())
                .collect()
        };
        for _ in 0..300 {
            tx.send(Chunk {
                source: Source::Microphone,
                rate: 48_000,
                samples: tone(48_000, 300.0, 480),
                paused: false,
            })
            .unwrap();
            tx.send(Chunk {
                source: Source::Computer,
                rate: 44_100,
                samples: tone(44_100, 800.0, 441),
                paused: false,
            })
            .unwrap();
        }
        // A sender still held (as a platform might), but the end is said.
        tx.send(Chunk {
            source: Source::End,
            rate: 0,
            samples: Vec::new(),
            paused: false,
        })
        .unwrap();
        write(File::create(&path).unwrap(), &rx, &shared).unwrap();
        drop(tx);
        // Three seconds of microphone: 300 chunks of 10 ms.
        let seconds = drusite_audio::seconds(File::open(&path).unwrap(), Some("ogg")).unwrap();
        assert!((seconds - 3.0).abs() < 0.3, "{seconds}");
        let parts: Vec<_> =
            drusite_audio::Parts::new(std::fs::read(&path).unwrap(), Some("ogg"), 600.0)
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
        assert!(parts[0].loudness > 0.1, "both tones are in it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paused_recordings_drop_what_arrives() {
        let dir = std::env::temp_dir().join(format!("drusite-pause-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.ogg");
        let shared = Shared {
            paused: AtomicBool::new(true),
            level: AtomicU32::new(0),
            samples: AtomicU32::new(0),
            problem: Mutex::new(None),
        };
        let (tx, rx) = sync_channel::<Chunk>(16);
        tx.send(Chunk {
            source: Source::Microphone,
            rate: 16_000,
            samples: vec![0.1; 16_000],
            paused: false,
        })
        .unwrap();
        drop(tx);
        write(File::create(&path).unwrap(), &rx, &shared).unwrap();
        assert_eq!(shared.samples.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The writer can be behind when the person resumes: what was heard in the pause is still
    /// left out.
    #[test]
    fn what_was_heard_while_paused_is_left_out_after_resuming() {
        let dir = std::env::temp_dir().join(format!("drusite-resume-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Shared {
            paused: AtomicBool::new(false),
            level: AtomicU32::new(0),
            samples: AtomicU32::new(0),
            problem: Mutex::new(None),
        };
        let (tx, rx) = sync_channel::<Chunk>(16);
        for paused in [true, false] {
            tx.send(Chunk {
                source: Source::Microphone,
                rate: 16_000,
                samples: vec![0.1; 16_000],
                paused,
            })
            .unwrap();
        }
        drop(tx);
        write(File::create(dir.join("r.ogg")).unwrap(), &rx, &shared).unwrap();
        assert_eq!(shared.samples.load(Ordering::Relaxed), 16_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_recordings_file_is_only_its_owners() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("drusite-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("meeting-1.ogg");
        let file = create_private(&path).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        // One already there isn't written into.
        assert!(create_private(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
